//! Pure CPU control equations shared by universal source and omitted-source proofs.
//!
//! Sorts, complete worker identities, and data tokens come from semantic adapters.
//! Nothing here authenticates original source, creates a data owner, or grants a
//! runtime/native permit. Conditional envelopes stay distinct from lexical scopes.
use crate::ast::{LoanPathStep, ParameterMode, ResultLoan};
use crate::source::{Diagnostic, Span};
use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_ARENA: AtomicU64 = AtomicU64::new(1);
// Forks share inherited keys, but every new semantic role has a distinct birth.
static NEXT_CONTROL_BIRTH: AtomicU64 = AtomicU64::new(1);

fn fresh_control_birth(span: Span) -> Result<u64, Diagnostic> {
    NEXT_CONTROL_BIRTH
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
            next.checked_add(1)
        })
        .map_err(|_| error("CPU control role birth identity exhausted", span))
}

fn error(message: impl Into<String>, span: Span) -> Diagnostic {
    Diagnostic::new("O107", message, span)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TaskControlKind {
    Task,
    Spawn,
    Outcome,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChannelControlKind {
    Sender,
    Receiver,
    Send,
    Receive,
}

/// Complete normalized index, not an untrusted AST/KIR control-table ordinal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ControlHeader<Sort, Worker> {
    Task {
        kind: TaskControlKind,
        worker: Worker,
    },
    Channel {
        kind: ChannelControlKind,
        payload: Sort,
    },
    TaskError,
}

/// The complete authenticated ordered worker interface supplied by each lane.
pub(crate) trait ControlWorker<Sort>: Clone + Eq {
    fn inputs(&self) -> &[Sort];
    fn modes(&self) -> &[ParameterMode];
    fn outputs(&self) -> &[Sort];
    fn relations(&self) -> &[Option<ResultLoan>];
}

/// Semantic adapters authenticate worker/payload/bounds and source-event facts.
/// This trait supplies no owner, initialized-mask, loan, or native-storage API.
pub(crate) trait ControlSemantics<Sort, Worker: Eq> {
    fn header(
        &mut self,
        sort: Sort,
        span: Span,
    ) -> Result<Option<ControlHeader<Sort, Worker>>, Diagnostic>;
    fn equate(&mut self, actual: Sort, expected: Sort, span: Span) -> Result<(), Diagnostic>;
    fn sort(
        &mut self,
        header: &ControlHeader<Sort, Worker>,
        span: Span,
    ) -> Result<Sort, Diagnostic>;

    fn equate_worker(
        &mut self,
        actual: &Worker,
        expected: &Worker,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if actual != expected {
            return Err(error(
                "CPU control differs from its complete authenticated worker interface",
                span,
            ));
        }
        Ok(())
    }
}

/// These identities describe universal source equations, never kernel regions or
/// runtime jobs. An inherited envelope is substituted as one complete packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ControlScope {
    arena: u64,
    ordinal: u64,
    birth: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ControlIdentity {
    arena: u64,
    ordinal: u64,
    birth: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct ControlChannelIdentity {
    arena: u64,
    ordinal: u64,
    birth: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ControlEnvelope<Envelope> {
    Input {
        input_ordinal: usize,
    },
    Fresh {
        scope: ControlScope,
    },
    ScopeFree,
    /// Conditional source-producer identity; never implicitly equals a fresh scope.
    Conditional(Envelope),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EnvelopePath {
    pub(crate) input_ordinal: usize,
    pub(crate) control_path: Vec<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EnvelopeDataSlot {
    Capture(usize),
    Message,
    Received,
    Result(usize),
}

/// Disjoint joint-graph domains; equal numeric labels never imply equal roots.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum LocalCaptureIdentity {
    Data(u64),
    Loan(u64),
    Scalar(u64),
    /// An ordinal in the adapter's immutable actual logical-root registry.
    Logical(u64),
    /// An ordinal in the adapter's distinct descriptor-reference registry.
    /// This is never a native logical instance or runtime storage permission.
    #[cfg(test)]
    DescriptorLogical(u64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CaptureOrigin<Envelope = Infallible> {
    DataInput {
        input_ordinal: usize,
        path: Vec<LoanPathStep>,
        /// `DeclarationData` below, the only variant that carries an `Envelope`
        /// value, exists only for the declared-control test harness; this
        /// marker keeps the parameter in the type for every other build.
        #[cfg(not(test))]
        envelope: std::marker::PhantomData<Envelope>,
    },
    EnvelopeData {
        input_ordinal: usize,
        control_path: Vec<usize>,
        slot: EnvelopeDataSlot,
        projection: Vec<LoanPathStep>,
        born_in: Option<ControlScope>,
    },
    #[cfg(test)]
    DeclarationData {
        envelope: Envelope,
        control_path: Vec<usize>,
        slot: EnvelopeDataSlot,
        projection: Vec<LoanPathStep>,
    },
    LocalData {
        identity: LocalCaptureIdentity,
        born_in: Option<ControlScope>,
    },
    Control {
        identity: ControlIdentity,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ControlSlot<Sort, DataToken, Envelope = Infallible> {
    pub(crate) input_ordinal: usize,
    pub(crate) sort: Sort,
    pub(crate) mode: ParameterMode,
    pub(crate) origin: CaptureOrigin<Envelope>,
    /// Every native-loan ancestor remains an independent concrete replay check.
    pub(crate) ancestors: Vec<CaptureOrigin<Envelope>>,
    /// The actual symbolic owner/loan tree, not a fabricated data descriptor.
    pub(crate) value: DataToken,
    pub(crate) guard: Option<DataToken>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PendingControlPack<Sort, Worker, DataToken, Envelope> {
    Input {
        input_ordinal: usize,
        control_path: Vec<usize>,
        worker: Worker,
    },
    #[cfg(test)]
    Conditional {
        worker: Worker,
        envelope: Envelope,
        control_path: Vec<usize>,
    },
    Captured {
        worker: Worker,
        slots: Vec<ControlSlot<Sort, DataToken, Envelope>>,
        controls: Vec<(
            ControlIdentity,
            ControlEntry<Sort, Worker, DataToken, Envelope>,
        )>,
    },
    Completed {
        worker: Worker,
        results: Vec<DataToken>,
        controls: Vec<CompletedPackControl<Sort, Worker, DataToken, Envelope>>,
    },
    Retired {
        worker: Worker,
    },
}

type CompletedPackControl<Sort, Worker, DataToken, Envelope> = (
    usize,
    ControlIdentity,
    ControlEntry<Sort, Worker, DataToken, Envelope>,
);
type LiveControlRow<S, W, D, E> = (ControlIdentity, ControlEntry<S, W, D, E>);
type ControlEntryMap<S, W, D, E> = BTreeMap<ControlIdentity, ControlEntry<S, W, D, E>>;
type PendingPackRow<S, W, D, E> = (
    ControlIdentity,
    ControlScope,
    PendingControlPack<S, W, D, E>,
);
type RetainedPackRef<'a, S, W, D, E> = (ControlScope, &'a PendingControlPack<S, W, D, E>);
type TaskPacketCompletion<D> = (Vec<D>, Vec<(usize, ControlIdentity)>);
type FrozenSummaryParts<S, W, F, E> = (
    FrozenControlSummary<S, W, F, E>,
    Vec<LiveControlRow<S, W, F, E>>,
    Vec<PendingPackRow<S, W, F, E>>,
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum InputCaptureOwner {
    Live(ControlIdentity),
    Pending {
        job: ControlIdentity,
        scope: ControlScope,
    },
}

/// Pending storage belongs to the semantic adapter, independently of its holder.
pub(crate) enum OriginalInputCaptureCustody<'a, S, W, D, E> {
    Live(ControlIdentity),
    Pending {
        job: ControlIdentity,
        scope: ControlScope,
        pack: &'a mut PendingControlPack<S, W, D, E>,
    },
}

impl<Sort, Worker, DataToken, Envelope> PendingControlPack<Sort, Worker, DataToken, Envelope> {
    /// Conditional packets are only minted by the declared-control test harness.
    fn is_conditional(&self) -> bool {
        #[cfg(test)]
        {
            matches!(self, Self::Conditional { .. })
        }
        #[cfg(not(test))]
        {
            false
        }
    }
    pub(crate) fn worker(&self) -> &Worker {
        match self {
            Self::Input { worker, .. }
            | Self::Captured { worker, .. }
            | Self::Completed { worker, .. }
            | Self::Retired { worker } => worker,
            #[cfg(test)]
            Self::Conditional { worker, .. } => worker,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ControlPacket<Sort, Worker, DataToken, Envelope> {
    Task(PendingControlPack<Sort, Worker, DataToken, Envelope>),
    Endpoint {
        payload: Sort,
        channel: ControlChannelIdentity,
    },
    Send {
        payload: Sort,
        channel: ControlChannelIdentity,
        message: CaptureOrigin<Envelope>,
    },
    Receive {
        payload: Sort,
        channel: ControlChannelIdentity,
    },
    Error,
}
impl<S, W, D, E> ControlPacket<S, W, D, E> {
    pub(crate) fn channel_identity(&self) -> Option<ControlChannelIdentity> {
        match self {
            Self::Endpoint { channel, .. }
            | Self::Send { channel, .. }
            | Self::Receive { channel, .. } => Some(*channel),
            Self::Task(_) | Self::Error => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ControlEntry<Sort, Worker, DataToken, Envelope> {
    pub(crate) sort: Sort,
    pub(crate) envelope: ControlEnvelope<Envelope>,
    pub(crate) mode: ParameterMode,
    pub(crate) packet: ControlPacket<Sort, Worker, DataToken, Envelope>,
    pub(crate) alternative: Option<usize>,
    pub(crate) path: Option<EnvelopePath>,
}

impl<S, W: ControlWorker<S>, D, E> ControlEntry<S, W, D, E> {
    /// Visit current concrete packet tokens only. Input/Retired packets and
    /// endpoint/message sidecars remain the semantic storage adapter's inventory.
    pub(crate) fn visit_current_data(
        &self,
        control_path: &[usize],
        span: Span,
        visitor: &mut impl FnMut(
            &[usize],
            EnvelopeDataSlot,
            &D,
            ParameterMode,
        ) -> Result<(), Diagnostic>,
    ) -> Result<(), Diagnostic> {
        let mut path = [0usize; 128];
        if control_path.len() > path.len() {
            return Err(error("CPU packet data path depth exhausted", span));
        }
        path[..control_path.len()].copy_from_slice(control_path);
        visit_current_control_entry(self, &mut path, control_path.len(), span, visitor)
    }
}
fn visit_current_control_entry<S, W: ControlWorker<S>, D, E>(
    entry: &ControlEntry<S, W, D, E>,
    path: &mut [usize; 128],
    depth: usize,
    span: Span,
    visitor: &mut impl FnMut(&[usize], EnvelopeDataSlot, &D, ParameterMode) -> Result<(), Diagnostic>,
) -> Result<(), Diagnostic> {
    if let ControlPacket::Task(pack) = &entry.packet {
        visit_current_control_pack(pack, path, depth, span, visitor)?;
    }
    Ok(())
}
fn visit_current_control_pack<S, W: ControlWorker<S>, D, E>(
    pack: &PendingControlPack<S, W, D, E>,
    path: &mut [usize; 128],
    depth: usize,
    span: Span,
    visitor: &mut impl FnMut(&[usize], EnvelopeDataSlot, &D, ParameterMode) -> Result<(), Diagnostic>,
) -> Result<(), Diagnostic> {
    match pack {
        PendingControlPack::Input { .. } | PendingControlPack::Retired { .. } => {}
        #[cfg(test)]
        PendingControlPack::Conditional { .. } => {}
        PendingControlPack::Captured {
            worker,
            slots,
            controls,
        } => {
            if slots.len() != worker.inputs().len() || slots.len() != worker.modes().len() {
                return Err(error(
                    "CPU current packet inventory lacks its whole ordered capture pack",
                    span,
                ));
            }
            let mut saved = controls.iter();
            for (ordinal, slot) in slots.iter().enumerate() {
                if slot.input_ordinal != ordinal || slot.mode != worker.modes()[ordinal] {
                    return Err(error(
                        "CPU current packet inventory changed a capture ordinal or mode",
                        span,
                    ));
                }
                if let CaptureOrigin::Control { identity } = slot.origin {
                    let (actual, entry) = saved.next().ok_or_else(|| {
                        error(
                            "CPU current packet inventory lost a saved whole control",
                            span,
                        )
                    })?;
                    if *actual != identity || depth == path.len() || slot.guard.is_some() {
                        return Err(error(
                            "CPU current packet inventory changed its nested control identity or depth",
                            span,
                        ));
                    }
                    path[depth] = ordinal;
                    visit_current_control_entry(entry, path, depth + 1, span, visitor)?;
                } else {
                    visitor(
                        &path[..depth],
                        EnvelopeDataSlot::Capture(ordinal),
                        slot.guard.as_ref().unwrap_or(&slot.value),
                        slot.mode,
                    )?;
                }
            }
            if saved.next().is_some() {
                return Err(error(
                    "CPU current packet inventory omits a saved control slot",
                    span,
                ));
            }
        }
        PendingControlPack::Completed {
            worker,
            results,
            controls,
            ..
        } => {
            if results.len() != worker.outputs().len() || results.len() != worker.relations().len()
            {
                return Err(error(
                    "CPU current packet inventory lacks its whole ordered actual result pack",
                    span,
                ));
            }
            let mut saved = controls.iter().peekable();
            for (ordinal, value) in results.iter().enumerate() {
                if saved
                    .peek()
                    .is_some_and(|(output, _, _)| *output == ordinal)
                {
                    let (_, _, entry) = saved.next().ok_or_else(|| {
                        error(
                            "CPU current packet inventory lost its saved result control",
                            span,
                        )
                    })?;
                    // Worker O excludes scoped controls. The complete TaskError
                    // entry remains a control obligation, not a data root.
                    if !matches!(entry.packet, ControlPacket::Error) {
                        return Err(error(
                            "CPU current result inventory contains a scoped control",
                            span,
                        ));
                    }
                    visit_current_control_entry(entry, path, depth, span, visitor)?;
                } else {
                    let mode = worker.relations()[ordinal]
                        .as_ref()
                        .map_or(ParameterMode::Take, |relation| relation.mode);
                    visitor(
                        &path[..depth],
                        EnvelopeDataSlot::Result(ordinal),
                        value,
                        mode,
                    )?;
                }
            }
            if saved.next().is_some() {
                return Err(error(
                    "CPU current packet inventory omits a saved result control",
                    span,
                ));
            }
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum JointControlResult<Sort, Envelope> {
    Data {
        output_ordinal: usize,
        sort: Sort,
    },
    Borrowed {
        output_ordinal: usize,
        sort: Sort,
        envelope: ControlEnvelope<Envelope>,
        capture_input_ordinal: usize,
        control_path: Vec<usize>,
        path: Vec<LoanPathStep>,
        mode: ParameterMode,
    },
    Control {
        output_ordinal: usize,
        identity: ControlIdentity,
    },
    Recovered {
        input_ordinal: usize,
        sort: Sort,
        origin: CaptureOrigin<Envelope>,
    },
    /// A sealed declaration subport, never an ordinary data reconstruction.
    #[cfg(test)]
    DeclaredControl {
        input_ordinal: usize,
        sort: Sort,
        envelope: Envelope,
        control_path: Vec<usize>,
    },
}
impl<Sort, Envelope> JointControlResult<Sort, Envelope> {
    /// Declared-control ports are only minted by the declared-control test harness.
    fn is_declared_control(&self) -> bool {
        #[cfg(test)]
        {
            matches!(self, Self::DeclaredControl { .. })
        }
        #[cfg(not(test))]
        {
            false
        }
    }
}

/// A typed projection of an existing original O packet, not an owning value.
#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OriginalInputResultPort<S> {
    pub(crate) output_ordinal: usize,
    pub(crate) sort: S,
    pub(crate) relation: Option<ResultLoan>,
}
#[cfg(test)]
impl<S> OriginalInputResultPort<S> {
    pub(crate) fn count_tokens(&self) -> usize {
        3usize.saturating_add(
            self.relation
                .as_ref()
                .map_or(0, |relation| 3usize.saturating_add(relation.path.len())),
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ControlEquation<Sort, Worker, DataToken, Envelope> {
    ScopeEnter {
        scope: ControlScope,
        parent: Option<ControlScope>,
    },
    ScopeExit {
        scope: ControlScope,
    },
    EnvelopeEqual {
        variable: Envelope,
        envelope: ControlEnvelope<Envelope>,
    },
    RetireJob {
        input: ControlIdentity,
        scope: ControlScope,
    },
    Input {
        input_ordinal: usize,
        identity: ControlIdentity,
    },
    Move {
        input: ControlIdentity,
        output: ControlIdentity,
    },
    Borrow {
        input: ControlIdentity,
        output: ControlIdentity,
        mode: ParameterMode,
    },
    Spawn {
        output: ControlIdentity,
        envelope: ControlEnvelope<Envelope>,
        pack: PendingControlPack<Sort, Worker, DataToken, Envelope>,
    },
    Join {
        input: ControlIdentity,
        output: ControlIdentity,
        envelope: ControlEnvelope<Envelope>,
        pack: PendingControlPack<Sort, Worker, DataToken, Envelope>,
    },
    ImportCaptures {
        owner: InputCaptureOwner,
        input_ordinal: usize,
        control_path: Vec<usize>,
        worker: Worker,
        envelope: ControlEnvelope<Envelope>,
        results: Vec<JointControlResult<Sort, Envelope>>,
    },
    #[cfg(test)]
    ImportResults {
        input: ControlIdentity,
        original_input: ControlIdentity,
        input_ordinal: usize,
        worker: Worker,
        ports: Rc<[OriginalInputResultPort<Sort>]>,
    },
    #[cfg(test)]
    MaterializeDeclaredControl {
        unpack_equation: usize,
        result_index: usize,
        output: ControlIdentity,
        entry: ControlEntry<Sort, Worker, DataToken, Envelope>,
    },
    /// One actual canonical replacement of a Task holder or retained job packet.
    TaskPacket {
        owner: InputCaptureOwner,
        before: PendingControlPack<Sort, Worker, DataToken, Envelope>,
        after: PendingControlPack<Sort, Worker, DataToken, Envelope>,
    },
    Unpack {
        input: ControlIdentity,
        envelope: ControlEnvelope<Envelope>,
        alternative: usize,
        results: Vec<JointControlResult<Sort, Envelope>>,
    },
    Drop {
        input: ControlIdentity,
        envelope: ControlEnvelope<Envelope>,
        packet: ControlPacket<Sort, Worker, DataToken, Envelope>,
    },
    Channel {
        input: Option<ControlIdentity>,
        operation: Option<crate::ast::CpuChannelOperation>,
        outputs: Vec<(
            ControlIdentity,
            ControlEntry<Sort, Worker, DataToken, Envelope>,
        )>,
        envelope: ControlEnvelope<Envelope>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReturnedControl<Sort, Worker, DataToken, Envelope> {
    pub(crate) output_ordinal: usize,
    pub(crate) identity: ControlIdentity,
    pub(crate) sort: Sort,
    pub(crate) envelope: ControlEnvelope<Envelope>,
    pub(crate) relation: Option<crate::ast::ResultLoan>,
    pub(crate) packet: ControlPacket<Sort, Worker, DataToken, Envelope>,
    pub(crate) path: Option<EnvelopePath>,
    pub(crate) alternative: Option<usize>,
}

/// A whole ordered relation. Consumers must bind all input envelopes and replay
/// all equations before publishing any result; this object grants no CPU permit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct JointControlSummary<Sort, Worker, DataToken, Envelope> {
    pub(crate) inputs: Vec<(usize, ControlIdentity)>,
    pub(crate) outputs: Vec<ReturnedControl<Sort, Worker, DataToken, Envelope>>,
    pub(crate) equations: Vec<ControlEquation<Sort, Worker, DataToken, Envelope>>,
    pub(crate) channels: Vec<(usize, Vec<usize>, ControlChannelIdentity)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ControlValue {
    pub(crate) identity: Option<ControlIdentity>,
    pub(crate) alternative: Option<usize>,
    pub(crate) pending: Option<ControlIdentity>,
}

#[derive(Debug)]
struct ControlAcquisitionIdentity {
    #[cfg(test)]
    parent: Option<Rc<ControlAcquisitionIdentity>>,
}
#[derive(Debug)]
struct ControlBindingIdentity {
    owner: Rc<()>,
    acquisition: Option<Rc<ControlAcquisitionIdentity>>,
}
#[derive(Clone, Debug)]
pub(crate) struct ControlBindingSeal(Rc<ControlBindingIdentity>);
impl ControlBindingSeal {
    pub(crate) fn same_binding(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
    #[cfg(test)]
    pub(crate) fn same_owner(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0.owner, &other.0.owner)
    }
    #[cfg(test)]
    pub(crate) fn same_acquisition(&self, other: &Self) -> bool {
        match (&self.0.acquisition, &other.0.acquisition) {
            (None, None) => true,
            (Some(a), Some(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }
    pub(crate) fn borrowed(&self) -> bool {
        self.0.acquisition.is_some()
    }
    #[cfg(test)]
    pub(crate) fn is_direct_reborrow_of(&self, parent: &Self) -> bool {
        self.same_owner(parent)
            && match (&self.0.acquisition, &parent.0.acquisition) {
                (Some(child), Some(parent)) => child
                    .parent
                    .as_ref()
                    .is_some_and(|actual| Rc::ptr_eq(actual, parent)),
                (Some(child), None) => child.parent.is_none(),
                _ => false,
            }
    }
}
#[derive(Clone, Debug)]
pub(crate) struct ControlCurrentSeal {
    binding: ControlBindingSeal,
    version: Rc<()>,
    live: bool,
    hidden: bool,
}
impl ControlCurrentSeal {
    pub(crate) fn binding(&self) -> &ControlBindingSeal {
        &self.binding
    }
    pub(crate) fn same_current(&self, other: &Self) -> bool {
        self.binding.same_binding(&other.binding)
            && Rc::ptr_eq(&self.version, &other.version)
            && self.live == other.live
            && self.hidden == other.hidden
    }
    pub(crate) fn live(&self) -> bool {
        self.live
    }
    pub(crate) fn hidden(&self) -> bool {
        self.hidden
    }
}
#[derive(Debug)]
struct ControlActionFact {
    previous: Option<ControlActionSeal>,
    ordinal: usize,
}
#[derive(Clone, Debug)]
pub(crate) struct ControlActionSeal(Rc<ControlActionFact>);
impl ControlActionSeal {
    pub(crate) fn same_action(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
    pub(crate) fn follows(&self, before: Option<&Self>) -> bool {
        match (self.0.previous.as_ref(), before) {
            (None, None) => self.0.ordinal == 0,
            (Some(a), Some(b)) => {
                a.same_action(b) && b.0.ordinal.checked_add(1) == Some(self.0.ordinal)
            }
            _ => false,
        }
    }
    pub(crate) fn ordinal(&self) -> usize {
        self.0.ordinal
    }
}
#[derive(Clone, Debug, Default)]
struct ControlExecutionProvenance {
    bindings: BTreeMap<ControlIdentity, ControlCurrentSeal>,
    head: Option<ControlActionSeal>,
    actions: Vec<ControlActionSeal>,
    packet_issuers: BTreeMap<InputCaptureOwner, Rc<()>>,
    extracted_versions: BTreeMap<InputCaptureOwner, ControlCurrentSeal>,
}
// Causal issuers are invocation-local evidence, not semantic alpha labels.
// Clones retain the issuers. Equality/freezing compare the complete semantic
// control graph instead; mapping an issuer must never create an execution.
impl PartialEq for ControlExecutionProvenance {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl Eq for ControlExecutionProvenance {}
impl ControlExecutionProvenance {
    fn insert_bound(&mut self, identity: ControlIdentity, binding: Option<ControlBindingSeal>) {
        self.bindings.insert(
            identity,
            ControlCurrentSeal {
                binding: binding.unwrap_or_else(|| {
                    ControlBindingSeal(Rc::new(ControlBindingIdentity {
                        owner: Rc::new(()),
                        acquisition: None,
                    }))
                }),
                version: Rc::new(()),
                live: true,
                hidden: false,
            },
        );
    }
    fn refine(
        &mut self,
        identity: ControlIdentity,
        live: bool,
        hidden: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let fact = self
            .bindings
            .get_mut(&identity)
            .ok_or_else(|| error("control mutation lacks its genuine binding stamp", span))?;
        fact.version = Rc::new(());
        fact.live = live;
        fact.hidden = hidden;
        Ok(())
    }
    fn borrowed_binding(
        &self,
        input: ControlIdentity,
        span: Span,
    ) -> Result<ControlBindingSeal, Diagnostic> {
        let source = self
            .bindings
            .get(&input)
            .filter(|fact| fact.live && !fact.hidden)
            .ok_or_else(|| error("control borrow lost its actual source binding", span))?
            .binding
            .clone();
        let acquisition = Rc::new(ControlAcquisitionIdentity {
            #[cfg(test)]
            parent: source.0.acquisition.clone(),
        });
        Ok(ControlBindingSeal(Rc::new(ControlBindingIdentity {
            owner: source.0.owner.clone(),
            acquisition: Some(acquisition),
        })))
    }
    fn record_action(&mut self, span: Span) -> Result<ControlActionSeal, Diagnostic> {
        let ordinal = self.head.as_ref().map_or(Ok(0), |head| {
            head.0
                .ordinal
                .checked_add(1)
                .ok_or_else(|| error("control action stamp ordinal exhausted", span))
        })?;
        if ordinal != self.actions.len() {
            return Err(error(
                "control action stamp log changed its exact execution prefix",
                span,
            ));
        }
        self.actions
            .try_reserve(1)
            .map_err(|_| error("control action stamp log reservation failed", span))?;
        let action = ControlActionSeal(Rc::new(ControlActionFact {
            previous: self.head.clone(),
            ordinal,
        }));
        self.actions.push(action.clone());
        self.head = Some(action.clone());
        Ok(action)
    }
    fn count_tokens(&self) -> usize {
        // Every acquisition and owner remains reachable through its issuing
        // binding in this retained ledger, including moved and ended handles.
        2usize
            .saturating_add(self.bindings.len().saturating_mul(10))
            .saturating_add(self.actions.len().saturating_mul(5))
            .saturating_add(self.packet_issuers.len().saturating_mul(3))
            .saturating_add(self.extracted_versions.len().saturating_mul(6))
    }
}

impl<S, W, D, E> ControlFlowState<S, W, D, E> {
    pub(crate) fn current_control_binding(
        &self,
        identity: ControlIdentity,
        span: Span,
    ) -> Result<&ControlCurrentSeal, Diagnostic> {
        self.execution
            .bindings
            .get(&identity)
            .ok_or_else(|| error("control has no genuine successful binding issuer", span))
    }
    pub(crate) fn control_action_head(&self) -> Option<&ControlActionSeal> {
        self.execution.head.as_ref()
    }
    /// Observe the actual invocation prefix without issuing control or source authority.
    pub(crate) fn current_namespace(&self, span: Span) -> Result<(u64, u64, u64, u64), Diagnostic> {
        Ok((
            self.arena
                .ok_or_else(|| error("CPU control proof arena exhausted", span))?,
            self.next_identity,
            self.next_scope,
            self.next_channel,
        ))
    }
    /// Observe the actual arena only; absence never creates a proof namespace.
    pub(crate) fn optional_namespace(&self) -> Option<ControlNamespace> {
        self.arena.map(|arena| ControlNamespace {
            arena,
            next_identity: self.next_identity,
            next_scope: self.next_scope,
            next_channel: self.next_channel,
            equations: self.equations.len(),
        })
    }
    pub(crate) fn namespace(&self, span: Span) -> Result<ControlNamespace, Diagnostic> {
        self.optional_namespace()
            .ok_or_else(|| error("selected control has no actual invocation namespace", span))
    }
}

/// Invocation-local affine relations. Raw identities carry no source authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ControlFlowState<Sort, Worker, DataToken, Envelope = Infallible> {
    arena: Option<u64>,
    next_identity: u64,
    next_scope: u64,
    next_channel: u64,
    input_channels: BTreeMap<usize, BTreeMap<Vec<usize>, ControlChannelIdentity>>,
    pub(crate) scopes: Vec<ControlScope>,
    pub(crate) live: BTreeMap<ControlIdentity, ControlEntry<Sort, Worker, DataToken, Envelope>>,
    pub(crate) inputs: Vec<(usize, ControlIdentity)>,
    pub(crate) equations: Vec<ControlEquation<Sort, Worker, DataToken, Envelope>>,
    pub(crate) parents: BTreeMap<ControlIdentity, (ControlIdentity, ParameterMode)>,
    pub(crate) hidden: BTreeSet<ControlIdentity>,
    pub(crate) pending_jobs: BTreeMap<ControlIdentity, ControlScope>,
    envelope_bindings: Vec<(Envelope, ControlEnvelope<Envelope>)>,
    execution: ControlExecutionProvenance,
    prepared_task_packets: BTreeSet<InputCaptureOwner>,
    /// Current holder/job route -> original ImportCaptures route and equation ordinal.
    /// Exactly one completed/retired transition may consume this authentic extraction.
    extracted_task_packets: BTreeMap<InputCaptureOwner, (InputCaptureOwner, usize)>,
}

impl<Sort, Worker, DataToken, Envelope> Default
    for ControlFlowState<Sort, Worker, DataToken, Envelope>
{
    fn default() -> Self {
        Self {
            arena: NEXT_ARENA
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
                    next.checked_add(1)
                })
                .ok(),
            next_identity: 0,
            next_scope: 0,
            scopes: Vec::new(),
            live: BTreeMap::new(),
            inputs: Vec::new(),
            equations: Vec::new(),
            parents: BTreeMap::new(),
            hidden: BTreeSet::new(),
            envelope_bindings: Vec::new(),
            pending_jobs: BTreeMap::new(),
            next_channel: 0,
            input_channels: BTreeMap::new(),
            execution: ControlExecutionProvenance::default(),
            prepared_task_packets: BTreeSet::new(),
            extracted_task_packets: BTreeMap::new(),
        }
    }
}

impl<Sort, Worker, DataToken, Envelope> Default
    for JointControlSummary<Sort, Worker, DataToken, Envelope>
{
    fn default() -> Self {
        Self {
            inputs: Vec::new(),
            outputs: Vec::new(),
            equations: Vec::new(),
            channels: Vec::new(),
        }
    }
}

impl<Sort, Worker, DataToken, Envelope> ControlFlowState<Sort, Worker, DataToken, Envelope>
where
    Sort: Copy + Eq,
    Worker: ControlWorker<Sort>,
    DataToken: Clone + Eq,
    Envelope: Copy + Eq,
{
    /// Pure queue equation identity, never an executable queue or native permit.
    pub(crate) fn new_channel_identity(
        &mut self,
        span: Span,
    ) -> Result<ControlChannelIdentity, Diagnostic> {
        if self.next_channel >= 4096 {
            return Err(error("CPU channel relation bound exhausted", span));
        }
        let identity = ControlChannelIdentity {
            arena: self
                .arena
                .ok_or_else(|| error("CPU control proof arena exhausted", span))?,
            ordinal: self.next_channel,
            birth: fresh_control_birth(span)?,
        };
        self.next_channel = self
            .next_channel
            .checked_add(1)
            .ok_or_else(|| error("CPU channel identity exhausted", span))?;
        Ok(identity)
    }

    /// A stable inherited channel variable. Different formal variables may alias
    /// one actual queue under authenticated simultaneous call substitution.
    pub(crate) fn input_channel(
        &mut self,
        input_ordinal: usize,
        control_path: &[usize],
        span: Span,
    ) -> Result<ControlChannelIdentity, Diagnostic> {
        if let Some(identity) = self
            .input_channels
            .get(&input_ordinal)
            .and_then(|paths| paths.get(control_path))
        {
            return Ok(*identity);
        }
        if control_path.len() > 128 {
            return Err(error("CPU inherited channel path bound exhausted", span));
        }
        let identity = self.new_channel_identity(span)?;
        self.input_channels
            .entry(input_ordinal)
            .or_default()
            .insert(control_path.to_vec(), identity);
        Ok(identity)
    }

    fn channel_inputs_snapshot(&self) -> Vec<(usize, Vec<usize>, ControlChannelIdentity)> {
        self.input_channels
            .iter()
            .flat_map(|(ordinal, paths)| {
                paths
                    .iter()
                    .map(move |(path, identity)| (*ordinal, path.clone(), *identity))
            })
            .collect()
    }

    /// Immutable semantic equation boundary, not source or runtime authority.
    pub(crate) fn event_count(&self) -> usize {
        self.equations.len()
    }

    fn insert_with_binding(
        &mut self,
        entry: ControlEntry<Sort, Worker, DataToken, Envelope>,
        binding: Option<ControlBindingSeal>,
        span: Span,
    ) -> Result<ControlIdentity, Diagnostic> {
        if entry
            .packet
            .channel_identity()
            .is_some_and(|channel| Some(channel.arena) != self.arena)
        {
            return Err(error(
                "CPU control packet carries another invocation channel identity",
                span,
            ));
        }
        if let ControlEnvelope::Fresh { scope } = entry.envelope
            && (Some(scope.arena) != self.arena || !self.scopes.contains(&scope))
        {
            return Err(error("CPU control carries a foreign or ended scope", span));
        }
        if self.live.len() >= 4096 || self.equations.len() >= 1_000_000 {
            return Err(error(
                "universal CPU control relation bound exhausted",
                span,
            ));
        }
        let identity = ControlIdentity {
            arena: self
                .arena
                .ok_or_else(|| error("CPU control proof arena exhausted", span))?,
            ordinal: self.next_identity,
            birth: fresh_control_birth(span)?,
        };
        self.next_identity = self
            .next_identity
            .checked_add(1)
            .ok_or_else(|| error("universal CPU control identity exhausted", span))?;
        self.live.insert(identity, entry);
        self.execution.insert_bound(identity, binding);
        Ok(identity)
    }

    pub(crate) fn insert(
        &mut self,
        entry: ControlEntry<Sort, Worker, DataToken, Envelope>,
        span: Span,
    ) -> Result<ControlIdentity, Diagnostic> {
        self.insert_with_binding(entry, None, span)
    }

    /// Restore custody moved into a canonical packet without minting a new owner.
    fn restore_packet_control(
        &mut self,
        original: ControlIdentity,
        entry: ControlEntry<Sort, Worker, DataToken, Envelope>,
        span: Span,
    ) -> Result<ControlIdentity, Diagnostic> {
        let binding = self
            .execution
            .bindings
            .get(&original)
            .filter(|fact| !fact.live && !fact.hidden)
            .ok_or_else(|| {
                error(
                    "saved control packet lost its actual consumed binding",
                    span,
                )
            })?
            .binding
            .clone();
        if self.live.keys().any(|identity| {
            self.execution
                .bindings
                .get(identity)
                .is_some_and(|fact| fact.live && fact.binding.same_binding(&binding))
        }) {
            return Err(error(
                "saved control packet already has a live affine owner",
                span,
            ));
        }
        self.insert_with_binding(entry, Some(binding), span)
    }

    pub(crate) fn entry(
        &self,
        identity: ControlIdentity,
        span: Span,
    ) -> Result<&ControlEntry<Sort, Worker, DataToken, Envelope>, Diagnostic> {
        self.live
            .get(&identity)
            .filter(|_| !self.hidden.contains(&identity))
            .ok_or_else(|| error("universal CPU control has already moved or ended", span))
    }

    pub(crate) fn consume(
        &mut self,
        identity: ControlIdentity,
        span: Span,
    ) -> Result<ControlEntry<Sort, Worker, DataToken, Envelope>, Diagnostic> {
        if self.entry(identity, span)?.mode != ParameterMode::Take {
            return Err(error("borrowed control cannot move or end its owner", span));
        }
        if self.parents.values().any(|(parent, _)| *parent == identity) {
            return Err(error(
                "cannot consume a CPU control while a synchronous loan remains live",
                span,
            ));
        }
        let entry = self
            .live
            .remove(&identity)
            .ok_or_else(|| error("control owner disappeared", span))?;
        self.execution.refine(identity, false, false, span)?;
        self.extracted_task_packets
            .remove(&InputCaptureOwner::Live(identity));
        self.execution
            .extracted_versions
            .remove(&InputCaptureOwner::Live(identity));
        Ok(entry)
    }

    pub(crate) fn current_scope(&self) -> Option<ControlScope> {
        self.scopes.last().copied()
    }

    pub(crate) fn is_live(&self, identity: ControlIdentity) -> bool {
        self.live.contains_key(&identity) && !self.hidden.contains(&identity)
    }

    pub(crate) fn select_alternative(
        &mut self,
        identity: ControlIdentity,
        alternative: Option<usize>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.entry(identity, span)?;
        let entry = self
            .live
            .get_mut(&identity)
            .ok_or_else(|| error("cannot refine an ended CPU control", span))?;
        entry.alternative = alternative;
        self.execution.refine(identity, true, false, span)
    }

    pub(crate) fn access(
        &self,
        identity: ControlIdentity,
        exclusive: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let entry = self.entry(identity, span)?;
        if exclusive && entry.mode == ParameterMode::In {
            return Err(error(
                "shared control loan cannot grant exclusive operation permission",
                span,
            ));
        }
        if self.parents.values().any(|(parent, mode)| {
            *parent == identity && (exclusive || *mode == ParameterMode::InOut)
        }) {
            return Err(error(
                "CPU control operation conflicts with a live synchronous loan",
                span,
            ));
        }
        Ok(())
    }

    pub(crate) fn borrow_control(
        &mut self,
        identity: ControlIdentity,
        mode: ParameterMode,
        span: Span,
    ) -> Result<ControlIdentity, Diagnostic> {
        if !matches!(mode, ParameterMode::In | ParameterMode::InOut) {
            return Err(error(
                "control loan requires an explicit shared or exclusive mode",
                span,
            ));
        }
        self.access(identity, mode == ParameterMode::InOut, span)?;
        let source = self.entry(identity, span)?.clone();
        let binding = self.execution.borrowed_binding(identity, span)?;
        let output =
            self.insert_with_binding(ControlEntry { mode, ..source }, Some(binding), span)?;
        self.parents.insert(output, (identity, mode));
        self.equations.push(ControlEquation::Borrow {
            input: identity,
            output,
            mode,
        });
        Ok(output)
    }

    pub(crate) fn new_scope(&mut self, span: Span) -> Result<ControlScope, Diagnostic> {
        if self.scopes.len() >= 128 {
            return Err(error("universal CPU scope depth exhausted", span));
        }
        let scope = ControlScope {
            arena: self
                .arena
                .ok_or_else(|| error("CPU control proof arena exhausted", span))?,
            ordinal: self.next_scope,
            birth: fresh_control_birth(span)?,
        };
        self.next_scope = self
            .next_scope
            .checked_add(1)
            .ok_or_else(|| error("universal CPU scope identity exhausted", span))?;
        let parent = self.scopes.last().copied();
        self.scopes.push(scope);
        self.equations
            .push(ControlEquation::ScopeEnter { scope, parent });
        Ok(scope)
    }

    pub(crate) fn resolved_envelope(
        &self,
        mut envelope: ControlEnvelope<Envelope>,
    ) -> ControlEnvelope<Envelope> {
        for _ in 0..=self.envelope_bindings.len() {
            let ControlEnvelope::Conditional(variable) = envelope else {
                return envelope;
            };
            let Some((_, next)) = self
                .envelope_bindings
                .iter()
                .find(|(key, _)| *key == variable)
            else {
                return envelope;
            };
            envelope = *next;
        }
        envelope
    }

    /// Record only a semantic adapter's explicit source-bound equality. This
    /// relation is not an assumption that an arbitrary unknown scope is fresh.
    pub(crate) fn bind_conditional_envelope(
        &mut self,
        variable: Envelope,
        expected: ControlEnvelope<Envelope>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let expected = self.resolved_envelope(expected);
        let current = self.resolved_envelope(ControlEnvelope::Conditional(variable));
        if current == expected {
            return Ok(());
        }
        if current != ControlEnvelope::Conditional(variable) {
            return Err(error(
                "CPU conditional envelope conflicts with its authenticated equality",
                span,
            ));
        }
        if self.envelope_bindings.len() >= 4096 || self.equations.len() >= 1_000_000 {
            return Err(error(
                "CPU conditional envelope equation bound exhausted",
                span,
            ));
        }
        if let ControlEnvelope::Fresh { scope } = expected
            && !self.scopes.contains(&scope)
        {
            return Err(error(
                "CPU conditional envelope names an absent lexical scope",
                span,
            ));
        }
        self.envelope_bindings.push((variable, expected));
        self.equations.push(ControlEquation::EnvelopeEqual {
            variable,
            envelope: expected,
        });
        Ok(())
    }

    pub(crate) fn retire_job(
        &mut self,
        input: ControlIdentity,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let scope = self.pending_jobs.remove(&input).ok_or_else(|| {
            error(
                "CPU pending job has already retired or belongs to another invocation",
                span,
            )
        })?;
        self.extracted_task_packets
            .remove(&InputCaptureOwner::Pending { job: input, scope });
        self.execution
            .extracted_versions
            .remove(&InputCaptureOwner::Pending { job: input, scope });
        self.equations
            .push(ControlEquation::RetireJob { input, scope });
        Ok(())
    }

    pub(crate) fn close_scope(
        &mut self,
        scope: ControlScope,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.scopes.last() != Some(&scope) {
            return Err(error(
                "universal CPU scopes must close in lexical order",
                span,
            ));
        }
        if self.live.values().any(|entry| {
            self.resolved_envelope(entry.envelope) == (ControlEnvelope::Fresh { scope })
        }) {
            return Err(error(
                "fresh CPU control still escapes its lexical cleanup boundary",
                span,
            ));
        }
        if self.pending_jobs.values().any(|pending| *pending == scope) {
            return Err(error(
                "CPU scope still owns an admitted or unresolved job obligation",
                span,
            ));
        }
        self.scopes.pop();
        self.equations.push(ControlEquation::ScopeExit { scope });
        Ok(())
    }

    pub(crate) fn move_control(
        &mut self,
        input: ControlIdentity,
        span: Span,
    ) -> Result<ControlIdentity, Diagnostic> {
        self.entry(input, span)?;
        self.validate_live_extraction(input, span)?;
        if self.parents.values().any(|(parent, _)| *parent == input) {
            return Err(error(
                "cannot move a control with a live descendant loan",
                span,
            ));
        }
        let binding = self
            .execution
            .bindings
            .get(&input)
            .filter(|fact| fact.live && !fact.hidden)
            .ok_or_else(|| error("control move lost its genuine actual binding", span))?
            .binding
            .clone();
        let entry = self
            .live
            .remove(&input)
            .ok_or_else(|| error("CPU control has already moved or ended", span))?;
        self.execution.refine(input, false, false, span)?;
        let parent = self.parents.remove(&input);
        let output = self.insert_with_binding(entry, Some(binding), span)?;
        if let Some(parent) = parent {
            self.parents.insert(output, parent);
        }
        if let Some(extracted) = self
            .extracted_task_packets
            .remove(&InputCaptureOwner::Live(input))
        {
            self.extracted_task_packets
                .insert(InputCaptureOwner::Live(output), extracted);
            self.execution
                .extracted_versions
                .remove(&InputCaptureOwner::Live(input));
            let current = self.current_control_binding(output, span)?.clone();
            self.execution
                .extracted_versions
                .insert(InputCaptureOwner::Live(output), current);
        }
        self.equations.push(ControlEquation::Move { input, output });
        Ok(output)
    }

    fn origin_encloses(
        &self,
        origin: &CaptureOrigin<Envelope>,
        scope: ControlScope,
        span: Span,
    ) -> Result<(), Diagnostic> {
        match origin {
            CaptureOrigin::DataInput { .. } => Ok(()),
            #[cfg(test)]
            CaptureOrigin::DeclarationData { .. } => Err(error(
                "a conditional packet token alone does not prove an enclosing borrowed root",
                span,
            )),
            CaptureOrigin::LocalData { born_in: None, .. }
            | CaptureOrigin::EnvelopeData { born_in: None, .. } => Ok(()),
            CaptureOrigin::LocalData {
                born_in: Some(birth),
                ..
            }
            | CaptureOrigin::EnvelopeData {
                born_in: Some(birth),
                ..
            } => {
                let source = self.scopes.iter().position(|candidate| candidate == birth);
                let target = self.scopes.iter().position(|candidate| *candidate == scope);
                if matches!((source, target), (Some(source), Some(target)) if source < target) {
                    Ok(())
                } else {
                    Err(error(
                        "CPU borrowed capture and every ancestor must strictly enclose the fresh scope",
                        span,
                    ))
                }
            }
            CaptureOrigin::Control { .. } => Err(error("CPU launch cannot borrow a control", span)),
        }
    }

    pub(crate) fn discard(&mut self, input: ControlIdentity, span: Span) -> Result<(), Diagnostic> {
        self.entry(input, span)?;
        if self.parents.values().any(|(parent, _)| *parent == input) {
            if self.entry(input, span)?.mode == ParameterMode::Take {
                return Err(error(
                    "cannot end an owning control with a live descendant loan",
                    span,
                ));
            }
            let entry = self.entry(input, span)?.clone();
            self.hidden.insert(input);
            self.execution.refine(input, true, true, span)?;
            self.extracted_task_packets
                .remove(&InputCaptureOwner::Live(input));
            self.execution
                .extracted_versions
                .remove(&InputCaptureOwner::Live(input));
            self.equations.push(ControlEquation::Drop {
                input,
                envelope: entry.envelope,
                packet: entry.packet,
            });
            return Ok(());
        }
        let entry = self
            .live
            .remove(&input)
            .ok_or_else(|| error("CPU control has already moved or ended", span))?;
        self.execution.refine(input, false, false, span)?;
        self.extracted_task_packets
            .remove(&InputCaptureOwner::Live(input));
        self.execution
            .extracted_versions
            .remove(&InputCaptureOwner::Live(input));
        let mut parent = self.parents.remove(&input).map(|(parent, _)| parent);
        while let Some(identity) = parent {
            if !self.hidden.contains(&identity)
                || self.parents.values().any(|(parent, _)| *parent == identity)
            {
                break;
            }
            self.hidden.remove(&identity);
            self.live.remove(&identity);
            self.execution.refine(identity, false, false, span)?;
            self.extracted_task_packets
                .remove(&InputCaptureOwner::Live(identity));
            self.execution
                .extracted_versions
                .remove(&InputCaptureOwner::Live(identity));
            parent = self.parents.remove(&identity).map(|(parent, _)| parent);
        }
        // This records handle retirement only. Scope-owned admitted jobs and
        // capture protection remain obligations of the enclosing scope equation.
        self.equations.push(ControlEquation::Drop {
            input,
            envelope: entry.envelope,
            packet: entry.packet,
        });
        Ok(())
    }

    pub(crate) fn validate_returned_control(
        &self,
        input: ControlIdentity,
        relation: Option<&crate::ast::ResultLoan>,
        span: Span,
    ) -> Result<&ControlEntry<Sort, Worker, DataToken, Envelope>, Diagnostic> {
        let entry = self.entry(input, span)?;
        if matches!(
            self.resolved_envelope(entry.envelope),
            ControlEnvelope::Fresh { .. }
        ) {
            return Err(error(
                "a fresh CPU scope control cannot become a function result",
                span,
            ));
        }
        if let Some(relation) = relation {
            if !relation.path.is_empty()
                || self.resolved_envelope(entry.envelope)
                    != (ControlEnvelope::Input {
                        input_ordinal: relation.input,
                    })
                || !matches!(entry.mode, ParameterMode::In | ParameterMode::InOut)
                || relation.mode == ParameterMode::InOut && entry.mode != ParameterMode::InOut
                || !matches!(relation.mode, ParameterMode::In | ParameterMode::InOut)
            {
                return Err(error(
                    "returned control loan must preserve its whole original input envelope and permission",
                    span,
                ));
            }
        } else if entry.mode != ParameterMode::Take {
            return Err(error(
                "a synchronous control loan cannot become an owning result",
                span,
            ));
        }
        Ok(entry)
    }

    pub(crate) fn returned_control(
        &self,
        input: ControlIdentity,
        output_ordinal: usize,
        relation: Option<&crate::ast::ResultLoan>,
        span: Span,
    ) -> Result<ReturnedControl<Sort, Worker, DataToken, Envelope>, Diagnostic> {
        let entry = self.validate_returned_control(input, relation, span)?;
        Ok(ReturnedControl {
            output_ordinal,
            identity: input,
            sort: entry.sort,
            envelope: entry.envelope,
            packet: entry.packet.clone(),
            relation: relation.cloned(),
            path: entry.path.clone(),
            alternative: entry.alternative,
        })
    }

    pub(crate) fn summary(
        &self,
        outputs: Vec<ReturnedControl<Sort, Worker, DataToken, Envelope>>,
        span: Span,
    ) -> Result<JointControlSummary<Sort, Worker, DataToken, Envelope>, Diagnostic> {
        if !self.scopes.is_empty() {
            return Err(error(
                "universal CPU summary still contains an open fresh scope",
                span,
            ));
        }
        if !self.prepared_task_packets.is_empty() {
            return Err(error(
                "universal CPU summary still contains an uninstalled actual task packet",
                span,
            ));
        }
        for output in &outputs {
            let expected = self.returned_control(
                output.identity,
                output.output_ordinal,
                output.relation.as_ref(),
                span,
            )?;
            if *output != expected {
                return Err(error(
                    "universal CPU returned control relation changed before export",
                    span,
                ));
            }
        }
        if self.live.iter().any(|(identity, entry)| {
            entry.mode == ParameterMode::Take
                && !outputs.iter().any(|output| output.identity == *identity)
        }) {
            return Err(error(
                "universal CPU summary omits an affine cleanup obligation",
                span,
            ));
        }
        Ok(JointControlSummary {
            inputs: self.inputs.clone(),
            outputs,
            equations: self.equations.clone(),
            channels: self.channel_inputs_snapshot(),
        })
    }

    fn worker_shape(worker: &Worker, span: Span) -> Result<(), Diagnostic> {
        if worker.inputs().len() != worker.modes().len()
            || worker.outputs().len() != worker.relations().len()
            || worker.relations().iter().flatten().any(|relation| {
                relation.input >= worker.inputs().len()
                    || !matches!(relation.mode, ParameterMode::In | ParameterMode::InOut)
            })
        {
            return Err(error(
                "CPU worker lacks its complete ordered mode/result relationships",
                span,
            ));
        }
        Ok(())
    }

    fn checked_header(
        adapter: &mut impl ControlSemantics<Sort, Worker>,
        entry: &ControlEntry<Sort, Worker, DataToken, Envelope>,
        span: Span,
    ) -> Result<ControlHeader<Sort, Worker>, Diagnostic> {
        let header = adapter.header(entry.sort, span)?.ok_or_else(|| {
            error(
                "CPU relation lacks its exact normalized control header",
                span,
            )
        })?;
        match (&header, &entry.packet) {
            (ControlHeader::Task { worker, .. }, ControlPacket::Task(pack)) => {
                Self::worker_shape(worker, span)?;
                adapter.equate_worker(pack.worker(), worker, span)?;
                #[cfg(test)]
                if let PendingControlPack::Conditional { envelope, .. } = pack
                    && entry.envelope != ControlEnvelope::Conditional(*envelope)
                {
                    return Err(error(
                        "conditional control packet changed its sealed envelope variable",
                        span,
                    ));
                }
            }
            (
                ControlHeader::Channel {
                    kind: ChannelControlKind::Sender | ChannelControlKind::Receiver,
                    payload,
                },
                ControlPacket::Endpoint {
                    payload: actual, ..
                },
            )
            | (
                ControlHeader::Channel {
                    kind: ChannelControlKind::Send,
                    payload,
                },
                ControlPacket::Send {
                    payload: actual, ..
                },
            )
            | (
                ControlHeader::Channel {
                    kind: ChannelControlKind::Receive,
                    payload,
                },
                ControlPacket::Receive {
                    payload: actual, ..
                },
            ) => adapter.equate(*actual, *payload, span)?,
            (ControlHeader::TaskError, ControlPacket::Error)
                if entry.envelope == ControlEnvelope::ScopeFree => {}
            _ => {
                return Err(error(
                    "CPU packet differs from its complete indexed control header",
                    span,
                ));
            }
        }
        Ok(header)
    }

    pub(crate) fn bind_input(
        &mut self,
        adapter: &mut impl ControlSemantics<Sort, Worker>,
        input_ordinal: usize,
        sort: Sort,
        mode: ParameterMode,
        span: Span,
    ) -> Result<ControlIdentity, Diagnostic> {
        if mode == ParameterMode::Copy
            || self
                .inputs
                .iter()
                .any(|(ordinal, _)| *ordinal == input_ordinal)
        {
            return Err(error(
                "CPU control input must have one exact non-Copy ordinal",
                span,
            ));
        }
        let header = adapter
            .header(sort, span)?
            .ok_or_else(|| error("CPU relation input lacks normalized control identity", span))?;
        let scope_free = header == ControlHeader::TaskError;
        let packet = match header {
            ControlHeader::Task { worker, .. } => {
                Self::worker_shape(&worker, span)?;
                ControlPacket::Task(PendingControlPack::Input {
                    input_ordinal,
                    control_path: Vec::new(),
                    worker,
                })
            }
            ControlHeader::Channel {
                kind: ChannelControlKind::Sender | ChannelControlKind::Receiver,
                payload,
            } => ControlPacket::Endpoint {
                payload,
                channel: self.input_channel(input_ordinal, &[], span)?,
            },
            ControlHeader::Channel {
                kind: ChannelControlKind::Send,
                payload,
            } => ControlPacket::Send {
                payload,
                channel: self.input_channel(input_ordinal, &[], span)?,
                message: CaptureOrigin::EnvelopeData {
                    input_ordinal,
                    control_path: Vec::new(),
                    slot: EnvelopeDataSlot::Message,
                    projection: Vec::new(),
                    born_in: None,
                },
            },
            ControlHeader::Channel {
                kind: ChannelControlKind::Receive,
                payload,
            } => ControlPacket::Receive {
                payload,
                channel: self.input_channel(input_ordinal, &[], span)?,
            },
            ControlHeader::TaskError => ControlPacket::Error,
        };
        let envelope = if scope_free {
            ControlEnvelope::ScopeFree
        } else {
            ControlEnvelope::Input { input_ordinal }
        };
        let binding = ControlBindingSeal(Rc::new(ControlBindingIdentity {
            owner: Rc::new(()),
            acquisition: matches!(mode, ParameterMode::In | ParameterMode::InOut).then(|| {
                Rc::new(ControlAcquisitionIdentity {
                    #[cfg(test)]
                    parent: None,
                })
            }),
        }));
        let identity = self.insert_with_binding(
            ControlEntry {
                sort,
                envelope,
                mode,
                packet,
                alternative: None,
                path: Some(EnvelopePath {
                    input_ordinal,
                    control_path: Vec::new(),
                }),
            },
            Some(binding),
            span,
        )?;
        self.inputs.push((input_ordinal, identity));
        self.equations.push(ControlEquation::Input {
            input_ordinal,
            identity,
        });
        Ok(identity)
    }

    pub(crate) fn spawn(
        &mut self,
        adapter: &mut impl ControlSemantics<Sort, Worker>,
        scope: ControlScope,
        worker: Worker,
        slots: Vec<ControlSlot<Sort, DataToken, Envelope>>,
        span: Span,
    ) -> Result<ControlIdentity, Diagnostic> {
        Self::worker_shape(&worker, span)?;
        if !self.scopes.contains(&scope) || slots.len() != worker.inputs().len() {
            return Err(error(
                "CPU spawn requires an active exact scope and complete capture pack",
                span,
            ));
        }
        let envelope = ControlEnvelope::Fresh { scope };
        for (ordinal, slot) in slots.iter().enumerate() {
            if slot.input_ordinal != ordinal || slot.mode != worker.modes()[ordinal] {
                return Err(error(
                    "CPU capture ordinal or mode differs from its worker",
                    span,
                ));
            }
            adapter.equate(slot.sort, worker.inputs()[ordinal], span)?;
            if let CaptureOrigin::Control { identity } = slot.origin {
                let entry = self.entry(identity, span)?;
                Self::checked_header(adapter, entry, span)?;
                if slot.mode != ParameterMode::Take
                    || self.resolved_envelope(entry.envelope) != envelope
                        && entry.envelope != ControlEnvelope::ScopeFree
                {
                    return Err(error(
                        "moved CPU control must retain the destination's exact scope envelope",
                        span,
                    ));
                }
                adapter.equate(entry.sort, slot.sort, span)?;
            } else {
                if adapter.header(slot.sort, span)?.is_some() {
                    return Err(error(
                        "CPU control capture lacks its exact original control identity",
                        span,
                    ));
                }
                if matches!(slot.mode, ParameterMode::In | ParameterMode::InOut) {
                    self.origin_encloses(&slot.origin, scope, span)?;
                    for ancestor in &slot.ancestors {
                        self.origin_encloses(ancestor, scope, span)?;
                    }
                }
            }
        }
        let sort = adapter.sort(
            &ControlHeader::Task {
                kind: TaskControlKind::Spawn,
                worker: worker.clone(),
            },
            span,
        )?;
        let mut controls = Vec::new();
        for slot in &slots {
            if let CaptureOrigin::Control { identity } = slot.origin {
                controls.push((identity, self.consume(identity, span)?));
            }
        }
        let pack = PendingControlPack::Captured {
            worker,
            slots,
            controls,
        };
        let output = self.insert(
            ControlEntry {
                sort,
                envelope,
                mode: ParameterMode::Take,
                packet: ControlPacket::Task(pack.clone()),
                alternative: None,
                path: None,
            },
            span,
        )?;
        self.pending_jobs.insert(output, scope);
        self.equations.push(ControlEquation::Spawn {
            output,
            envelope,
            pack,
        });
        Ok(output)
    }

    pub(crate) fn join(
        &mut self,
        adapter: &mut impl ControlSemantics<Sort, Worker>,
        input: ControlIdentity,
        span: Span,
    ) -> Result<ControlIdentity, Diagnostic> {
        self.validate_live_extraction(input, span)?;
        let header = Self::checked_header(adapter, self.entry(input, span)?, span)?;
        let ControlHeader::Task {
            kind: TaskControlKind::Task,
            worker,
        } = header
        else {
            return Err(error("task.join requires an exact Task control", span));
        };
        let sort = adapter.sort(
            &ControlHeader::Task {
                kind: TaskControlKind::Outcome,
                worker,
            },
            span,
        )?;
        let extracted = self
            .extracted_task_packets
            .get(&InputCaptureOwner::Live(input))
            .copied();
        let mut entry = self.consume(input, span)?;
        let ControlPacket::Task(pack) = &entry.packet else {
            return Err(error(
                "task.join lost its whole pending capture envelope",
                span,
            ));
        };
        let envelope = entry.envelope;
        let pack = pack.clone();
        entry.sort = sort;
        let output = self.insert(entry, span)?;
        if let Some(extracted) = extracted {
            self.extracted_task_packets
                .insert(InputCaptureOwner::Live(output), extracted);
            let current = self.current_control_binding(output, span)?.clone();
            self.execution
                .extracted_versions
                .insert(InputCaptureOwner::Live(output), current);
        }
        self.equations.push(ControlEquation::Join {
            input,
            output,
            envelope,
            pack,
        });
        Ok(output)
    }

    /// Expand one actual inherited K packet, never a sort-only subparameter.
    /// The caller precharges the retained packet and complete equation scan.
    pub(crate) fn take_original_input_captures(
        &mut self,
        adapter: &mut impl ControlSemantics<Sort, Worker>,
        custody: OriginalInputCaptureCustody<'_, Sort, Worker, DataToken, Envelope>,
        span: Span,
    ) -> Result<Vec<JointControlResult<Sort, Envelope>>, Diagnostic> {
        let (owner, envelope, retained) = match &custody {
            OriginalInputCaptureCustody::Live(input) => {
                self.access(*input, true, span)?;
                let entry = self.entry(*input, span)?;
                if entry.mode != ParameterMode::Take
                    || !matches!(
                        Self::checked_header(adapter, entry, span)?,
                        ControlHeader::Task {
                            kind: TaskControlKind::Task,
                            ..
                        }
                    )
                {
                    return Err(error(
                        "inherited capture import requires one owning pending Task",
                        span,
                    ));
                }
                let ControlPacket::Task(pack) = &entry.packet else {
                    return Err(error(
                        "inherited capture import lost its actual task packet",
                        span,
                    ));
                };
                (
                    InputCaptureOwner::Live(*input),
                    entry.envelope,
                    pack.clone(),
                )
            }
            OriginalInputCaptureCustody::Pending { job, scope, pack } => {
                if self.pending_jobs.get(job) != Some(scope) || !self.scopes.contains(scope) {
                    return Err(error(
                        "inherited capture import changed its retained job or active scope",
                        span,
                    ));
                }
                let expected = self
                    .equations
                    .iter()
                    .find_map(|equation| match equation {
                        ControlEquation::Spawn { output, pack, .. } if output == job => {
                            Some(pack.worker())
                        }
                        _ => None,
                    })
                    .ok_or_else(|| {
                        error(
                            "retained capture import has no original admitted worker",
                            span,
                        )
                    })?;
                adapter.equate_worker(pack.worker(), expected, span)?;
                self.check_retained_task_phase(
                    InputCaptureOwner::Pending {
                        job: *job,
                        scope: *scope,
                    },
                    &**pack,
                    span,
                )?;
                (
                    InputCaptureOwner::Pending {
                        job: *job,
                        scope: *scope,
                    },
                    ControlEnvelope::Fresh { scope: *scope },
                    (**pack).clone(),
                )
            }
        };
        let PendingControlPack::Input {
            input_ordinal,
            control_path,
            worker,
        } = retained
        else {
            return Err(error(
                "inherited capture packet has already expanded or completed",
                span,
            ));
        };
        let mut results = Vec::new();
        self.unpack_original_input_captures(
            adapter,
            owner,
            input_ordinal,
            control_path,
            worker.clone(),
            envelope,
            &mut results,
            span,
        )?;
        match custody {
            OriginalInputCaptureCustody::Live(input) => {
                self.live
                    .get_mut(&input)
                    .ok_or_else(|| {
                        error("inherited capture import lost its original holder", span)
                    })?
                    .packet = ControlPacket::Task(PendingControlPack::Retired { worker });
                self.execution.refine(input, true, false, span)?;
            }
            OriginalInputCaptureCustody::Pending { pack, .. } => {
                *pack = PendingControlPack::Retired { worker };
            }
        }
        let imported = self.equations.len().checked_sub(1).ok_or_else(|| {
            error(
                "inherited capture import lost its recorded original equation",
                span,
            )
        })?;
        self.extracted_task_packets.insert(owner, (owner, imported));
        if let InputCaptureOwner::Live(input) = owner {
            let current = self.current_control_binding(input, span)?.clone();
            self.execution.extracted_versions.insert(owner, current);
        }
        Ok(results)
    }

    fn original_input_subcontrol(
        &mut self,
        adapter: &mut impl ControlSemantics<Sort, Worker>,
        input_ordinal: usize,
        control_path: Vec<usize>,
        sort: Sort,
        envelope: ControlEnvelope<Envelope>,
        span: Span,
    ) -> Result<ControlIdentity, Diagnostic> {
        let header = adapter.header(sort, span)?.ok_or_else(|| {
            error(
                "CPU original nested control parameter has an ordinary data sort",
                span,
            )
        })?;
        let packet = match header {
            ControlHeader::Task { worker, .. } => {
                Self::worker_shape(&worker, span)?;
                ControlPacket::Task(PendingControlPack::Input {
                    input_ordinal,
                    control_path: control_path.clone(),
                    worker,
                })
            }
            ControlHeader::Channel {
                kind: ChannelControlKind::Sender | ChannelControlKind::Receiver,
                payload,
            } => ControlPacket::Endpoint {
                payload,
                channel: self.input_channel(input_ordinal, &control_path, span)?,
            },
            ControlHeader::Channel {
                kind: ChannelControlKind::Send,
                payload,
            } => ControlPacket::Send {
                payload,
                channel: self.input_channel(input_ordinal, &control_path, span)?,
                message: CaptureOrigin::EnvelopeData {
                    input_ordinal,
                    control_path: control_path.clone(),
                    slot: EnvelopeDataSlot::Message,
                    projection: Vec::new(),
                    born_in: None,
                },
            },
            ControlHeader::Channel {
                kind: ChannelControlKind::Receive,
                payload,
            } => ControlPacket::Receive {
                payload,
                channel: self.input_channel(input_ordinal, &control_path, span)?,
            },
            ControlHeader::TaskError => ControlPacket::Error,
        };
        self.insert(
            ControlEntry {
                sort,
                envelope: if matches!(packet, ControlPacket::Error) {
                    ControlEnvelope::ScopeFree
                } else {
                    envelope
                },
                mode: ParameterMode::Take,
                packet,
                alternative: None,
                path: Some(EnvelopePath {
                    input_ordinal,
                    control_path,
                }),
            },
            span,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn unpack_original_input_captures(
        &mut self,
        adapter: &mut impl ControlSemantics<Sort, Worker>,
        owner: InputCaptureOwner,
        input_ordinal: usize,
        control_path: Vec<usize>,
        worker: Worker,
        envelope: ControlEnvelope<Envelope>,
        results: &mut Vec<JointControlResult<Sort, Envelope>>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        Self::worker_shape(&worker, span)?;
        if self.equations.iter().any(|equation| {
            matches!(equation,
            ControlEquation::ImportCaptures { input_ordinal: input, control_path: path, .. }
                if *input == input_ordinal && *path == control_path)
        }) {
            return Err(error(
                "the same original inherited capture packet cannot expand twice",
                span,
            ));
        }
        for (sort, mode) in worker.inputs().iter().zip(worker.modes()) {
            if adapter.header(*sort, span)?.is_some() && *mode != ParameterMode::Take {
                return Err(error(
                    "CPU original nested control capture cannot have borrowed or Copy mode",
                    span,
                ));
            }
        }
        let start = results.len();
        for (ordinal, (sort, mode)) in worker.inputs().iter().zip(worker.modes()).enumerate() {
            if !matches!(mode, ParameterMode::Copy | ParameterMode::Take) {
                continue;
            }
            let origin = if adapter.header(*sort, span)?.is_some() {
                if *mode != ParameterMode::Take {
                    return Err(error(
                        "CPU original nested control capture cannot have Copy mode",
                        span,
                    ));
                }
                let mut nested = control_path.clone();
                nested.push(ordinal);
                CaptureOrigin::Control {
                    identity: self.original_input_subcontrol(
                        adapter,
                        input_ordinal,
                        nested,
                        *sort,
                        envelope,
                        span,
                    )?,
                }
            } else {
                CaptureOrigin::EnvelopeData {
                    input_ordinal,
                    control_path: control_path.clone(),
                    slot: EnvelopeDataSlot::Capture(ordinal),
                    projection: Vec::new(),
                    born_in: None,
                }
            };
            results.push(JointControlResult::Recovered {
                input_ordinal: ordinal,
                sort: *sort,
                origin,
            });
        }
        self.equations.push(ControlEquation::ImportCaptures {
            owner,
            input_ordinal,
            control_path,
            worker,
            envelope,
            results: results[start..].to_vec(),
        });
        Ok(())
    }

    pub(crate) fn unpack(
        &mut self,
        adapter: &mut impl ControlSemantics<Sort, Worker>,
        input: ControlIdentity,
        alternative: usize,
        span: Span,
    ) -> Result<Vec<JointControlResult<Sort, Envelope>>, Diagnostic> {
        let entry = self.entry(input, span)?;
        if entry
            .alternative
            .is_some_and(|selected| selected != alternative)
        {
            return Err(error(
                "outcome arm differs from its live CPU alternative",
                span,
            ));
        }
        let header = Self::checked_header(adapter, entry, span)?;
        let entry = self.consume(input, span)?;
        let envelope = entry.envelope;
        let mut results = Vec::new();
        match (entry.packet, header) {
            (
                ControlPacket::Task(pack),
                ControlHeader::Task {
                    kind: TaskControlKind::Spawn,
                    worker,
                },
            ) if alternative < 6 => {
                if alternative == 0 {
                    let sort = adapter.sort(
                        &ControlHeader::Task {
                            kind: TaskControlKind::Task,
                            worker,
                        },
                        span,
                    )?;
                    let identity = self.insert(
                        ControlEntry {
                            sort,
                            envelope,
                            mode: entry.mode,
                            packet: ControlPacket::Task(pack),
                            alternative: None,
                            path: entry.path,
                        },
                        span,
                    )?;
                    results.push(JointControlResult::Control {
                        output_ordinal: 0,
                        identity,
                    });
                } else {
                    match pack {
                        PendingControlPack::Captured {
                            slots, controls, ..
                        } => {
                            let mut controls: BTreeMap<_, _> = controls.into_iter().collect();
                            for slot in slots {
                                if !matches!(slot.mode, ParameterMode::Copy | ParameterMode::Take) {
                                    continue;
                                }
                                let origin = match slot.origin {
                                    CaptureOrigin::Control { identity } => {
                                        let saved = controls.remove(&identity)
                                            .ok_or_else(|| error("CPU rejection lost an original moved control packet", span))?;
                                        CaptureOrigin::Control {
                                            identity: self
                                                .restore_packet_control(identity, saved, span)?,
                                        }
                                    }
                                    origin => origin,
                                };
                                results.push(JointControlResult::Recovered {
                                    input_ordinal: slot.input_ordinal,
                                    sort: slot.sort,
                                    origin,
                                });
                            }
                            if !controls.is_empty() {
                                return Err(error(
                                    "CPU rejection omits a saved moved control",
                                    span,
                                ));
                            }
                        }
                        PendingControlPack::Input {
                            input_ordinal,
                            control_path,
                            worker,
                        } => {
                            self.unpack_original_input_captures(
                                adapter,
                                InputCaptureOwner::Live(input),
                                input_ordinal,
                                control_path,
                                worker,
                                envelope,
                                &mut results,
                                span,
                            )?;
                        }
                        #[cfg(test)]
                        PendingControlPack::Conditional {
                            worker,
                            envelope,
                            control_path,
                        } => {
                            for (ordinal, (sort, mode)) in
                                worker.inputs().iter().zip(worker.modes()).enumerate()
                            {
                                if adapter.header(*sort, span)?.is_some() {
                                    if *mode != ParameterMode::Take {
                                        return Err(error(
                                            "CPU declaration cannot launch a borrowed control capture",
                                            span,
                                        ));
                                    }
                                    let mut nested_path = control_path.clone();
                                    nested_path.push(ordinal);
                                    results.push(JointControlResult::DeclaredControl {
                                        input_ordinal: ordinal,
                                        sort: *sort,
                                        envelope,
                                        control_path: nested_path,
                                    });
                                } else if matches!(mode, ParameterMode::Copy | ParameterMode::Take)
                                {
                                    results.push(JointControlResult::Recovered {
                                        input_ordinal: ordinal,
                                        sort: *sort,
                                        origin: CaptureOrigin::DeclarationData {
                                            envelope,
                                            control_path: control_path.clone(),
                                            slot: EnvelopeDataSlot::Capture(ordinal),
                                            projection: Vec::new(),
                                        },
                                    });
                                }
                            }
                        }
                        PendingControlPack::Completed { .. }
                        | PendingControlPack::Retired { .. } => {
                            return Err(error(
                                "completed task packet cannot become a spawn rejection",
                                span,
                            ));
                        }
                    }
                }
            }
            (
                ControlPacket::Task(pack),
                ControlHeader::Task {
                    kind: TaskControlKind::Outcome,
                    ..
                },
            ) if alternative < 3 => {
                if alternative == 0 {
                    let (worker, mut controls, inherited, packet_path) = match pack {
                        PendingControlPack::Completed {
                            worker, controls, ..
                        } => (worker, controls, false, Vec::new()),
                        PendingControlPack::Input {
                            worker,
                            control_path,
                            ..
                        } => (worker, Vec::new(), true, control_path),
                        #[cfg(test)]
                        PendingControlPack::Conditional {
                            worker,
                            control_path,
                            ..
                        } => (worker, Vec::new(), true, control_path),
                        PendingControlPack::Captured { .. }
                        | PendingControlPack::Retired { .. } => {
                            return Err(error(
                                "CPU completed outcome lacks its completed or inherited packet",
                                span,
                            ));
                        }
                    };
                    for (ordinal, sort) in worker.outputs().iter().enumerate() {
                        if let Some(relation) = &worker.relations()[ordinal] {
                            results.push(JointControlResult::Borrowed {
                                output_ordinal: ordinal,
                                sort: *sort,
                                envelope,
                                capture_input_ordinal: relation.input,
                                path: relation.path.clone(),
                                mode: relation.mode,
                                control_path: entry.path.as_ref().map_or_else(
                                    || packet_path.clone(),
                                    |path| path.control_path.clone(),
                                ),
                            });
                        } else if let Some(header) = adapter.header(*sort, span)? {
                            if header != ControlHeader::TaskError {
                                return Err(error(
                                    "worker results cannot contain a scoped CPU control",
                                    span,
                                ));
                            }
                            let (original, saved) = if let Some(index) = controls
                                .iter()
                                .position(|(output, _, _)| *output == ordinal)
                            {
                                let (_, identity, saved) = controls.swap_remove(index);
                                (Some(identity), saved)
                            } else if inherited {
                                // Conditional inherited packets carry the authenticated complete
                                // TaskError contract, not a locally fabricated source data owner.
                                (
                                    None,
                                    ControlEntry {
                                        sort: *sort,
                                        envelope: ControlEnvelope::ScopeFree,
                                        mode: ParameterMode::Take,
                                        packet: ControlPacket::Error,
                                        alternative: None,
                                        path: None,
                                    },
                                )
                            } else {
                                return Err(error(
                                    "completed CPU packet lost its exact ordered control result",
                                    span,
                                ));
                            };
                            adapter.equate(saved.sort, *sort, span)?;
                            if Self::checked_header(adapter, &saved, span)?
                                != ControlHeader::TaskError
                            {
                                return Err(error(
                                    "completed CPU result differs from its exact TaskError packet",
                                    span,
                                ));
                            }
                            let identity = match original {
                                Some(original) => {
                                    self.restore_packet_control(original, saved, span)?
                                }
                                None => self.insert(saved, span)?,
                            };
                            results.push(JointControlResult::Control {
                                output_ordinal: ordinal,
                                identity,
                            });
                        } else {
                            results.push(JointControlResult::Data {
                                output_ordinal: ordinal,
                                sort: *sort,
                            });
                        }
                    }
                    if !controls.is_empty() {
                        return Err(error(
                            "CPU completed pack contains an unclaimed control result",
                            span,
                        ));
                    }
                } else if alternative == 2 {
                    if matches!(pack, PendingControlPack::Completed { .. }) {
                        return Err(error("completed task cannot become a failed outcome", span));
                    }
                    let sort = adapter.sort(&ControlHeader::TaskError, span)?;
                    let identity = self.insert(
                        ControlEntry {
                            sort,
                            envelope: ControlEnvelope::ScopeFree,
                            mode: ParameterMode::Take,
                            packet: ControlPacket::Error,
                            alternative: None,
                            path: None,
                        },
                        span,
                    )?;
                    results.push(JointControlResult::Control {
                        output_ordinal: 0,
                        identity,
                    });
                }
            }
            (
                ControlPacket::Send {
                    payload, message, ..
                },
                ControlHeader::Channel {
                    kind: ChannelControlKind::Send,
                    ..
                },
            ) if alternative < 5 => {
                if alternative != 0 {
                    results.push(JointControlResult::Recovered {
                        input_ordinal: 0,
                        sort: payload,
                        origin: message,
                    });
                }
            }
            (
                ControlPacket::Receive { payload, .. },
                ControlHeader::Channel {
                    kind: ChannelControlKind::Receive,
                    ..
                },
            ) if alternative < 5 => {
                if alternative == 0 {
                    results.push(JointControlResult::Data {
                        output_ordinal: 0,
                        sort: payload,
                    });
                }
            }
            _ => {
                return Err(error(
                    "CPU outcome constructor or complete alternative inventory differs",
                    span,
                ));
            }
        }
        self.equations.push(ControlEquation::Unpack {
            input,
            envelope,
            alternative,
            results: results.clone(),
        });
        Ok(results)
    }

    pub(crate) fn channel_new(
        &mut self,
        adapter: &mut impl ControlSemantics<Sort, Worker>,
        scope: ControlScope,
        payload: Sort,
        span: Span,
    ) -> Result<Vec<ControlIdentity>, Diagnostic> {
        if !self.scopes.contains(&scope) || adapter.header(payload, span)?.is_some() {
            return Err(error(
                "CPU channel requires an active exact scope and a data payload",
                span,
            ));
        }
        let envelope = ControlEnvelope::Fresh { scope };
        let channel = self.new_channel_identity(span)?;
        let mut outputs = Vec::with_capacity(2);
        for kind in [ChannelControlKind::Sender, ChannelControlKind::Receiver] {
            let sort = adapter.sort(&ControlHeader::Channel { kind, payload }, span)?;
            outputs.push(self.insert(
                ControlEntry {
                    sort,
                    envelope,
                    mode: ParameterMode::Take,
                    packet: ControlPacket::Endpoint { payload, channel },
                    alternative: None,
                    path: None,
                },
                span,
            )?);
        }
        let entries = outputs
            .iter()
            .map(|identity| Ok((*identity, self.entry(*identity, span)?.clone())))
            .collect::<Result<_, Diagnostic>>()?;
        self.equations.push(ControlEquation::Channel {
            input: None,
            operation: None,
            outputs: entries,
            envelope,
        });
        Ok(outputs)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn channel(
        &mut self,
        adapter: &mut impl ControlSemantics<Sort, Worker>,
        input: ControlIdentity,
        operation: crate::ast::CpuChannelOperation,
        payload: Sort,
        message: Option<CaptureOrigin<Envelope>>,
        alternative: Option<usize>,
        span: Span,
    ) -> Result<Vec<ControlIdentity>, Diagnostic> {
        use crate::ast::CpuChannelOperation as C;
        let entry = self.entry(input, span)?;
        let sender = matches!(
            operation,
            C::Send | C::TrySend | C::SenderFork | C::SenderClose
        );
        let expected = if sender {
            ChannelControlKind::Sender
        } else {
            ChannelControlKind::Receiver
        };
        let ControlHeader::Channel {
            kind,
            payload: actual,
        } = Self::checked_header(adapter, entry, span)?
        else {
            return Err(error(
                "channel operation requires its complete indexed endpoint",
                span,
            ));
        };
        if kind != expected || adapter.header(payload, span)?.is_some() {
            return Err(error(
                "channel operation changed endpoint constructor or data payload",
                span,
            ));
        }
        adapter.equate(actual, payload, span)?;
        self.access(input, !sender, span)?;
        let envelope = entry.envelope;
        let channel = entry
            .packet
            .channel_identity()
            .ok_or_else(|| error("channel endpoint lost its exact queue identity", span))?;
        let outputs = match operation {
            C::SenderClose | C::ReceiverClose => {
                if message.is_some() || alternative.is_some() {
                    return Err(error(
                        "channel close has no message or selected outcome",
                        span,
                    ));
                }
                Vec::new()
            }
            C::SenderFork => {
                if message.is_some() || alternative.is_some() {
                    return Err(error(
                        "sender fork has no message or selected outcome",
                        span,
                    ));
                }
                let entry = entry.clone();
                vec![self.insert(
                    ControlEntry {
                        mode: ParameterMode::Take,
                        ..entry
                    },
                    span,
                )?]
            }
            C::Send | C::TrySend | C::Receive | C::TryReceive => {
                let alternative = alternative.ok_or_else(|| {
                    error(
                        "channel transfer requires an exact selected alternative",
                        span,
                    )
                })?;
                if alternative >= 5 || alternative == 1 && matches!(operation, C::Send | C::Receive)
                {
                    return Err(error(
                        "channel transfer selected an impossible intrinsic alternative",
                        span,
                    ));
                }
                let packet = match (sender, message) {
                    (true, Some(message)) => ControlPacket::Send {
                        payload,
                        channel,
                        message,
                    },
                    (false, None) => ControlPacket::Receive { payload, channel },
                    _ => {
                        return Err(error(
                            "channel transfer changed its complete message pack",
                            span,
                        ));
                    }
                };
                let path = entry.path.clone();
                let sort = adapter.sort(
                    &ControlHeader::Channel {
                        kind: if sender {
                            ChannelControlKind::Send
                        } else {
                            ChannelControlKind::Receive
                        },
                        payload,
                    },
                    span,
                )?;
                vec![self.insert(
                    ControlEntry {
                        sort,
                        envelope,
                        mode: ParameterMode::Take,
                        packet,
                        alternative: Some(alternative),
                        path,
                    },
                    span,
                )?]
            }
        };
        let entries = outputs
            .iter()
            .map(|identity| Ok((*identity, self.entry(*identity, span)?.clone())))
            .collect::<Result<_, Diagnostic>>()?;
        self.equations.push(ControlEquation::Channel {
            input: Some(input),
            operation: Some(operation),
            outputs: entries,
            envelope,
        });
        Ok(outputs)
    }
}

/// Summary-local coordinates cannot be used as invocation-local live keys.
/// The private frozen arena (zero) is never allocated by ControlFlowState.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FrozenControlSummary<Sort, Worker, DataToken, Envelope = Infallible> {
    relation: JointControlSummary<Sort, Worker, DataToken, Envelope>,
    data_inputs: Vec<(usize, DataToken)>,
}
impl<Sort, Worker, DataToken, Envelope> Default
    for FrozenControlSummary<Sort, Worker, DataToken, Envelope>
{
    fn default() -> Self {
        Self {
            relation: JointControlSummary::default(),
            data_inputs: Vec::new(),
        }
    }
}
impl<Sort, Worker, DataToken, Envelope> std::ops::Deref
    for FrozenControlSummary<Sort, Worker, DataToken, Envelope>
{
    type Target = JointControlSummary<Sort, Worker, DataToken, Envelope>;
    fn deref(&self) -> &Self::Target {
        &self.relation
    }
}

#[allow(clippy::too_many_arguments)]
fn count_control_relation<S, W, D, E>(
    inputs: &[(usize, ControlIdentity)],
    outputs: &[ReturnedControl<S, W, D, E>],
    equations: &[ControlEquation<S, W, D, E>],
    live: Option<&ControlEntryMap<S, W, D, E>>,
    frozen_live: &[LiveControlRow<S, W, D, E>],
    pending: Option<&PendingControlPack<S, W, D, E>>,
    data_count: impl Fn(&D) -> usize,
    worker_count: impl Fn(&W) -> usize,
) -> usize {
    fn origin<E>(value: &CaptureOrigin<E>) -> usize {
        match value {
            CaptureOrigin::DataInput { path, .. } => 2usize.saturating_add(path.len()),
            CaptureOrigin::EnvelopeData {
                control_path,
                projection,
                ..
            } => 5usize
                .saturating_add(control_path.len())
                .saturating_add(projection.len()),
            #[cfg(test)]
            CaptureOrigin::DeclarationData {
                control_path,
                projection,
                ..
            } => 4usize
                .saturating_add(control_path.len())
                .saturating_add(projection.len()),
            CaptureOrigin::LocalData { .. } | CaptureOrigin::Control { .. } => 3,
        }
    }
    fn path(value: &Option<EnvelopePath>) -> usize {
        value
            .as_ref()
            .map_or(0, |value| 2usize.saturating_add(value.control_path.len()))
    }
    fn slots<S, D, E>(values: &[ControlSlot<S, D, E>], dc: &impl Fn(&D) -> usize) -> usize {
        values.iter().fold(0usize, |count, slot| {
            count
                .saturating_add(4)
                .saturating_add(origin(&slot.origin))
                .saturating_add(
                    slot.ancestors
                        .iter()
                        .fold(0usize, |n, value| n.saturating_add(origin(value))),
                )
                .saturating_add(dc(&slot.value))
                .saturating_add(slot.guard.as_ref().map_or(0, dc))
        })
    }
    fn entry<S, W, D, E>(
        value: &ControlEntry<S, W, D, E>,
        dc: &impl Fn(&D) -> usize,
        wc: &impl Fn(&W) -> usize,
    ) -> usize {
        6usize
            .saturating_add(path(&value.path))
            .saturating_add(packet(&value.packet, dc, wc))
    }
    fn pack<S, W, D, E>(
        value: &PendingControlPack<S, W, D, E>,
        dc: &impl Fn(&D) -> usize,
        wc: &impl Fn(&W) -> usize,
    ) -> usize {
        match value {
            PendingControlPack::Input {
                control_path,
                worker,
                ..
            } => 3usize
                .saturating_add(control_path.len())
                .saturating_add(wc(worker)),
            #[cfg(test)]
            PendingControlPack::Conditional {
                control_path,
                worker,
                ..
            } => 3usize
                .saturating_add(control_path.len())
                .saturating_add(wc(worker)),
            PendingControlPack::Captured {
                worker,
                slots: values,
                controls,
            } => 3usize
                .saturating_add(wc(worker))
                .saturating_add(slots(values, dc))
                .saturating_add(controls.iter().fold(0usize, |n, (_, value)| {
                    n.saturating_add(1).saturating_add(entry(value, dc, wc))
                })),
            PendingControlPack::Completed {
                worker,
                results,
                controls,
            } => 3usize
                .saturating_add(wc(worker))
                .saturating_add(
                    results
                        .iter()
                        .fold(0usize, |n, value| n.saturating_add(dc(value))),
                )
                .saturating_add(controls.iter().fold(0usize, |n, (_, _, value)| {
                    n.saturating_add(2).saturating_add(entry(value, dc, wc))
                })),
            PendingControlPack::Retired { worker } => 1usize.saturating_add(wc(worker)),
        }
    }
    fn packet<S, W, D, E>(
        value: &ControlPacket<S, W, D, E>,
        dc: &impl Fn(&D) -> usize,
        wc: &impl Fn(&W) -> usize,
    ) -> usize {
        match value {
            ControlPacket::Task(value) => 1usize.saturating_add(pack(value, dc, wc)),
            ControlPacket::Send { message, .. } => 3usize.saturating_add(origin(message)),
            ControlPacket::Endpoint { .. } | ControlPacket::Receive { .. } => 3,
            ControlPacket::Error => 1,
        }
    }
    fn result<S, E>(value: &JointControlResult<S, E>) -> usize {
        match value {
            JointControlResult::Data { .. } | JointControlResult::Control { .. } => 3,
            JointControlResult::Borrowed {
                control_path, path, ..
            } => 7usize
                .saturating_add(control_path.len())
                .saturating_add(path.len()),
            JointControlResult::Recovered { origin: value, .. } => {
                3usize.saturating_add(origin(value))
            }
            #[cfg(test)]
            JointControlResult::DeclaredControl { control_path, .. } => {
                4usize.saturating_add(control_path.len())
            }
        }
    }
    let equations = equations.iter().fold(0usize, |count, equation| {
        let more = match equation {
            ControlEquation::ScopeEnter { .. }
            | ControlEquation::ScopeExit { .. }
            | ControlEquation::EnvelopeEqual { .. }
            | ControlEquation::RetireJob { .. }
            | ControlEquation::Input { .. }
            | ControlEquation::Move { .. } => 3,
            ControlEquation::Borrow { .. } => 4,
            ControlEquation::Spawn { pack: value, .. }
            | ControlEquation::Join { pack: value, .. } => {
                4usize.saturating_add(pack(value, &data_count, &worker_count))
            }
            ControlEquation::ImportCaptures {
                control_path,
                worker,
                results,
                ..
            } => results.iter().fold(
                7usize
                    .saturating_add(control_path.len())
                    .saturating_add(worker_count(worker)),
                |count, value| count.saturating_add(result(value)),
            ),
            #[cfg(test)]
            ControlEquation::ImportResults { worker, ports, .. } => ports.iter().fold(
                6usize.saturating_add(worker_count(worker)),
                |count, port| count.saturating_add(port.count_tokens()),
            ),
            #[cfg(test)]
            ControlEquation::MaterializeDeclaredControl { entry: value, .. } => {
                5usize.saturating_add(entry(value, &data_count, &worker_count))
            }
            ControlEquation::TaskPacket { before, after, .. } => 4usize
                .saturating_add(pack(before, &data_count, &worker_count))
                .saturating_add(pack(after, &data_count, &worker_count)),
            ControlEquation::Unpack { results, .. } => 4usize.saturating_add(
                results
                    .iter()
                    .fold(0usize, |n, value| n.saturating_add(result(value))),
            ),
            ControlEquation::Drop { packet: value, .. } => {
                3usize.saturating_add(packet(value, &data_count, &worker_count))
            }
            ControlEquation::Channel { outputs, .. } => {
                outputs.iter().fold(4usize, |count, (_, output)| {
                    count.saturating_add(1).saturating_add(entry(
                        output,
                        &data_count,
                        &worker_count,
                    ))
                })
            }
        };
        count.saturating_add(more)
    });
    let output_count = outputs.iter().fold(0usize, |count, value| {
        count
            .saturating_add(7)
            .saturating_add(path(&value.path))
            .saturating_add(
                value
                    .relation
                    .as_ref()
                    .map_or(0, |relation| 3usize.saturating_add(relation.path.len())),
            )
            .saturating_add(packet(&value.packet, &data_count, &worker_count))
    });
    1usize
        .saturating_add(inputs.len().saturating_mul(2))
        .saturating_add(equations)
        .saturating_add(output_count)
        .saturating_add(live.map_or(0, |live| {
            live.values().fold(0usize, |count, value| {
                count
                    .saturating_add(1)
                    .saturating_add(entry(value, &data_count, &worker_count))
            })
        }))
        .saturating_add(pending.map_or(0, |value| pack(value, &data_count, &worker_count)))
        .saturating_add(frozen_live.iter().fold(0usize, |count, (_, value)| {
            count
                .saturating_add(1)
                .saturating_add(entry(value, &data_count, &worker_count))
        }))
}
impl<S, W, D, E> PendingControlPack<S, W, D, E> {
    /// Complete stored packet cost, including saved descendant controls.
    pub(crate) fn count_tokens(
        &self,
        data_count: impl Fn(&D) -> usize,
        worker_count: impl Fn(&W) -> usize,
    ) -> usize {
        count_control_relation(
            &[],
            &[],
            &[],
            None,
            &[],
            Some(self),
            data_count,
            worker_count,
        )
    }
}

impl<S, W, D, E> FrozenControlSummary<S, W, D, E> {
    /// Formal data tokens share alpha coordinates with every packet occurrence.
    pub(crate) fn data_inputs(&self) -> &[(usize, D)] {
        &self.data_inputs
    }
    pub(crate) fn relation(&self) -> &JointControlSummary<S, W, D, E> {
        &self.relation
    }

    /// Saturating structural work/copy count; visits every stored tuple once.
    pub(crate) fn count_tokens(
        &self,
        data_count: impl Fn(&D) -> usize,
        worker_count: impl Fn(&W) -> usize,
    ) -> usize {
        count_control_relation(
            &self.relation.inputs,
            &self.relation.outputs,
            &self.relation.equations,
            None,
            &[],
            None,
            &data_count,
            worker_count,
        )
        .saturating_add(self.data_inputs.iter().fold(0usize, |count, (_, data)| {
            count.saturating_add(1).saturating_add(data_count(data))
        }))
        .saturating_add(
            self.relation
                .channels
                .iter()
                .fold(0usize, |count, (_, path, _)| {
                    count.saturating_add(3).saturating_add(path.len())
                }),
        )
    }
}
impl<S, W, D, E> ControlFlowState<S, W, D, E> {
    /// Full live graph and historical equation cost for metered fork/equality.
    pub(crate) fn count_tokens(
        &self,
        data_count: impl Fn(&D) -> usize,
        worker_count: impl Fn(&W) -> usize,
    ) -> usize {
        count_control_relation(
            &self.inputs,
            &[],
            &self.equations,
            Some(&self.live),
            &[],
            None,
            data_count,
            worker_count,
        )
        .saturating_add(self.scopes.len())
        .saturating_add(self.parents.len().saturating_mul(3))
        .saturating_add(self.hidden.len())
        .saturating_add(self.pending_jobs.len().saturating_mul(2))
        .saturating_add(self.envelope_bindings.len().saturating_mul(2))
        .saturating_add(self.execution.count_tokens())
        .saturating_add(self.prepared_task_packets.len().saturating_mul(3))
        .saturating_add(self.extracted_task_packets.len().saturating_mul(5))
        .saturating_add(self.input_channels.values().fold(0usize, |count, paths| {
            count
                .saturating_add(1)
                .saturating_add(paths.keys().fold(0usize, |n, path| {
                    n.saturating_add(3).saturating_add(path.len())
                }))
        }))
    }
}

/// Correlated nonreturning boundary state. This is not a normal result summary
/// or a completion/cleanup certificate, and can contain open lexical scopes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FrozenControlBoundary<S, W, D, E = Infallible> {
    pub(crate) graph: FrozenControlSummary<S, W, D, E>,
    pub(crate) live: Vec<(ControlIdentity, ControlEntry<S, W, D, E>)>,
    pub(crate) scopes: Vec<ControlScope>,
    pub(crate) parents: Vec<(ControlIdentity, ControlIdentity, ParameterMode)>,
    pub(crate) hidden: Vec<ControlIdentity>,
    pub(crate) pending: Vec<PendingPackRow<S, W, D, E>>,
    pub(crate) bindings: Vec<(E, ControlEnvelope<E>)>,
    pub(crate) extracted: Vec<(InputCaptureOwner, InputCaptureOwner, usize)>,
}
impl<S, W, D, E> FrozenControlBoundary<S, W, D, E> {
    pub(crate) fn count_tokens(
        &self,
        data_count: impl Fn(&D) -> usize,
        worker_count: impl Fn(&W) -> usize,
    ) -> usize {
        self.graph
            .count_tokens(&data_count, &worker_count)
            .saturating_add(count_control_relation(
                &[],
                &[],
                &[],
                None,
                &self.live,
                None,
                &data_count,
                &worker_count,
            ))
            .saturating_add(self.scopes.len())
            .saturating_add(self.parents.len().saturating_mul(3))
            .saturating_add(self.hidden.len())
            .saturating_add(self.bindings.len().saturating_mul(2))
            .saturating_add(self.pending.iter().fold(0usize, |count, (_, _, pack)| {
                count
                    .saturating_add(2)
                    .saturating_add(pack.count_tokens(&data_count, &worker_count))
            }))
            .saturating_add(self.extracted.len().saturating_mul(5))
    }
}
impl<S, W, D, E> ControlFlowState<S, W, D, E>
where
    S: Copy + Eq,
    W: ControlWorker<S>,
    D: Clone + Eq,
    E: Copy + Eq,
{
    /// Freeze live and retained packet metadata without asserting normal return.
    /// The caller supplies authentic retained storage packets and one shared key
    /// registry for this boundary's data/root/control coordinates.
    pub(crate) fn freeze_boundary<F>(
        &self,
        data_inputs: Vec<(usize, D)>,
        retained: Vec<PendingPackRow<S, W, D, E>>,
        keys: &mut ControlSummaryFreezer,
        token: impl FnMut(D, &mut ControlSummaryFreezer) -> Result<F, Diagnostic>,
        span: Span,
    ) -> Result<FrozenControlBoundary<S, W, F, E>, Diagnostic> {
        if !self.prepared_task_packets.is_empty() {
            return Err(error(
                "CPU boundary snapshot contains an uninstalled actual task packet",
                span,
            ));
        }
        if retained.len() != self.pending_jobs.len() {
            return Err(error(
                "CPU boundary snapshot omits its complete retained job packet population",
                span,
            ));
        }
        let mut unique = BTreeSet::new();
        for (identity, scope, _) in &retained {
            if !unique.insert(*identity) || self.pending_jobs.get(identity) != Some(scope) {
                return Err(error(
                    "CPU boundary snapshot transplants or repeats a retained job packet",
                    span,
                ));
            }
        }
        let graph = JointControlSummary {
            inputs: self.inputs.clone(),
            outputs: Vec::new(),
            equations: self.equations.clone(),
            channels: self.channel_inputs_snapshot(),
        };
        let live = self
            .live
            .iter()
            .map(|(identity, entry)| (*identity, entry.clone()))
            .collect();
        let (graph, live, pending) =
            graph.freeze_data_inputs_and_live(data_inputs, live, retained, keys, token)?;
        Ok(FrozenControlBoundary {
            graph,
            live,
            pending,
            scopes: self.scopes.iter().map(|scope| keys.scope(*scope)).collect(),
            parents: self
                .parents
                .iter()
                .map(|(child, (parent, mode))| {
                    (keys.identity(*child), keys.identity(*parent), *mode)
                })
                .collect(),
            hidden: self
                .hidden
                .iter()
                .map(|identity| keys.identity(*identity))
                .collect(),
            bindings: self
                .envelope_bindings
                .iter()
                .map(|(variable, envelope)| (*variable, keys.envelope(*envelope)))
                .collect(),
            extracted: self
                .extracted_task_packets
                .iter()
                .map(|(owner, (original, equation))| {
                    (
                        keys.packet_owner(*owner),
                        keys.packet_owner(*original),
                        *equation,
                    )
                })
                .collect(),
        })
    }
}
/// First-occurrence alpha coordinates preserve aliases without retaining live
/// Places, Loans, job identities, storage births, or scalar-definition numbers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ControlSummaryFreezer {
    identities: BTreeMap<ControlIdentity, ControlIdentity>,
    scopes: BTreeMap<ControlScope, ControlScope>,
    channels: BTreeMap<ControlChannelIdentity, ControlChannelIdentity>,
    data: BTreeMap<u64, usize>,
    loans: BTreeMap<u64, usize>,
    scalars: BTreeMap<u64, usize>,
    storage: BTreeMap<u64, usize>,
    captures: BTreeMap<usize, usize>,
    logical: BTreeMap<u64, usize>,
    #[cfg(test)]
    descriptor_logical: BTreeMap<u64, usize>,
    local_keys: Vec<(LocalCaptureIdentity, LocalCaptureIdentity)>,
}
impl ControlSummaryFreezer {
    fn packet_owner(&mut self, owner: InputCaptureOwner) -> InputCaptureOwner {
        match owner {
            InputCaptureOwner::Live(identity) => InputCaptureOwner::Live(self.identity(identity)),
            InputCaptureOwner::Pending { job, scope } => InputCaptureOwner::Pending {
                job: self.identity(job),
                scope: self.scope(scope),
            },
        }
    }
    pub(crate) fn identity(&mut self, live: ControlIdentity) -> ControlIdentity {
        let ordinal = self.identities.len() as u64;
        *self.identities.entry(live).or_insert(ControlIdentity {
            arena: 0,
            ordinal,
            birth: 0,
        })
    }
    pub(crate) fn scope(&mut self, live: ControlScope) -> ControlScope {
        let ordinal = self.scopes.len() as u64;
        *self.scopes.entry(live).or_insert(ControlScope {
            arena: 0,
            ordinal,
            birth: 0,
        })
    }
    pub(crate) fn channel(&mut self, live: ControlChannelIdentity) -> ControlChannelIdentity {
        let ordinal = self.channels.len() as u64;
        *self.channels.entry(live).or_insert(ControlChannelIdentity {
            arena: 0,
            ordinal,
            birth: 0,
        })
    }
    pub(crate) fn data(&mut self, live: u64) -> usize {
        if let Some(index) = self.data.get(&live) {
            return *index;
        }
        let next = self.data.len();
        self.data.insert(live, next);
        self.local_keys.push((
            LocalCaptureIdentity::Data(live),
            LocalCaptureIdentity::Data(next as u64),
        ));
        next
    }
    pub(crate) fn loan(&mut self, live: u64) -> usize {
        if let Some(index) = self.loans.get(&live) {
            return *index;
        }
        let next = self.loans.len();
        self.loans.insert(live, next);
        self.local_keys.push((
            LocalCaptureIdentity::Loan(live),
            LocalCaptureIdentity::Loan(next as u64),
        ));
        next
    }
    pub(crate) fn scalar(&mut self, live: u64) -> usize {
        if let Some(index) = self.scalars.get(&live) {
            return *index;
        }
        let next = self.scalars.len();
        self.scalars.insert(live, next);
        self.local_keys.push((
            LocalCaptureIdentity::Scalar(live),
            LocalCaptureIdentity::Scalar(next as u64),
        ));
        next
    }
    /// The adapter seeds this map in lockstep with its joint logical-root arena
    /// before freezing any data/control occurrence from this boundary.
    pub(crate) fn logical(&self, live: u64) -> Result<usize, Diagnostic> {
        self.logical.get(&live).copied().ok_or_else(|| {
            error(
                "CPU logical capture was not seeded into its shared joint registry before freezing",
                Span::default(),
            )
        })
    }
    #[cfg(test)]
    pub(crate) fn descriptor_logical(&self, live: u64) -> Result<usize, Diagnostic> {
        self.descriptor_logical.get(&live).copied().ok_or_else(|| {
            error(
                "descriptor capture was not seeded from its genuine joint logical reference",
                Span::default(),
            )
        })
    }
    #[cfg(test)]
    pub(crate) fn descriptor_logical_keys(&self) -> &BTreeMap<u64, usize> {
        &self.descriptor_logical
    }
    #[cfg(test)]
    pub(crate) fn bind_descriptor_logical(
        &mut self,
        live: u64,
        frozen: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if let Some(previous) = self.descriptor_logical.get(&live) {
            return if *previous == frozen {
                Ok(())
            } else {
                Err(error(
                    "descriptor capture changed its original reference position",
                    span,
                ))
            };
        }
        if self
            .descriptor_logical
            .values()
            .any(|previous| *previous == frozen)
        {
            return Err(error(
                "two distinct descriptor capture keys alias one registry reference",
                span,
            ));
        }
        let frozen_id =
            u64::try_from(frozen).map_err(|_| error("descriptor capture key overflow", span))?;
        self.descriptor_logical.insert(live, frozen);
        self.local_keys.push((
            LocalCaptureIdentity::DescriptorLogical(live),
            LocalCaptureIdentity::DescriptorLogical(frozen_id),
        ));
        Ok(())
    }
    pub(crate) fn logical_keys(&self) -> &BTreeMap<u64, usize> {
        &self.logical
    }
    pub(crate) fn local_keys(&self) -> &[(LocalCaptureIdentity, LocalCaptureIdentity)] {
        &self.local_keys
    }
    pub(crate) fn bind_logical(
        &mut self,
        live: u64,
        frozen: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if let Some(previous) = self.logical.get(&live) {
            return if *previous == frozen {
                Ok(())
            } else {
                Err(error(
                    "logical capture changed its shared joint alpha coordinate",
                    span,
                ))
            };
        }
        if self.logical.values().any(|index| *index == frozen) {
            return Err(error(
                "logical capture coordinate already belongs to another actual capture",
                span,
            ));
        }
        self.logical.insert(live, frozen);
        self.local_keys.push((
            LocalCaptureIdentity::Logical(live),
            LocalCaptureIdentity::Logical(frozen as u64),
        ));
        Ok(())
    }
    #[cfg(test)]
    /// Retained alpha registries, including the typed actual/frozen crosswalk.
    pub(crate) fn count_tokens(&self) -> usize {
        self.identities
            .len()
            .saturating_add(self.scopes.len())
            .saturating_add(self.channels.len())
            .saturating_add(self.data.len())
            .saturating_add(self.loans.len())
            .saturating_add(self.scalars.len())
            .saturating_add(self.storage.len())
            .saturating_add(self.captures.len())
            .saturating_add(self.logical.len())
            .saturating_add(self.descriptor_logical.len())
            .saturating_mul(2)
            .saturating_add(self.local_keys.len().saturating_mul(4))
    }
    /// Source scalar definition to frozen predicate-token coordinates only.
    /// These labels contain no scalar bits, data owner, or storage authority.
    pub(crate) fn scalar_keys(&self) -> &BTreeMap<u64, usize> {
        &self.scalars
    }
    pub(crate) fn data_keys(&self) -> &BTreeMap<u64, usize> {
        &self.data
    }
    pub(crate) fn loan_keys(&self) -> &BTreeMap<u64, usize> {
        &self.loans
    }
    pub(crate) fn storage_keys(&self) -> &BTreeMap<u64, usize> {
        &self.storage
    }
    pub(crate) fn capture_keys(&self) -> &BTreeMap<usize, usize> {
        &self.captures
    }
    pub(crate) fn identity_keys(&self) -> &BTreeMap<ControlIdentity, ControlIdentity> {
        &self.identities
    }
    pub(crate) fn scope_keys(&self) -> &BTreeMap<ControlScope, ControlScope> {
        &self.scopes
    }
    pub(crate) fn channel_keys(&self) -> &BTreeMap<ControlChannelIdentity, ControlChannelIdentity> {
        &self.channels
    }
    pub(crate) fn storage(&mut self, live: u64) -> usize {
        let next = self.storage.len();
        *self.storage.entry(live).or_insert(next)
    }
    fn envelope<E>(&mut self, envelope: ControlEnvelope<E>) -> ControlEnvelope<E> {
        match envelope {
            ControlEnvelope::Fresh { scope } => ControlEnvelope::Fresh {
                scope: self.scope(scope),
            },
            other => other,
        }
    }
    fn origin<E>(&mut self, origin: CaptureOrigin<E>) -> Result<CaptureOrigin<E>, Diagnostic> {
        Ok(match origin {
            CaptureOrigin::LocalData { identity, born_in } => CaptureOrigin::LocalData {
                identity: match identity {
                    LocalCaptureIdentity::Data(identity) => {
                        LocalCaptureIdentity::Data(self.data(identity) as u64)
                    }
                    LocalCaptureIdentity::Loan(identity) => {
                        LocalCaptureIdentity::Loan(self.loan(identity) as u64)
                    }
                    LocalCaptureIdentity::Scalar(identity) => {
                        LocalCaptureIdentity::Scalar(self.scalar(identity) as u64)
                    }
                    LocalCaptureIdentity::Logical(identity) => {
                        LocalCaptureIdentity::Logical(self.logical(identity)? as u64)
                    }
                    #[cfg(test)]
                    LocalCaptureIdentity::DescriptorLogical(identity) => {
                        LocalCaptureIdentity::DescriptorLogical(
                            self.descriptor_logical(identity)? as u64
                        )
                    }
                },
                born_in: born_in.map(|scope| self.scope(scope)),
            },
            CaptureOrigin::EnvelopeData {
                input_ordinal,
                control_path,
                slot,
                projection,
                born_in,
            } => CaptureOrigin::EnvelopeData {
                input_ordinal,
                control_path,
                slot,
                projection,
                born_in: born_in.map(|scope| self.scope(scope)),
            },
            CaptureOrigin::Control { identity } => CaptureOrigin::Control {
                identity: self.identity(identity),
            },
            other => other,
        })
    }
}

impl<S, W, D, E> JointControlSummary<S, W, D, E> {
    /// Freeze the whole relation in one traversal. The data adapter must preserve
    /// all semantic paths and normalize opaque token identities using these keys.
    pub(crate) fn freeze<F>(
        self,
        token: impl FnMut(D, &mut ControlSummaryFreezer) -> Result<F, Diagnostic>,
    ) -> Result<FrozenControlSummary<S, W, F, E>, Diagnostic> {
        self.freeze_data_inputs(Vec::new(), token)
    }

    pub(crate) fn freeze_data_inputs<F>(
        self,
        data_inputs: Vec<(usize, D)>,
        token: impl FnMut(D, &mut ControlSummaryFreezer) -> Result<F, Diagnostic>,
    ) -> Result<FrozenControlSummary<S, W, F, E>, Diagnostic> {
        self.freeze_data_inputs_and_live(
            data_inputs,
            Vec::new(),
            Vec::new(),
            &mut ControlSummaryFreezer::default(),
            token,
        )
        .map(|(summary, _, _)| summary)
    }

    pub(crate) fn freeze_data_inputs_with_keys<F>(
        self,
        data_inputs: Vec<(usize, D)>,
        keys: &mut ControlSummaryFreezer,
        token: impl FnMut(D, &mut ControlSummaryFreezer) -> Result<F, Diagnostic>,
    ) -> Result<FrozenControlSummary<S, W, F, E>, Diagnostic> {
        self.freeze_data_inputs_and_live(data_inputs, Vec::new(), Vec::new(), keys, token)
            .map(|(summary, _, _)| summary)
    }

    fn freeze_data_inputs_and_live<F>(
        self,
        data_inputs: Vec<(usize, D)>,
        live: Vec<(ControlIdentity, ControlEntry<S, W, D, E>)>,
        pending: Vec<PendingPackRow<S, W, D, E>>,
        keys: &mut ControlSummaryFreezer,
        mut token: impl FnMut(D, &mut ControlSummaryFreezer) -> Result<F, Diagnostic>,
    ) -> Result<FrozenSummaryParts<S, W, F, E>, Diagnostic> {
        fn slot<S, D, F, E>(
            value: ControlSlot<S, D, E>,
            keys: &mut ControlSummaryFreezer,
            token: &mut impl FnMut(D, &mut ControlSummaryFreezer) -> Result<F, Diagnostic>,
        ) -> Result<ControlSlot<S, F, E>, Diagnostic> {
            Ok(ControlSlot {
                input_ordinal: value.input_ordinal,
                sort: value.sort,
                mode: value.mode,
                origin: keys.origin(value.origin)?,
                ancestors: value
                    .ancestors
                    .into_iter()
                    .map(|origin| keys.origin(origin))
                    .collect::<Result<_, _>>()?,
                value: token(value.value, keys)?,
                guard: value.guard.map(|guard| token(guard, keys)).transpose()?,
            })
        }
        fn pack<S, W, D, F, E>(
            value: PendingControlPack<S, W, D, E>,
            keys: &mut ControlSummaryFreezer,
            token: &mut impl FnMut(D, &mut ControlSummaryFreezer) -> Result<F, Diagnostic>,
        ) -> Result<PendingControlPack<S, W, F, E>, Diagnostic> {
            Ok(match value {
                PendingControlPack::Input {
                    input_ordinal,
                    control_path,
                    worker,
                } => PendingControlPack::Input {
                    input_ordinal,
                    control_path,
                    worker,
                },
                #[cfg(test)]
                PendingControlPack::Conditional {
                    worker,
                    envelope,
                    control_path,
                } => PendingControlPack::Conditional {
                    worker,
                    envelope,
                    control_path,
                },
                PendingControlPack::Captured {
                    worker,
                    slots,
                    controls,
                } => PendingControlPack::Captured {
                    worker,
                    slots: slots
                        .into_iter()
                        .map(|value| slot(value, keys, token))
                        .collect::<Result<_, _>>()?,
                    controls: controls
                        .into_iter()
                        .map(|(identity, value)| {
                            Ok((keys.identity(identity), entry(value, keys, token)?))
                        })
                        .collect::<Result<_, Diagnostic>>()?,
                },
                PendingControlPack::Completed {
                    worker,
                    results,
                    controls,
                } => PendingControlPack::Completed {
                    worker,
                    results: results
                        .into_iter()
                        .map(|value| token(value, keys))
                        .collect::<Result<_, _>>()?,
                    controls: controls
                        .into_iter()
                        .map(|(ordinal, identity, value)| {
                            Ok((ordinal, keys.identity(identity), entry(value, keys, token)?))
                        })
                        .collect::<Result<_, Diagnostic>>()?,
                },
                PendingControlPack::Retired { worker } => PendingControlPack::Retired { worker },
            })
        }
        fn packet<S, W, D, F, E>(
            value: ControlPacket<S, W, D, E>,
            keys: &mut ControlSummaryFreezer,
            token: &mut impl FnMut(D, &mut ControlSummaryFreezer) -> Result<F, Diagnostic>,
        ) -> Result<ControlPacket<S, W, F, E>, Diagnostic> {
            Ok(match value {
                ControlPacket::Task(value) => ControlPacket::Task(pack(value, keys, token)?),
                ControlPacket::Endpoint { payload, channel } => ControlPacket::Endpoint {
                    payload,
                    channel: keys.channel(channel),
                },
                ControlPacket::Send {
                    payload,
                    channel,
                    message,
                } => ControlPacket::Send {
                    payload,
                    channel: keys.channel(channel),
                    message: keys.origin(message)?,
                },
                ControlPacket::Receive { payload, channel } => ControlPacket::Receive {
                    payload,
                    channel: keys.channel(channel),
                },
                ControlPacket::Error => ControlPacket::Error,
            })
        }
        fn entry<S, W, D, F, E>(
            value: ControlEntry<S, W, D, E>,
            keys: &mut ControlSummaryFreezer,
            token: &mut impl FnMut(D, &mut ControlSummaryFreezer) -> Result<F, Diagnostic>,
        ) -> Result<ControlEntry<S, W, F, E>, Diagnostic> {
            Ok(ControlEntry {
                sort: value.sort,
                envelope: keys.envelope(value.envelope),
                mode: value.mode,
                packet: packet(value.packet, keys, token)?,
                alternative: value.alternative,
                path: value.path,
            })
        }
        fn result<S, E>(
            value: JointControlResult<S, E>,
            keys: &mut ControlSummaryFreezer,
        ) -> Result<JointControlResult<S, E>, Diagnostic> {
            Ok(match value {
                JointControlResult::Data {
                    output_ordinal,
                    sort,
                } => JointControlResult::Data {
                    output_ordinal,
                    sort,
                },
                JointControlResult::Borrowed {
                    output_ordinal,
                    sort,
                    envelope,
                    capture_input_ordinal,
                    control_path,
                    path,
                    mode,
                } => JointControlResult::Borrowed {
                    output_ordinal,
                    sort,
                    envelope: keys.envelope(envelope),
                    capture_input_ordinal,
                    control_path,
                    path,
                    mode,
                },
                JointControlResult::Control {
                    output_ordinal,
                    identity,
                } => JointControlResult::Control {
                    output_ordinal,
                    identity: keys.identity(identity),
                },
                JointControlResult::Recovered {
                    input_ordinal,
                    sort,
                    origin,
                } => JointControlResult::Recovered {
                    input_ordinal,
                    sort,
                    origin: keys.origin(origin)?,
                },
                #[cfg(test)]
                JointControlResult::DeclaredControl {
                    input_ordinal,
                    sort,
                    envelope,
                    control_path,
                } => JointControlResult::DeclaredControl {
                    input_ordinal,
                    sort,
                    envelope,
                    control_path,
                },
            })
        }
        let channels = self
            .channels
            .into_iter()
            .map(|(ordinal, path, identity)| (ordinal, path, keys.channel(identity)))
            .collect();
        let data_inputs = data_inputs
            .into_iter()
            .map(|(ordinal, data)| Ok((ordinal, token(data, keys)?)))
            .collect::<Result<_, Diagnostic>>()?;
        let inputs = self
            .inputs
            .into_iter()
            .map(|(ordinal, identity)| (ordinal, keys.identity(identity)))
            .collect();
        let mut equations = Vec::with_capacity(self.equations.len());
        for equation in self.equations {
            equations.push(match equation {
                ControlEquation::ScopeEnter { scope, parent } => ControlEquation::ScopeEnter {
                    scope: keys.scope(scope),
                    parent: parent.map(|scope| keys.scope(scope)),
                },
                ControlEquation::ScopeExit { scope } => ControlEquation::ScopeExit {
                    scope: keys.scope(scope),
                },
                ControlEquation::Input {
                    input_ordinal,
                    identity,
                } => ControlEquation::Input {
                    input_ordinal,
                    identity: keys.identity(identity),
                },
                ControlEquation::EnvelopeEqual { variable, envelope } => {
                    ControlEquation::EnvelopeEqual {
                        variable,
                        envelope: keys.envelope(envelope),
                    }
                }
                ControlEquation::RetireJob { input, scope } => ControlEquation::RetireJob {
                    input: keys.identity(input),
                    scope: keys.scope(scope),
                },
                ControlEquation::Move { input, output } => ControlEquation::Move {
                    input: keys.identity(input),
                    output: keys.identity(output),
                },
                ControlEquation::Borrow {
                    input,
                    output,
                    mode,
                } => ControlEquation::Borrow {
                    input: keys.identity(input),
                    output: keys.identity(output),
                    mode,
                },
                ControlEquation::Spawn {
                    output,
                    envelope,
                    pack: value,
                } => ControlEquation::Spawn {
                    output: keys.identity(output),
                    envelope: keys.envelope(envelope),
                    pack: pack(value, keys, &mut token)?,
                },
                ControlEquation::Join {
                    input,
                    output,
                    envelope,
                    pack: value,
                } => ControlEquation::Join {
                    input: keys.identity(input),
                    output: keys.identity(output),
                    envelope: keys.envelope(envelope),
                    pack: pack(value, keys, &mut token)?,
                },
                ControlEquation::ImportCaptures {
                    owner,
                    input_ordinal,
                    control_path,
                    worker,
                    envelope,
                    results,
                } => ControlEquation::ImportCaptures {
                    owner: match owner {
                        InputCaptureOwner::Live(input) => {
                            InputCaptureOwner::Live(keys.identity(input))
                        }
                        InputCaptureOwner::Pending { job, scope } => InputCaptureOwner::Pending {
                            job: keys.identity(job),
                            scope: keys.scope(scope),
                        },
                    },
                    input_ordinal,
                    control_path,
                    worker,
                    envelope: keys.envelope(envelope),
                    results: results
                        .into_iter()
                        .map(|value| result(value, keys))
                        .collect::<Result<_, _>>()?,
                },
                #[cfg(test)]
                ControlEquation::ImportResults {
                    input,
                    original_input,
                    input_ordinal,
                    worker,
                    ports,
                } => ControlEquation::ImportResults {
                    input: keys.identity(input),
                    original_input: keys.identity(original_input),
                    input_ordinal,
                    worker,
                    ports,
                },
                #[cfg(test)]
                ControlEquation::MaterializeDeclaredControl {
                    unpack_equation,
                    result_index,
                    output,
                    entry: value,
                } => ControlEquation::MaterializeDeclaredControl {
                    unpack_equation,
                    result_index,
                    output: keys.identity(output),
                    entry: entry(value, keys, &mut token)?,
                },
                ControlEquation::TaskPacket {
                    owner,
                    before,
                    after,
                } => ControlEquation::TaskPacket {
                    owner: keys.packet_owner(owner),
                    before: pack(before, keys, &mut token)?,
                    after: pack(after, keys, &mut token)?,
                },
                ControlEquation::Unpack {
                    input,
                    envelope,
                    alternative,
                    results,
                } => ControlEquation::Unpack {
                    input: keys.identity(input),
                    envelope: keys.envelope(envelope),
                    alternative,
                    results: results
                        .into_iter()
                        .map(|value| result(value, keys))
                        .collect::<Result<_, _>>()?,
                },
                ControlEquation::Drop {
                    input,
                    envelope,
                    packet: value,
                } => ControlEquation::Drop {
                    input: keys.identity(input),
                    envelope: keys.envelope(envelope),
                    packet: packet(value, keys, &mut token)?,
                },
                ControlEquation::Channel {
                    input,
                    operation,
                    outputs,
                    envelope,
                } => ControlEquation::Channel {
                    input: input.map(|identity| keys.identity(identity)),
                    operation,
                    outputs: outputs
                        .into_iter()
                        .map(|(identity, value)| {
                            Ok((keys.identity(identity), entry(value, keys, &mut token)?))
                        })
                        .collect::<Result<_, Diagnostic>>()?,
                    envelope: keys.envelope(envelope),
                },
            });
        }
        let outputs = self
            .outputs
            .into_iter()
            .map(|value| {
                Ok(ReturnedControl {
                    output_ordinal: value.output_ordinal,
                    identity: keys.identity(value.identity),
                    sort: value.sort,
                    envelope: keys.envelope(value.envelope),
                    relation: value.relation,
                    packet: packet(value.packet, keys, &mut token)?,
                    path: value.path,
                    alternative: value.alternative,
                })
            })
            .collect::<Result<_, Diagnostic>>()?;
        let live = live
            .into_iter()
            .map(|(identity, value)| Ok((keys.identity(identity), entry(value, keys, &mut token)?)))
            .collect::<Result<_, Diagnostic>>()?;
        let pending = pending
            .into_iter()
            .map(|(identity, scope, value)| {
                Ok((
                    keys.identity(identity),
                    keys.scope(scope),
                    pack(value, keys, &mut token)?,
                ))
            })
            .collect::<Result<_, Diagnostic>>()?;
        Ok((
            FrozenControlSummary {
                relation: JointControlSummary {
                    inputs,
                    outputs,
                    equations,
                    channels,
                },
                data_inputs,
            },
            live,
            pending,
        ))
    }
}

#[cfg(test)]
mod capture_import_tests {
    use super::*;

    const DATA: u8 = 0;
    const SENDER: u8 = 1;
    const RECEIVER: u8 = 2;
    const TASK: u8 = 3;
    const SPAWN: u8 = 4;
    const OUTCOME: u8 = 5;
    const ERROR: u8 = 6;

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Worker;

    impl ControlWorker<u8> for Worker {
        fn inputs(&self) -> &[u8] {
            &[SENDER, DATA]
        }
        fn modes(&self) -> &[ParameterMode] {
            &[ParameterMode::Take, ParameterMode::Copy]
        }
        fn outputs(&self) -> &[u8] {
            &[ERROR, ERROR]
        }
        fn relations(&self) -> &[Option<ResultLoan>] {
            &[None, None]
        }
    }

    struct Semantics;

    impl ControlSemantics<u8, Worker> for Semantics {
        fn header(
            &mut self,
            sort: u8,
            span: Span,
        ) -> Result<Option<ControlHeader<u8, Worker>>, Diagnostic> {
            Ok(match sort {
                DATA => None,
                SENDER => Some(ControlHeader::Channel {
                    kind: ChannelControlKind::Sender,
                    payload: DATA,
                }),
                RECEIVER => Some(ControlHeader::Channel {
                    kind: ChannelControlKind::Receiver,
                    payload: DATA,
                }),
                TASK => Some(ControlHeader::Task {
                    kind: TaskControlKind::Task,
                    worker: Worker,
                }),
                SPAWN => Some(ControlHeader::Task {
                    kind: TaskControlKind::Spawn,
                    worker: Worker,
                }),
                OUTCOME => Some(ControlHeader::Task {
                    kind: TaskControlKind::Outcome,
                    worker: Worker,
                }),
                ERROR => Some(ControlHeader::TaskError),
                _ => return Err(error("unknown test control sort", span)),
            })
        }

        fn equate(&mut self, actual: u8, expected: u8, span: Span) -> Result<(), Diagnostic> {
            if actual != expected {
                return Err(error("different test sorts", span));
            }
            Ok(())
        }

        fn sort(
            &mut self,
            header: &ControlHeader<u8, Worker>,
            span: Span,
        ) -> Result<u8, Diagnostic> {
            match header {
                ControlHeader::Task {
                    kind: TaskControlKind::Task,
                    ..
                } => Ok(TASK),
                ControlHeader::Task {
                    kind: TaskControlKind::Spawn,
                    ..
                } => Ok(SPAWN),
                ControlHeader::Task {
                    kind: TaskControlKind::Outcome,
                    ..
                } => Ok(OUTCOME),
                ControlHeader::TaskError => Ok(ERROR),
                ControlHeader::Channel {
                    kind: ChannelControlKind::Sender,
                    payload: DATA,
                } => Ok(SENDER),
                ControlHeader::Channel {
                    kind: ChannelControlKind::Receiver,
                    payload: DATA,
                } => Ok(RECEIVER),
                _ => Err(error("unsupported test control header", span)),
            }
        }
    }

    type State = ControlFlowState<u8, Worker, u8>;

    fn nested_sender(results: &[JointControlResult<u8, Infallible>]) -> ControlIdentity {
        let JointControlResult::Recovered {
            input_ordinal: 0,
            sort: SENDER,
            origin: CaptureOrigin::Control { identity },
        } = results[0]
        else {
            panic!("first capture must retain its original nested control")
        };
        identity
    }

    #[test]
    fn moved_inherited_task_exposes_exact_capture_once() {
        let mut state = State::default();
        let span = Span::default();
        let original = state
            .bind_input(&mut Semantics, 7, TASK, ParameterMode::Take, span)
            .unwrap();
        let moved = state.move_control(original, span).unwrap();
        let results = state
            .take_original_input_captures(
                &mut Semantics,
                OriginalInputCaptureCustody::Live(moved),
                span,
            )
            .unwrap();
        let sender = state.entry(nested_sender(&results), span).unwrap();
        assert_eq!(sender.envelope, ControlEnvelope::Input { input_ordinal: 7 });
        assert_eq!(sender.mode, ParameterMode::Take);
        assert_eq!(
            sender.path,
            Some(EnvelopePath {
                input_ordinal: 7,
                control_path: vec![0]
            })
        );
        assert!(matches!(
            results[1],
            JointControlResult::Recovered {
                input_ordinal: 1,
                sort: DATA,
                origin: CaptureOrigin::EnvelopeData {
                    input_ordinal: 7,
                    slot: EnvelopeDataSlot::Capture(1),
                    ..
                },
            }
        ));
        assert!(matches!(
            state.entry(moved, span).unwrap().packet,
            ControlPacket::Task(PendingControlPack::Retired { .. })
        ));
        assert!(
            state
                .take_original_input_captures(
                    &mut Semantics,
                    OriginalInputCaptureCustody::Live(moved),
                    span,
                )
                .is_err()
        );
        assert!(state.is_live(nested_sender(&results)));
    }

    #[test]
    fn borrowed_task_and_completed_outcome_cannot_recreate_launch_captures() {
        for (sort, mode) in [(TASK, ParameterMode::In), (OUTCOME, ParameterMode::Take)] {
            let mut state = State::default();
            let span = Span::default();
            let input = state
                .bind_input(&mut Semantics, 7, sort, mode, span)
                .unwrap();
            let before = state.clone();
            assert!(
                state
                    .take_original_input_captures(
                        &mut Semantics,
                        OriginalInputCaptureCustody::Live(input),
                        span,
                    )
                    .is_err()
            );
            assert_eq!(state, before);
        }
    }

    #[test]
    fn scope_owned_inherited_packet_survives_holder_drop_without_duplicate_capture_import() {
        let mut state = State::default();
        let span = Span::default();
        let scope = state.new_scope(span).unwrap();
        let endpoints = state
            .channel_new(&mut Semantics, scope, DATA, span)
            .unwrap();
        let job = state
            .spawn(
                &mut Semantics,
                scope,
                Worker,
                vec![
                    ControlSlot {
                        input_ordinal: 0,
                        sort: SENDER,
                        mode: ParameterMode::Take,
                        origin: CaptureOrigin::Control {
                            identity: endpoints[0],
                        },
                        ancestors: Vec::new(),
                        value: 0,
                        guard: None,
                    },
                    ControlSlot {
                        input_ordinal: 1,
                        sort: DATA,
                        mode: ParameterMode::Copy,
                        origin: CaptureOrigin::LocalData {
                            identity: LocalCaptureIdentity::Scalar(11),
                            born_in: None,
                        },
                        ancestors: Vec::new(),
                        value: 11,
                        guard: None,
                    },
                ],
                span,
            )
            .unwrap();
        state.discard(job, span).unwrap();
        let inherited = PendingControlPack::Input {
            input_ordinal: 7,
            control_path: vec![2],
            worker: Worker,
        };
        let mut retained = inherited.clone();
        let results = state
            .take_original_input_captures(
                &mut Semantics,
                OriginalInputCaptureCustody::Pending {
                    job,
                    scope,
                    pack: &mut retained,
                },
                span,
            )
            .unwrap();
        let sender = state.entry(nested_sender(&results), span).unwrap();
        assert_eq!(sender.envelope, ControlEnvelope::Fresh { scope });
        assert_eq!(
            sender.path,
            Some(EnvelopePath {
                input_ordinal: 7,
                control_path: vec![2, 0]
            })
        );
        assert_eq!(state.pending_jobs.get(&job), Some(&scope));
        assert!(matches!(retained, PendingControlPack::Retired { .. }));
        let mut stale_packet = inherited;
        assert!(
            state
                .take_original_input_captures(
                    &mut Semantics,
                    OriginalInputCaptureCustody::Pending {
                        job,
                        scope,
                        pack: &mut stale_packet
                    },
                    span,
                )
                .is_err()
        );
        assert!(state.is_live(nested_sender(&results)));
    }

    #[test]
    fn retained_job_packet_installs_once_from_one_prepared_receipt() {
        let mut state = State::default();
        let span = Span::default();
        let scope = state.new_scope(span).unwrap();
        let endpoints = state
            .channel_new(&mut Semantics, scope, DATA, span)
            .unwrap();
        let job = state
            .spawn(
                &mut Semantics,
                scope,
                Worker,
                vec![
                    ControlSlot {
                        input_ordinal: 0,
                        sort: SENDER,
                        mode: ParameterMode::Take,
                        origin: CaptureOrigin::Control {
                            identity: endpoints[0],
                        },
                        ancestors: Vec::new(),
                        value: 0,
                        guard: None,
                    },
                    ControlSlot {
                        input_ordinal: 1,
                        sort: DATA,
                        mode: ParameterMode::Copy,
                        origin: CaptureOrigin::LocalData {
                            identity: LocalCaptureIdentity::Scalar(11),
                            born_in: None,
                        },
                        ancestors: Vec::new(),
                        value: 11,
                        guard: None,
                    },
                ],
                span,
            )
            .unwrap();
        let mut retained = match &state.entry(job, span).unwrap().packet {
            ControlPacket::Task(pack) => pack.clone(),
            _ => panic!("spawn must retain its actual task packet"),
        };
        state.discard(job, span).unwrap();
        let owner = InputCaptureOwner::Pending { job, scope };
        let receipt = state
            .prepare_task_retirement(&mut Semantics, owner, Some(&retained), span)
            .unwrap();
        assert!(
            state
                .prepare_task_retirement(&mut Semantics, owner, Some(&retained), span)
                .is_err()
        );
        let installed = state
            .install_pending_task_packet(receipt, &mut retained, span)
            .unwrap();
        assert!(matches!(retained, PendingControlPack::Retired { .. }));
        state.authenticates_recorded(&installed, span).unwrap();
        assert!(matches!(
            installed.equations(),
            [ControlEquation::TaskPacket { .. }]
        ));
        assert!(
            state
                .prepare_task_retirement(&mut Semantics, owner, Some(&retained), span)
                .is_err()
        );
    }

    fn error_control(state: &mut State) -> ControlIdentity {
        state
            .insert(
                ControlEntry {
                    sort: ERROR,
                    envelope: ControlEnvelope::ScopeFree,
                    mode: ParameterMode::Take,
                    packet: ControlPacket::Error,
                    alternative: None,
                    path: None,
                },
                Span::default(),
            )
            .unwrap()
    }

    #[test]
    fn inherited_task_imports_executes_and_completes_once() {
        let span = Span::default();
        let mut state = State::default();
        let input = state
            .bind_input(&mut Semantics, 7, TASK, ParameterMode::Take, span)
            .unwrap();
        state
            .take_original_input_captures(
                &mut Semantics,
                OriginalInputCaptureCustody::Live(input),
                span,
            )
            .unwrap();
        let owner = InputCaptureOwner::Live(input);
        let first = error_control(&mut state);
        let second = error_control(&mut state);
        let unchanged = state.clone();
        assert!(
            state
                .prepare_task_completion(
                    &mut Semantics,
                    owner,
                    None,
                    vec![1, 2],
                    vec![(0, first), (1, first)],
                    span
                )
                .is_err()
        );
        assert_eq!(state, unchanged);
        let receipt = state
            .prepare_task_completion(
                &mut Semantics,
                owner,
                None,
                vec![1, 2],
                vec![(0, first), (1, second)],
                span,
            )
            .unwrap();
        assert!(!state.is_live(first) && !state.is_live(second));
        state.install_live_task_packet(receipt, span).unwrap();
        assert!(matches!(
            state.entry(input, span).unwrap().packet,
            ControlPacket::Task(PendingControlPack::Completed { .. })
        ));
        assert!(
            state
                .take_original_input_captures(
                    &mut Semantics,
                    OriginalInputCaptureCustody::Live(input),
                    span
                )
                .is_err()
        );
        assert!(
            state
                .prepare_task_completion(&mut Semantics, owner, None, vec![1, 2], Vec::new(), span)
                .is_err()
        );
        let retirement = state
            .prepare_task_retirement(&mut Semantics, owner, None, span)
            .unwrap();
        state.install_live_task_packet(retirement, span).unwrap();
        assert!(
            state
                .prepare_task_retirement(&mut Semantics, owner, None, span)
                .is_err()
        );
    }

    #[test]
    fn retained_inherited_packet_completes_only_from_its_authentic_import() {
        let span = Span::default();
        let mut state = State::default();
        let scope = state.new_scope(span).unwrap();
        let endpoints = state
            .channel_new(&mut Semantics, scope, DATA, span)
            .unwrap();
        let job = state
            .spawn(
                &mut Semantics,
                scope,
                Worker,
                vec![
                    ControlSlot {
                        input_ordinal: 0,
                        sort: SENDER,
                        mode: ParameterMode::Take,
                        origin: CaptureOrigin::Control {
                            identity: endpoints[0],
                        },
                        ancestors: Vec::new(),
                        value: 0,
                        guard: None,
                    },
                    ControlSlot {
                        input_ordinal: 1,
                        sort: DATA,
                        mode: ParameterMode::Copy,
                        origin: CaptureOrigin::LocalData {
                            identity: LocalCaptureIdentity::Scalar(11),
                            born_in: None,
                        },
                        ancestors: Vec::new(),
                        value: 11,
                        guard: None,
                    },
                ],
                span,
            )
            .unwrap();
        state.discard(job, span).unwrap();
        let owner = InputCaptureOwner::Pending { job, scope };
        let mut retained = PendingControlPack::Input {
            input_ordinal: 7,
            control_path: vec![2],
            worker: Worker,
        };
        let first = error_control(&mut state);
        let second = error_control(&mut state);
        let mut unextracted = PendingControlPack::Retired { worker: Worker };
        assert!(
            state
                .prepare_task_completion(
                    &mut Semantics,
                    owner,
                    Some(&unextracted),
                    vec![1, 2],
                    vec![(0, first), (1, second)],
                    span
                )
                .is_err()
        );
        state
            .take_original_input_captures(
                &mut Semantics,
                OriginalInputCaptureCustody::Pending {
                    job,
                    scope,
                    pack: &mut retained,
                },
                span,
            )
            .unwrap();
        let receipt = state
            .prepare_task_completion(
                &mut Semantics,
                owner,
                Some(&retained),
                vec![1, 2],
                vec![(0, first), (1, second)],
                span,
            )
            .unwrap();
        state
            .install_pending_task_packet(receipt, &mut retained, span)
            .unwrap();
        assert!(matches!(retained, PendingControlPack::Completed { .. }));
        assert!(
            state
                .prepare_task_completion(
                    &mut Semantics,
                    owner,
                    Some(&retained),
                    vec![1, 2],
                    Vec::new(),
                    span
                )
                .is_err()
        );
        unextracted = PendingControlPack::Retired { worker: Worker };
        assert!(
            state
                .prepare_task_retirement(&mut Semantics, owner, Some(&unextracted), span)
                .is_err()
        );
    }

    #[test]
    fn joined_result_retains_actual_scope_custody_without_consuming_outputs_again() {
        let span = Span::default();
        let mut state = State::default();
        let scope = state.new_scope(span).unwrap();
        let endpoints = state
            .channel_new(&mut Semantics, scope, DATA, span)
            .unwrap();
        let job = state
            .spawn(
                &mut Semantics,
                scope,
                Worker,
                vec![
                    ControlSlot {
                        input_ordinal: 0,
                        sort: SENDER,
                        mode: ParameterMode::Take,
                        origin: CaptureOrigin::Control {
                            identity: endpoints[0],
                        },
                        ancestors: Vec::new(),
                        value: 0,
                        guard: None,
                    },
                    ControlSlot {
                        input_ordinal: 1,
                        sort: DATA,
                        mode: ParameterMode::Copy,
                        origin: CaptureOrigin::LocalData {
                            identity: LocalCaptureIdentity::Scalar(11),
                            born_in: None,
                        },
                        ancestors: Vec::new(),
                        value: 11,
                        guard: None,
                    },
                ],
                span,
            )
            .unwrap();
        let mut retained = match &state.entry(job, span).unwrap().packet {
            ControlPacket::Task(pack) => pack.clone(),
            _ => panic!("spawn must retain its actual task packet"),
        };
        let stale = retained.clone();
        let outputs = state.unpack(&mut Semantics, job, 0, span).unwrap();
        let JointControlResult::Control { identity: task, .. } = outputs[0] else {
            panic!("successful spawn must produce Task")
        };
        let first = error_control(&mut state);
        let second = error_control(&mut state);
        let completed = state
            .prepare_task_completion(
                &mut Semantics,
                InputCaptureOwner::Live(task),
                None,
                vec![1, 2],
                vec![(0, first), (1, second)],
                span,
            )
            .unwrap();
        state.install_live_task_packet(completed, span).unwrap();
        let joined = state.join(&mut Semantics, task, span).unwrap();
        let receipt = state
            .retain_joined_task_packet(job, scope, joined, &mut retained, span)
            .unwrap();
        state.authenticates_recorded(&receipt, span).unwrap();
        assert!(!state.is_live(first) && !state.is_live(second));
        assert!(
            matches!(&retained, PendingControlPack::Completed { controls, .. }
            if controls[0].1 == first && controls[1].1 == second)
        );
        let mut stale = stale;
        assert!(
            state
                .retain_joined_task_packet(job, scope, joined, &mut stale, span)
                .is_err()
        );
        state.discard(joined, span).unwrap();
        assert_eq!(state.pending_jobs.get(&job), Some(&scope));
        assert!(matches!(retained, PendingControlPack::Completed { .. }));
    }

    #[test]
    fn extracted_capture_completion_rejects_a_changed_holder_version() {
        let span = Span::default();
        let mut state = State::default();
        let input = state
            .bind_input(&mut Semantics, 7, TASK, ParameterMode::Take, span)
            .unwrap();
        state
            .take_original_input_captures(
                &mut Semantics,
                OriginalInputCaptureCustody::Live(input),
                span,
            )
            .unwrap();
        state.select_alternative(input, None, span).unwrap();
        let first = error_control(&mut state);
        let second = error_control(&mut state);
        let unchanged = state.clone();
        assert!(
            state
                .prepare_task_completion(
                    &mut Semantics,
                    InputCaptureOwner::Live(input),
                    None,
                    vec![1, 2],
                    vec![(0, first), (1, second)],
                    span
                )
                .is_err()
        );
        assert_eq!(state, unchanged);
        assert!(state.move_control(input, span).is_err());
        assert!(state.join(&mut Semantics, input, span).is_err());
        assert_eq!(state, unchanged);
    }

    #[test]
    fn logical_capture_coordinates_are_sparse_injective_and_explicitly_bound() {
        let span = Span::default();
        let mut keys = ControlSummaryFreezer::default();
        assert!(keys.logical(7).is_err());
        keys.bind_logical(7, 42, span).unwrap();
        keys.bind_logical(9, 81, span).unwrap();
        assert_eq!(keys.logical(7).unwrap(), 42);
        assert_eq!(keys.logical(9).unwrap(), 81);
        assert!(keys.bind_logical(7, 43, span).is_err());
        assert!(keys.bind_logical(8, 42, span).is_err());
        assert_eq!(keys.logical_keys().len(), 2);
    }

    #[test]
    fn descriptor_logical_coordinates_never_collapse_into_native_logical_coordinates() {
        let span = Span::default();
        let mut keys = ControlSummaryFreezer::default();
        keys.bind_logical(7, 42, span).unwrap();
        assert!(keys.descriptor_logical(7).is_err());
        assert!(
            keys.origin(CaptureOrigin::<Infallible>::LocalData {
                identity: LocalCaptureIdentity::DescriptorLogical(7),
                born_in: None,
            })
            .is_err()
        );
        let before = keys.count_tokens();
        keys.bind_descriptor_logical(7, 42, span).unwrap();
        assert_eq!(keys.count_tokens(), before + 6);
        assert_eq!(keys.logical(7).unwrap(), 42);
        assert_eq!(keys.descriptor_logical(7).unwrap(), 42);
        let logical = keys
            .origin(CaptureOrigin::<Infallible>::LocalData {
                identity: LocalCaptureIdentity::Logical(7),
                born_in: None,
            })
            .unwrap();
        let descriptor = keys
            .origin(CaptureOrigin::<Infallible>::LocalData {
                identity: LocalCaptureIdentity::DescriptorLogical(7),
                born_in: None,
            })
            .unwrap();
        assert_ne!(logical, descriptor);
        assert!(matches!(
            descriptor,
            CaptureOrigin::LocalData {
                identity: LocalCaptureIdentity::DescriptorLogical(42),
                ..
            }
        ));
        keys.bind_descriptor_logical(9, 81, span).unwrap();
        assert!(keys.bind_descriptor_logical(7, 43, span).is_err());
        assert!(keys.bind_descriptor_logical(8, 42, span).is_err());
        assert_eq!(keys.descriptor_logical_keys().len(), 2);
        assert_eq!(keys.logical_keys().len(), 1);
        assert_eq!(keys, keys.clone());
    }

    #[test]
    fn unpacked_completed_controls_preserve_their_original_owner_binding() {
        let span = Span::default();
        let mut state = State::default();
        let task = state
            .bind_input(&mut Semantics, 7, TASK, ParameterMode::Take, span)
            .unwrap();
        let first = error_control(&mut state);
        let second = error_control(&mut state);
        let original = state
            .current_control_binding(first, span)
            .unwrap()
            .binding()
            .clone();
        let completed = state
            .prepare_task_completion(
                &mut Semantics,
                InputCaptureOwner::Live(task),
                None,
                vec![1, 2],
                vec![(0, first), (1, second)],
                span,
            )
            .unwrap();
        state.install_live_task_packet(completed, span).unwrap();
        let outcome = state.join(&mut Semantics, task, span).unwrap();
        let outputs = state.unpack(&mut Semantics, outcome, 0, span).unwrap();
        let JointControlResult::Control {
            identity: restored, ..
        } = outputs[0]
        else {
            panic!("completed TaskError output must retain its actual saved control");
        };
        let actual = state
            .current_control_binding(restored, span)
            .unwrap()
            .binding();
        assert!(original.same_binding(actual));
        assert!(original.same_owner(actual));
        assert_ne!(first, restored);
        let saved = state.entry(restored, span).unwrap().clone();
        assert!(state.restore_packet_control(first, saved, span).is_err());
    }

    #[test]
    fn forked_control_scope_and_channel_births_never_alias() {
        let span = Span::default();
        let mut original = State::default();
        let inherited = error_control(&mut original);
        let inherited_scope = original.new_scope(span).unwrap();
        let inherited_channel = original.new_channel_identity(span).unwrap();
        let mut left = original.clone();
        let mut right = original.clone();
        assert!(left.entry(inherited, span).is_ok() && right.entry(inherited, span).is_ok());
        assert_eq!(left.scopes[0], inherited_scope);
        assert_eq!(right.scopes[0], inherited_scope);
        assert!(
            left.current_control_binding(inherited, span)
                .unwrap()
                .binding()
                .same_binding(
                    right
                        .current_control_binding(inherited, span)
                        .unwrap()
                        .binding()
                )
        );
        let left_control = error_control(&mut left);
        let right_control = error_control(&mut right);
        assert_eq!(left_control.arena, right_control.arena);
        assert_eq!(left_control.ordinal, right_control.ordinal);
        assert_ne!(left_control, right_control);
        let left_scope = left.new_scope(span).unwrap();
        let right_scope = right.new_scope(span).unwrap();
        assert_eq!(left_scope.ordinal, right_scope.ordinal);
        assert_ne!(left_scope, right_scope);
        let left_channel = left.new_channel_identity(span).unwrap();
        let right_channel = right.new_channel_identity(span).unwrap();
        assert_eq!(left_channel.ordinal, right_channel.ordinal);
        assert_ne!(left_channel, right_channel);
        assert_ne!(left_channel, inherited_channel);
        let mut joint = ControlSummaryFreezer::default();
        assert_ne!(joint.identity(left_control), joint.identity(right_control));
        assert_ne!(joint.scope(left_scope), joint.scope(right_scope));
        assert_ne!(joint.channel(left_channel), joint.channel(right_channel));
        let mut separate_left = ControlSummaryFreezer::default();
        let mut separate_right = ControlSummaryFreezer::default();
        let frozen_left = separate_left.identity(left_control);
        let frozen_right = separate_right.identity(right_control);
        assert_eq!(frozen_left, frozen_right);
        assert_eq!(frozen_left.birth, 0);
        assert_eq!(separate_left.scope(left_scope).birth, 0);
        assert_eq!(separate_right.channel(right_channel).birth, 0);
        let binding = left
            .current_control_binding(left_control, span)
            .unwrap()
            .binding()
            .clone();
        let moved = left.move_control(left_control, span).unwrap();
        assert_ne!(moved.birth, left_control.birth);
        assert!(binding.same_binding(left.current_control_binding(moved, span).unwrap().binding()));
        left.select_alternative(moved, None, span).unwrap();
        assert!(left.entry(moved, span).is_ok());
    }

    #[test]
    fn recorded_capture_import_executes_once_in_the_same_actual_causal_log() {
        let span = Span::default();
        let mut state = State::default();
        let bound = state
            .execute_recorded(
                ControlTransition::BindInput {
                    input_ordinal: 7,
                    sort: TASK,
                    mode: ParameterMode::Take,
                },
                &mut Semantics,
                span,
            )
            .unwrap();
        let ControlTransitionResult::Identity(input) = *bound.result() else {
            panic!("recorded input binding must produce its actual control identity");
        };
        let before_import = state.clone();
        let first = state.event_count();
        let namespace = state.namespace(span).unwrap();
        let imported = state
            .take_original_input_captures_recorded(
                &mut Semantics,
                OriginalInputCaptureCustody::Live(input),
                span,
            )
            .unwrap();
        state.authenticates_capture_import(&imported, span).unwrap();
        assert_eq!(imported.owner(), InputCaptureOwner::Live(input));
        assert_eq!(imported.first_equation(), first);
        assert_eq!(state.event_count(), first + 1);
        assert!(
            imported
                .before_action()
                .unwrap()
                .same_action(bound.action())
        );
        assert!(imported.action().follows(Some(bound.action())));
        assert!(imported.same_execution(&imported.clone()));
        assert!(
            matches!(imported.equation(), ControlEquation::ImportCaptures {
            owner: InputCaptureOwner::Live(actual), input_ordinal: 7, control_path, results, ..
        } if *actual == input && control_path.is_empty() && results == imported.results())
        );
        assert!(!namespace.after_capture_import(&imported));
        let advanced = namespace.advance_capture_import(&imported).unwrap();
        assert_eq!(advanced, state.namespace(span).unwrap());
        assert!(advanced.after_capture_import(&imported));
        assert!(advanced.advance_capture_import(&imported).is_err());
        assert!(namespace.advance(&bound).is_err());
        let sender = nested_sender(imported.results());
        assert!(state.is_live(sender));
        assert_eq!(
            state.entry(sender, span).unwrap().path,
            Some(EnvelopePath {
                input_ordinal: 7,
                control_path: vec![0]
            })
        );
        assert!(
            before_import
                .authenticates_capture_import(&imported, span)
                .is_err()
        );
        let unchanged = state.clone();
        assert!(
            state
                .take_original_input_captures_recorded(
                    &mut Semantics,
                    OriginalInputCaptureCustody::Live(input),
                    span
                )
                .is_err()
        );
        assert_eq!(state, unchanged);
        assert!(
            state
                .control_action_head()
                .unwrap()
                .same_action(imported.action())
        );
        let mut sibling = before_import;
        let sibling_import = sibling
            .take_original_input_captures_recorded(
                &mut Semantics,
                OriginalInputCaptureCustody::Live(input),
                span,
            )
            .unwrap();
        assert!(!imported.same_execution(&sibling_import));
        assert!(!imported.action().same_action(sibling_import.action()));
        assert!(
            state
                .authenticates_capture_import(&sibling_import, span)
                .is_err()
        );
    }

    fn recorded_original_input(
        state: &mut State,
        ordinal: usize,
        sort: u8,
        mode: ParameterMode,
    ) -> (
        ControlIdentity,
        ControlTransitionReceipt<u8, Worker, u8, Infallible>,
    ) {
        let receipt = state
            .execute_recorded(
                ControlTransition::BindInput {
                    input_ordinal: ordinal,
                    sort,
                    mode,
                },
                &mut Semantics,
                Span::default(),
            )
            .unwrap();
        let ControlTransitionResult::Identity(input) = *receipt.result() else {
            panic!("input binding must return its actual identity")
        };
        (input, receipt)
    }
    fn recorded_completed_refinement(
        state: &mut State,
        input: ControlIdentity,
    ) -> ControlTransitionReceipt<u8, Worker, u8, Infallible> {
        state
            .execute_recorded(
                ControlTransition::Refine {
                    input,
                    alternative: Some(0),
                },
                &mut Semantics,
                Span::default(),
            )
            .unwrap()
    }

    #[test]
    fn original_outcome_entry_is_captured_at_the_real_input_prefix() {
        let span = Span::default();
        let mut state = State::default();
        let (input, bind) = recorded_original_input(&mut state, 7, OUTCOME, ParameterMode::Take);
        let entry = state
            .capture_original_input_outcome_entry(&mut Semantics, input, &bind, span)
            .unwrap();
        state
            .authenticates_original_input_outcome_entry(&entry, span)
            .unwrap();
        assert_eq!(entry.input_ordinal(), 7);
        assert_eq!(entry.sort(), OUTCOME);
        assert!(entry.path().control_path.is_empty());
        assert!(
            entry
                .current()
                .binding()
                .same_binding(bind.post_control().unwrap().1.binding())
        );
        recorded_original_input(&mut state, 8, OUTCOME, ParameterMode::Take);
        state
            .authenticates_original_input_outcome_entry(&entry, span)
            .unwrap();
        assert!(
            state
                .capture_original_input_outcome_entry(&mut Semantics, input, &bind, span)
                .is_err()
        );
        recorded_completed_refinement(&mut state, input);
        assert!(
            state
                .authenticates_original_input_outcome_entry(&entry, span)
                .is_err()
        );
    }

    #[test]
    fn selected_original_outcome_imports_only_typed_ports_once_without_owners() {
        let span = Span::default();
        let mut state = State::default();
        let (input, bind) = recorded_original_input(&mut state, 7, OUTCOME, ParameterMode::Take);
        let refined = recorded_completed_refinement(&mut state, input);
        let selected = state
            .select_original_input_outcome(&mut Semantics, input, &bind, &refined, span)
            .unwrap();
        let second = state
            .select_original_input_outcome(&mut Semantics, input, &bind, &refined, span)
            .unwrap();
        state
            .authenticates_original_input_outcome(&selected, span)
            .unwrap();
        let namespace = state.current_namespace(span).unwrap();
        let owners = state.live.len();
        let before = state.clone();
        let imported = state.import_original_input_results(selected, span).unwrap();
        state.authenticates_input_results(&imported, span).unwrap();
        assert_eq!(state.current_namespace(span).unwrap(), namespace);
        assert_eq!(state.live.len(), owners);
        assert_eq!(imported.selected_input(), input);
        assert_eq!(imported.original_input(), input);
        assert_eq!(imported.ports().len(), 2);
        assert!(
            imported
                .ports()
                .iter()
                .enumerate()
                .all(|(ordinal, port)| port.output_ordinal == ordinal
                    && port.sort == ERROR
                    && port.relation.is_none())
        );
        assert!(
            matches!(imported.transition().equations(), [ControlEquation::ImportResults { input: actual, input_ordinal: 7, .. }] if *actual == input)
        );
        assert!(before.authenticates_input_results(&imported, span).is_err());
        let unchanged = state.clone();
        assert!(state.import_original_input_results(second, span).is_err());
        assert_eq!(state, unchanged);
        assert!(
            state
                .select_original_input_outcome(&mut Semantics, input, &bind, &refined, span)
                .is_err()
        );
        assert!(
            state
                .execute_recorded(
                    ControlTransition::ImportResults {
                        input,
                        original_input: input
                    },
                    &mut Semantics,
                    span
                )
                .is_err()
        );
        assert_eq!(state, unchanged);
    }

    #[test]
    fn original_outcome_selection_rejects_borrowed_future_and_sibling_phases() {
        let span = Span::default();
        let mut borrowed = State::default();
        let (input, bind) = recorded_original_input(&mut borrowed, 7, OUTCOME, ParameterMode::In);
        let refined = recorded_completed_refinement(&mut borrowed, input);
        assert!(
            borrowed
                .select_original_input_outcome(&mut Semantics, input, &bind, &refined, span)
                .is_err()
        );
        let mut future = State::default();
        let (task, task_bind) = recorded_original_input(&mut future, 7, TASK, ParameterMode::Take);
        let outcome = future.join(&mut Semantics, task, span).unwrap();
        let refined = recorded_completed_refinement(&mut future, outcome);
        assert!(
            future
                .select_original_input_outcome(&mut Semantics, outcome, &task_bind, &refined, span)
                .is_err()
        );
        let mut left = State::default();
        let (input, bind) = recorded_original_input(&mut left, 7, OUTCOME, ParameterMode::Take);
        let mut right = left.clone();
        let refined_left = recorded_completed_refinement(&mut left, input);
        let refined_right = recorded_completed_refinement(&mut right, input);
        assert!(
            left.select_original_input_outcome(&mut Semantics, input, &bind, &refined_right, span)
                .is_err()
        );
        let selected = left
            .select_original_input_outcome(&mut Semantics, input, &bind, &refined_left, span)
            .unwrap();
        left.select_alternative(input, Some(0), span).unwrap();
        assert!(left.import_original_input_results(selected, span).is_err());
        assert!(
            left.select_original_input_outcome(&mut Semantics, input, &bind, &refined_left, span)
                .is_err()
        );
    }

    type ConditionalState = ControlFlowState<u8, Worker, u8, u64>;
    fn conditional_spawn(state: &mut ConditionalState) -> ControlIdentity {
        state
            .insert(
                ControlEntry {
                    sort: SPAWN,
                    envelope: ControlEnvelope::Conditional(11),
                    mode: ParameterMode::Take,
                    packet: ControlPacket::Task(PendingControlPack::Conditional {
                        worker: Worker,
                        envelope: 11,
                        control_path: Vec::new(),
                    }),
                    alternative: Some(1),
                    path: None,
                },
                Span::default(),
            )
            .unwrap()
    }
    fn recorded_conditional_rejection(
        state: &mut ConditionalState,
        input: ControlIdentity,
    ) -> ControlTransitionReceipt<u8, Worker, u8, u64> {
        state
            .execute_recorded(
                ControlTransition::Unpack {
                    input,
                    alternative: 1,
                },
                &mut Semantics,
                Span::default(),
            )
            .unwrap()
    }

    #[test]
    fn declared_control_materialization_is_once_for_the_exact_recorded_port() {
        let span = Span::default();
        let mut state = ConditionalState::default();
        let input = conditional_spawn(&mut state);
        let unpack = recorded_conditional_rejection(&mut state, input);
        let before = state.clone();
        assert!(
            state
                .materialize_declared_control(&mut Semantics, &unpack, 1, span)
                .is_err()
        );
        assert!(
            state
                .materialize_declared_control(&mut Semantics, &unpack, 100, span)
                .is_err()
        );
        assert_eq!(state, before);
        let materialized = state
            .materialize_declared_control(&mut Semantics, &unpack, 0, span)
            .unwrap();
        state
            .authenticates_declared_control(&materialized, span)
            .unwrap();
        assert!(materialized.original_unpack().same_execution(&unpack));
        assert_eq!(materialized.result_index(), 0);
        assert!(
            matches!(materialized.port().unwrap(), JointControlResult::DeclaredControl {
            input_ordinal: 0, sort: SENDER, envelope: 11, control_path,
        } if control_path == &[0])
        );
        let entry = state.entry(materialized.output(), span).unwrap();
        assert_eq!(entry.sort, SENDER);
        assert_eq!(entry.envelope, ControlEnvelope::Conditional(11));
        let channel = entry.packet.channel_identity().unwrap();
        let channels_before = state.next_channel;
        assert_eq!(state.declared_channel(11, &[0], span).unwrap(), channel);
        assert_eq!(state.next_channel, channels_before);
        let fork = state
            .channel(
                &mut Semantics,
                materialized.output(),
                crate::ast::CpuChannelOperation::SenderFork,
                DATA,
                None,
                None,
                span,
            )
            .unwrap()[0];
        assert_eq!(
            state.entry(fork, span).unwrap().packet.channel_identity(),
            Some(channel)
        );
        let unchanged = state.clone();
        assert!(
            state
                .materialize_declared_control(&mut Semantics, &unpack, 0, span)
                .is_err()
        );
        assert_eq!(state, unchanged);
        state.discard(materialized.output(), span).unwrap();
        assert!(
            state
                .materialize_declared_control(&mut Semantics, &unpack, 0, span)
                .is_err()
        );
        let frozen = state
            .freeze_boundary(
                Vec::new(),
                Vec::new(),
                &mut ControlSummaryFreezer::default(),
                |value, _| Ok(value),
                span,
            )
            .unwrap();
        assert!(frozen.graph.equations.iter().any(|equation| matches!(
            equation,
            ControlEquation::MaterializeDeclaredControl {
                result_index: 0,
                ..
            }
        )));
    }

    #[test]
    fn declared_control_rejects_foreign_and_sibling_unpack_receipts() {
        let span = Span::default();
        let mut prefix = ConditionalState::default();
        let input = conditional_spawn(&mut prefix);
        let mut left = prefix.clone();
        let mut right = prefix;
        let left_unpack = recorded_conditional_rejection(&mut left, input);
        let right_unpack = recorded_conditional_rejection(&mut right, input);
        assert_eq!(left_unpack.equations(), right_unpack.equations());
        assert!(!left_unpack.action().same_action(right_unpack.action()));
        let unchanged = left.clone();
        assert!(
            left.materialize_declared_control(&mut Semantics, &right_unpack, 0, span)
                .is_err()
        );
        assert_eq!(left, unchanged);
        let mut foreign = ConditionalState::default();
        let unchanged = foreign.clone();
        assert!(
            foreign
                .materialize_declared_control(&mut Semantics, &left_unpack, 0, span)
                .is_err()
        );
        assert_eq!(foreign, unchanged);
        left.materialize_declared_control(&mut Semantics, &left_unpack, 0, span)
            .unwrap();
    }

    #[test]
    fn direct_reborrow_observes_only_the_private_acquisition_edge() {
        let span = Span::default();
        let mut state = State::default();
        let input = state
            .bind_input(&mut Semantics, 0, TASK, ParameterMode::In, span)
            .unwrap();
        let child = state
            .borrow_control(input, ParameterMode::In, span)
            .unwrap();
        let grandchild = state
            .borrow_control(child, ParameterMode::In, span)
            .unwrap();
        let original = state
            .current_control_binding(input, span)
            .unwrap()
            .binding();
        let child_binding = state
            .current_control_binding(child, span)
            .unwrap()
            .binding();
        let grandchild_binding = state
            .current_control_binding(grandchild, span)
            .unwrap()
            .binding();
        assert!(child_binding.is_direct_reborrow_of(original));
        assert!(grandchild_binding.is_direct_reborrow_of(child_binding));
        assert!(!grandchild_binding.is_direct_reborrow_of(original));
        assert!(!original.is_direct_reborrow_of(original));
        let mut foreign = State::default();
        let other = foreign
            .bind_input(&mut Semantics, 0, TASK, ParameterMode::In, span)
            .unwrap();
        assert!(
            !child_binding.is_direct_reborrow_of(
                foreign
                    .current_control_binding(other, span)
                    .unwrap()
                    .binding()
            )
        );
        let owner = state
            .bind_input(&mut Semantics, 1, TASK, ParameterMode::Take, span)
            .unwrap();
        let first = state
            .borrow_control(owner, ParameterMode::In, span)
            .unwrap();
        let nested = state
            .borrow_control(first, ParameterMode::In, span)
            .unwrap();
        let owned_root = state
            .current_control_binding(owner, span)
            .unwrap()
            .binding();
        let first_binding = state
            .current_control_binding(first, span)
            .unwrap()
            .binding();
        let nested_binding = state
            .current_control_binding(nested, span)
            .unwrap()
            .binding();
        assert!(!owned_root.borrowed());
        assert!(first_binding.is_direct_reborrow_of(owned_root));
        assert!(!nested_binding.is_direct_reborrow_of(owned_root));
        assert!(nested_binding.is_direct_reborrow_of(first_binding));
    }
}

#[derive(Clone, Debug)]
pub(crate) enum ControlTransition<S, W, D, E> {
    BindInput {
        input_ordinal: usize,
        sort: S,
        mode: ParameterMode,
    },
    Access {
        input: ControlIdentity,
        exclusive: bool,
    },
    Refine {
        input: ControlIdentity,
        alternative: Option<usize>,
    },
    Move {
        input: ControlIdentity,
    },
    Borrow {
        input: ControlIdentity,
        mode: ParameterMode,
    },
    Discard {
        input: ControlIdentity,
    },
    ScopeEnter,
    ScopeExit {
        scope: ControlScope,
    },
    RetireJob {
        input: ControlIdentity,
    },
    EnvelopeEqual {
        variable: E,
        expected: ControlEnvelope<E>,
    },
    Spawn {
        scope: ControlScope,
        worker: W,
        slots: Vec<ControlSlot<S, D, E>>,
    },
    Join {
        input: ControlIdentity,
    },
    Unpack {
        input: ControlIdentity,
        alternative: usize,
    },
    ChannelNew {
        scope: ControlScope,
        payload: S,
    },
    Channel {
        input: ControlIdentity,
        operation: crate::ast::CpuChannelOperation,
        payload: S,
        message: Option<CaptureOrigin<E>>,
        alternative: Option<usize>,
    },
    PrepareTaskPacket {
        owner: InputCaptureOwner,
        results: Vec<D>,
        controls: Vec<(usize, ControlIdentity)>,
        retire: bool,
    },
    InstallTaskPacket {
        owner: InputCaptureOwner,
    },
    RetainJoinedTaskPacket {
        job: ControlIdentity,
        scope: ControlScope,
        joined_output: ControlIdentity,
    },
    ImportResults {
        input: ControlIdentity,
        original_input: ControlIdentity,
    },
    MaterializeDeclaredControl {
        unpack_equation: usize,
        result_index: usize,
    },
}
#[derive(Clone, Debug)]
pub(crate) enum ControlTransitionResult<S, E> {
    Unit,
    Identity(ControlIdentity),
    Scope(ControlScope),
    Identities(Vec<ControlIdentity>),
    Unpacked(Vec<JointControlResult<S, E>>),
}
#[derive(Clone, Debug)]
struct ControlTransitionFact<S, W, D, E> {
    arena: u64,
    first: usize,
    operation: ControlTransition<S, W, D, E>,
    equations: Vec<ControlEquation<S, W, D, E>>,
    result: ControlTransitionResult<S, E>,
    before_next_identity: u64,
    after_next_identity: u64,
    before_next_scope: u64,
    after_next_scope: u64,
    before_next_channel: u64,
    after_next_channel: u64,
    before_action: Option<ControlActionSeal>,
    action: ControlActionSeal,
    post_control: Option<(ControlIdentity, ControlCurrentSeal)>,
}
#[derive(Clone, Debug)]
pub(crate) struct ControlTransitionReceipt<S, W, D, E>(
    std::rc::Rc<ControlTransitionFact<S, W, D, E>>,
);
impl<S, W, D, E> ControlTransitionReceipt<S, W, D, E> {
    pub(crate) fn operation(&self) -> &ControlTransition<S, W, D, E> {
        &self.0.operation
    }
    pub(crate) fn result(&self) -> &ControlTransitionResult<S, E> {
        &self.0.result
    }
    pub(crate) fn first_equation(&self) -> usize {
        self.0.first
    }
    pub(crate) fn equations(&self) -> &[ControlEquation<S, W, D, E>] {
        &self.0.equations
    }
    pub(crate) fn action(&self) -> &ControlActionSeal {
        &self.0.action
    }
    pub(crate) fn before_action(&self) -> Option<&ControlActionSeal> {
        self.0.before_action.as_ref()
    }
    pub(crate) fn post_control(&self) -> Option<(ControlIdentity, &ControlCurrentSeal)> {
        self.0
            .post_control
            .as_ref()
            .map(|(identity, current)| (*identity, current))
    }
    pub(crate) fn namespace(&self) -> (u64, u64, u64, u64, u64, u64, u64) {
        (
            self.0.arena,
            self.0.before_next_identity,
            self.0.after_next_identity,
            self.0.before_next_scope,
            self.0.after_next_scope,
            self.0.before_next_channel,
            self.0.after_next_channel,
        )
    }
    pub(crate) fn same_execution(&self, other: &Self) -> bool {
        std::rc::Rc::ptr_eq(&self.0, &other.0)
    }
}
impl<S, W, D, E> ControlFlowState<S, W, D, E>
where
    S: Copy + Eq,
    W: ControlWorker<S>,
    D: Clone + Eq,
    E: Copy + Eq,
{
    /// Execute the existing semantic operation exactly once. There is no public
    /// finish/receipt constructor and no closure that can claim it executed.
    pub(crate) fn execute_recorded(
        &mut self,
        operation: ControlTransition<S, W, D, E>,
        adapter: &mut impl ControlSemantics<S, W>,
        span: Span,
    ) -> Result<ControlTransitionReceipt<S, W, D, E>, Diagnostic> {
        self.arena.ok_or_else(|| {
            error(
                "recorded control operation has no actual invocation namespace",
                span,
            )
        })?;
        let before_action = self.execution.head.clone();
        let first = self.equations.len();
        let before_next_identity = self.next_identity;
        let before_next_scope = self.next_scope;
        let before_next_channel = self.next_channel;
        let result = match &operation {
            ControlTransition::BindInput {
                input_ordinal,
                sort,
                mode,
            } => ControlTransitionResult::Identity(self.bind_input(
                adapter,
                *input_ordinal,
                *sort,
                *mode,
                span,
            )?),
            ControlTransition::Access { input, exclusive } => {
                self.access(*input, *exclusive, span)?;
                ControlTransitionResult::Unit
            }
            ControlTransition::Refine { input, alternative } => {
                self.select_alternative(*input, *alternative, span)?;
                ControlTransitionResult::Unit
            }
            ControlTransition::Move { input } => {
                ControlTransitionResult::Identity(self.move_control(*input, span)?)
            }
            ControlTransition::Borrow { input, mode } => {
                ControlTransitionResult::Identity(self.borrow_control(*input, *mode, span)?)
            }
            ControlTransition::Discard { input } => {
                self.discard(*input, span)?;
                ControlTransitionResult::Unit
            }
            ControlTransition::ScopeEnter => ControlTransitionResult::Scope(self.new_scope(span)?),
            ControlTransition::ScopeExit { scope } => {
                self.close_scope(*scope, span)?;
                ControlTransitionResult::Unit
            }
            ControlTransition::RetireJob { input } => {
                self.retire_job(*input, span)?;
                ControlTransitionResult::Unit
            }
            ControlTransition::EnvelopeEqual { variable, expected } => {
                self.bind_conditional_envelope(*variable, *expected, span)?;
                ControlTransitionResult::Unit
            }
            ControlTransition::Spawn {
                scope,
                worker,
                slots,
            } => ControlTransitionResult::Identity(self.spawn(
                adapter,
                *scope,
                worker.clone(),
                slots.clone(),
                span,
            )?),
            ControlTransition::Join { input } => {
                ControlTransitionResult::Identity(self.join(adapter, *input, span)?)
            }
            ControlTransition::Unpack { input, alternative } => ControlTransitionResult::Unpacked(
                self.unpack(adapter, *input, *alternative, span)?,
            ),
            ControlTransition::ChannelNew { scope, payload } => {
                ControlTransitionResult::Identities(
                    self.channel_new(adapter, *scope, *payload, span)?,
                )
            }
            ControlTransition::Channel {
                input,
                operation,
                payload,
                message,
                alternative,
            } => ControlTransitionResult::Identities(self.channel(
                adapter,
                *input,
                *operation,
                *payload,
                message.clone(),
                *alternative,
                span,
            )?),
            ControlTransition::ImportResults { .. } => {
                return Err(error(
                    "original Outcome results need their nonclone selected-input capsule",
                    span,
                ));
            }
            ControlTransition::MaterializeDeclaredControl { .. } => {
                return Err(error(
                    "declared control materialization needs its genuine original Unpack receipt",
                    span,
                ));
            }
            ControlTransition::PrepareTaskPacket { .. }
            | ControlTransition::InstallTaskPacket { .. }
            | ControlTransition::RetainJoinedTaskPacket { .. } => {
                return Err(error(
                    "task packet custody needs its dedicated nonClone prepare/install receipt",
                    span,
                ));
            }
        };
        self.seal_transition(
            operation,
            first,
            before_action,
            before_next_identity,
            before_next_scope,
            before_next_channel,
            result,
            span,
        )
    }
    pub(crate) fn authenticates_recorded(
        &self,
        receipt: &ControlTransitionReceipt<S, W, D, E>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let fact = &receipt.0;
        let end = fact
            .first
            .checked_add(fact.equations.len())
            .ok_or_else(|| error("recorded control equation range overflow", span))?;
        if self.arena != Some(fact.arena)
            || self.equations.get(fact.first..end) != Some(fact.equations.as_slice())
            || !fact.action.follows(fact.before_action.as_ref())
            || self
                .execution
                .actions
                .get(fact.action.ordinal())
                .is_none_or(|action| !action.same_action(&fact.action))
            || self.next_identity < fact.after_next_identity
            || self.next_scope < fact.after_next_scope
            || self.next_channel < fact.after_next_channel
        {
            return Err(error(
                "recorded control transition is outside its exact actual namespace and equation history",
                span,
            ));
        }
        Ok(())
    }
}

/// Nonclone proof that one actual task packet replacement was prepared exactly once.
/// It binds the original holder/job route and exact before/after phase, never data roots.
#[derive(Debug)]
pub(crate) struct TaskPacketReceipt<S, W, D, E> {
    arena: u64,
    owner: InputCaptureOwner,
    before: PendingControlPack<S, W, D, E>,
    after: PendingControlPack<S, W, D, E>,
    issuer: Rc<()>,
    prepared: ControlTransitionReceipt<S, W, D, E>,
}
impl<S, W, D, E> TaskPacketReceipt<S, W, D, E> {
    pub(crate) fn owner(&self) -> InputCaptureOwner {
        self.owner
    }
    pub(crate) fn prepared(&self) -> &ControlTransitionReceipt<S, W, D, E> {
        &self.prepared
    }
}
impl<S, W, D, E> ControlFlowState<S, W, D, E>
where
    S: Copy + Eq,
    W: ControlWorker<S>,
    D: Clone + Eq,
    E: Copy + Eq,
{
    #[allow(clippy::too_many_arguments)]
    fn seal_transition(
        &mut self,
        operation: ControlTransition<S, W, D, E>,
        first: usize,
        before_action: Option<ControlActionSeal>,
        before_next_identity: u64,
        before_next_scope: u64,
        before_next_channel: u64,
        result: ControlTransitionResult<S, E>,
        span: Span,
    ) -> Result<ControlTransitionReceipt<S, W, D, E>, Diagnostic> {
        let arena = self.arena.ok_or_else(|| {
            error(
                "recorded control operation has no actual invocation namespace",
                span,
            )
        })?;
        let post_control = match (&operation, &result) {
            (ControlTransition::BindInput { .. }, ControlTransitionResult::Identity(input))
            | (ControlTransition::Refine { input, .. }, _) => {
                Some((*input, self.current_control_binding(*input, span)?.clone()))
            }
            _ => None,
        };
        let equations = self.equations.get(first..).ok_or_else(|| {
            error(
                "actual control operation rewound its own equation history",
                span,
            )
        })?;
        let mut recorded = Vec::new();
        recorded
            .try_reserve_exact(equations.len())
            .map_err(|_| error("actual control transition receipt reservation failed", span))?;
        recorded.extend_from_slice(equations);
        let action = self.execution.record_action(span)?;
        Ok(ControlTransitionReceipt(Rc::new(ControlTransitionFact {
            arena,
            first,
            operation,
            equations: recorded,
            result,
            before_action,
            action,
            post_control,
            before_next_identity,
            after_next_identity: self.next_identity,
            before_next_scope,
            after_next_scope: self.next_scope,
            before_next_channel,
            after_next_channel: self.next_channel,
        })))
    }

    /// Authenticate the current canonical Task holder or retained scope-owned job packet.
    fn task_packet_before(
        &mut self,
        adapter: &mut impl ControlSemantics<S, W>,
        owner: InputCaptureOwner,
        retained: Option<&PendingControlPack<S, W, D, E>>,
        span: Span,
    ) -> Result<PendingControlPack<S, W, D, E>, Diagnostic> {
        match (owner, retained) {
            (InputCaptureOwner::Live(input), None) => {
                self.access(input, true, span)?;
                let entry = self.entry(input, span)?;
                if entry.mode != ParameterMode::Take
                    || !matches!(
                        Self::checked_header(adapter, entry, span)?,
                        ControlHeader::Task { .. }
                    )
                {
                    return Err(error(
                        "task packet custody requires an exact Task-family control holder",
                        span,
                    ));
                }
                let ControlPacket::Task(pack) = &entry.packet else {
                    return Err(error(
                        "task packet custody lost its actual task packet",
                        span,
                    ));
                };
                Ok(pack.clone())
            }
            (InputCaptureOwner::Pending { job, scope }, Some(pack)) => {
                if self.pending_jobs.get(&job) != Some(&scope) || !self.scopes.contains(&scope) {
                    return Err(error(
                        "task packet custody changed its retained job or active scope",
                        span,
                    ));
                }
                let expected = self
                    .equations
                    .iter()
                    .find_map(|equation| match equation {
                        ControlEquation::Spawn { output, pack, .. } if *output == job => {
                            Some(pack.worker())
                        }
                        _ => None,
                    })
                    .ok_or_else(|| {
                        error("retained task packet has no original admitted worker", span)
                    })?;
                adapter.equate_worker(pack.worker(), expected, span)?;
                self.check_retained_task_phase(owner, pack, span)?;
                Ok(pack.clone())
            }
            _ => Err(error(
                "task packet custody route differs from its actual holder",
                span,
            )),
        }
    }

    /// Consume the genuine live TaskError outputs once and prepare the completed packet phase.
    pub(crate) fn prepare_task_completion(
        &mut self,
        adapter: &mut impl ControlSemantics<S, W>,
        owner: InputCaptureOwner,
        retained: Option<&PendingControlPack<S, W, D, E>>,
        results: Vec<D>,
        controls: Vec<(usize, ControlIdentity)>,
        span: Span,
    ) -> Result<TaskPacketReceipt<S, W, D, E>, Diagnostic> {
        self.prepare_task_packet(adapter, owner, retained, Some((results, controls)), span)
    }

    pub(crate) fn prepare_task_retirement(
        &mut self,
        adapter: &mut impl ControlSemantics<S, W>,
        owner: InputCaptureOwner,
        retained: Option<&PendingControlPack<S, W, D, E>>,
        span: Span,
    ) -> Result<TaskPacketReceipt<S, W, D, E>, Diagnostic> {
        self.prepare_task_packet(adapter, owner, retained, None, span)
    }

    fn prepare_task_packet(
        &mut self,
        adapter: &mut impl ControlSemantics<S, W>,
        owner: InputCaptureOwner,
        retained: Option<&PendingControlPack<S, W, D, E>>,
        completion: Option<TaskPacketCompletion<D>>,
        span: Span,
    ) -> Result<TaskPacketReceipt<S, W, D, E>, Diagnostic> {
        let arena = self.arena.ok_or_else(|| {
            error(
                "task packet custody has no actual invocation namespace",
                span,
            )
        })?;
        if self.prepared_task_packets.contains(&owner) {
            return Err(error(
                "task packet custody already has an uninstalled prepared phase",
                span,
            ));
        }
        let before = self.task_packet_before(adapter, owner, retained, span)?;
        let worker = before.worker().clone();
        Self::worker_shape(&worker, span)?;
        let extracted = self.extracted_task_packet(owner, &before, span)?;
        self.equations
            .try_reserve(1)
            .map_err(|_| error("task packet equation reservation failed", span))?;
        self.execution
            .actions
            .try_reserve(2)
            .map_err(|_| error("task packet action reservation failed", span))?;
        let before_action = self.execution.head.clone();
        let first = self.equations.len();
        let (before_next_identity, before_next_scope, before_next_channel) =
            (self.next_identity, self.next_scope, self.next_channel);
        let retire = completion.is_none();
        let operation = ControlTransition::PrepareTaskPacket {
            owner,
            retire,
            results: completion
                .as_ref()
                .map_or_else(Vec::new, |(results, _)| results.clone()),
            controls: completion
                .as_ref()
                .map_or_else(Vec::new, |(_, controls)| controls.clone()),
        };
        let after = match completion {
            None => {
                if before.is_conditional()
                    || !extracted && matches!(before, PendingControlPack::Retired { .. })
                {
                    return Err(error(
                        "task packet retirement requires a launch, inherited, or completed packet",
                        span,
                    ));
                }
                PendingControlPack::Retired { worker }
            }
            Some((results, controls)) => {
                if !extracted
                    && !matches!(
                        before,
                        PendingControlPack::Captured { .. } | PendingControlPack::Input { .. }
                    )
                {
                    return Err(error(
                        "completed task packet requires an unfinished launch or inherited packet",
                        span,
                    ));
                }
                if results.len() != worker.outputs().len() {
                    return Err(error(
                        "completed task packet omits its entire ordered result pack",
                        span,
                    ));
                }
                let mut previous = None;
                for (ordinal, identity) in &controls {
                    if *ordinal >= worker.outputs().len()
                        || previous.is_some_and(|previous| previous >= *ordinal)
                    {
                        return Err(error(
                            "completed task control results must be unique and strictly ordered",
                            span,
                        ));
                    }
                    previous = Some(*ordinal);
                    if controls
                        .iter()
                        .filter(|(_, other)| other == identity)
                        .count()
                        != 1
                    {
                        return Err(error(
                            "completed task control result identity is repeated",
                            span,
                        ));
                    }
                    if worker.relations()[*ordinal].is_some()
                        || !self.execution.bindings.contains_key(identity)
                    {
                        return Err(error(
                            "completed task control result lost its exact actual custody",
                            span,
                        ));
                    }
                    let entry = self.entry(*identity, span)?;
                    if entry.mode != ParameterMode::Take
                        || entry.envelope != ControlEnvelope::ScopeFree
                        || !matches!(entry.packet, ControlPacket::Error)
                        || Self::checked_header(adapter, entry, span)? != ControlHeader::TaskError
                        || self.parents.values().any(|(parent, _)| parent == identity)
                    {
                        return Err(error(
                            "worker result cannot retain a scoped CPU control",
                            span,
                        ));
                    }
                    adapter.equate(entry.sort, worker.outputs()[*ordinal], span)?;
                }
                for (ordinal, sort) in worker.outputs().iter().enumerate() {
                    let supplied = controls.iter().any(|(output, _)| *output == ordinal);
                    if worker.relations()[ordinal].is_some() {
                        continue;
                    }
                    if adapter.header(*sort, span)?.is_some() != supplied {
                        return Err(error(
                            "completed task packet differs from the worker's ordered control results",
                            span,
                        ));
                    }
                }
                let mut saved = Vec::new();
                saved
                    .try_reserve_exact(controls.len())
                    .map_err(|_| error("task packet control custody reservation failed", span))?;
                for (ordinal, identity) in controls {
                    saved.push((ordinal, identity, self.consume(identity, span)?));
                }
                PendingControlPack::Completed {
                    worker,
                    results,
                    controls: saved,
                }
            }
        };
        let issuer = Rc::new(());
        self.prepared_task_packets.insert(owner);
        self.execution.packet_issuers.insert(owner, issuer.clone());
        let prepared = self.seal_transition(
            operation,
            first,
            before_action,
            before_next_identity,
            before_next_scope,
            before_next_channel,
            ControlTransitionResult::Unit,
            span,
        )?;
        Ok(TaskPacketReceipt {
            arena,
            owner,
            before,
            after,
            issuer,
            prepared,
        })
    }

    fn authenticate_task_packet(
        &self,
        receipt: &TaskPacketReceipt<S, W, D, E>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.arena != Some(receipt.arena)
            || !self.prepared_task_packets.contains(&receipt.owner)
            || self
                .execution
                .packet_issuers
                .get(&receipt.owner)
                .is_none_or(|issuer| !Rc::ptr_eq(issuer, &receipt.issuer))
            || self.equations.len() >= 1_000_000
        {
            return Err(error(
                "task packet receipt does not own this actual prepared phase",
                span,
            ));
        }
        self.authenticates_recorded(&receipt.prepared, span)
    }

    fn validate_live_extraction(
        &self,
        input: ControlIdentity,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let owner = InputCaptureOwner::Live(input);
        if !self.extracted_task_packets.contains_key(&owner) {
            return Ok(());
        }
        let ControlPacket::Task(pack) = &self.entry(input, span)?.packet else {
            return Err(error(
                "extracted task holder lost its original packet phase",
                span,
            ));
        };
        if !self.extracted_task_packet(owner, pack, span)? {
            return Err(error(
                "extracted task holder lost its original import custody",
                span,
            ));
        }
        Ok(())
    }

    /// A retired old pack is revivable only from its genuine, still-unconsumed capture import.
    fn extracted_task_packet(
        &self,
        owner: InputCaptureOwner,
        before: &PendingControlPack<S, W, D, E>,
        span: Span,
    ) -> Result<bool, Diagnostic> {
        let PendingControlPack::Retired { worker } = before else {
            return Ok(false);
        };
        let Some((original, equation)) = self.extracted_task_packets.get(&owner) else {
            return Ok(false);
        };
        if let InputCaptureOwner::Live(input) = owner {
            let expected = self
                .execution
                .extracted_versions
                .get(&owner)
                .ok_or_else(|| {
                    error("extracted task packet lost its actual holder version", span)
                })?;
            if !expected.same_current(self.current_control_binding(input, span)?) {
                return Err(error(
                    "extracted task packet holder changed after its original capture import",
                    span,
                ));
            }
        }
        match self.equations.get(*equation) {
            Some(ControlEquation::ImportCaptures {
                owner: imported,
                worker: expected,
                ..
            }) if imported == original && expected == worker => Ok(true),
            _ => Err(error(
                "extracted task packet lost its exact original capture import",
                span,
            )),
        }
    }

    fn reserve_task_packet_install(&mut self, span: Span) -> Result<(), Diagnostic> {
        self.equations
            .try_reserve(1)
            .map_err(|_| error("task packet equation reservation failed", span))?;
        self.execution
            .actions
            .try_reserve(1)
            .map_err(|_| error("task packet action reservation failed", span))
    }

    fn finish_task_packet(
        &mut self,
        receipt: TaskPacketReceipt<S, W, D, E>,
        first: usize,
        before_action: Option<ControlActionSeal>,
        counters: (u64, u64, u64),
        span: Span,
    ) -> Result<ControlTransitionReceipt<S, W, D, E>, Diagnostic> {
        let TaskPacketReceipt {
            owner,
            before,
            after,
            ..
        } = receipt;
        self.equations.push(ControlEquation::TaskPacket {
            owner,
            before,
            after,
        });
        self.prepared_task_packets.remove(&owner);
        self.extracted_task_packets.remove(&owner);
        self.execution.packet_issuers.remove(&owner);
        self.execution.extracted_versions.remove(&owner);
        self.seal_transition(
            ControlTransition::InstallTaskPacket { owner },
            first,
            before_action,
            counters.0,
            counters.1,
            counters.2,
            ControlTransitionResult::Unit,
            span,
        )
    }

    pub(crate) fn install_live_task_packet(
        &mut self,
        receipt: TaskPacketReceipt<S, W, D, E>,
        span: Span,
    ) -> Result<ControlTransitionReceipt<S, W, D, E>, Diagnostic> {
        let InputCaptureOwner::Live(input) = receipt.owner else {
            return Err(error(
                "live task packet installation received a retained-job receipt",
                span,
            ));
        };
        self.authenticate_task_packet(&receipt, span)?;
        self.reserve_task_packet_install(span)?;
        if !matches!(&self.entry(input, span)?.packet, ControlPacket::Task(pack) if *pack == receipt.before)
        {
            return Err(error(
                "task packet holder changed after its prepared phase",
                span,
            ));
        }
        let before_action = self.execution.head.clone();
        let first = self.equations.len();
        let counters = (self.next_identity, self.next_scope, self.next_channel);
        self.live
            .get_mut(&input)
            .ok_or_else(|| error("task packet holder disappeared before installation", span))?
            .packet = ControlPacket::Task(receipt.after.clone());
        self.execution.refine(input, true, false, span)?;
        self.finish_task_packet(receipt, first, before_action, counters, span)
    }

    pub(crate) fn install_pending_task_packet(
        &mut self,
        receipt: TaskPacketReceipt<S, W, D, E>,
        retained: &mut PendingControlPack<S, W, D, E>,
        span: Span,
    ) -> Result<ControlTransitionReceipt<S, W, D, E>, Diagnostic> {
        let InputCaptureOwner::Pending { job, scope } = receipt.owner else {
            return Err(error(
                "retained task packet installation received a live-holder receipt",
                span,
            ));
        };
        self.authenticate_task_packet(&receipt, span)?;
        self.reserve_task_packet_install(span)?;
        if self.pending_jobs.get(&job) != Some(&scope)
            || !self.scopes.contains(&scope)
            || *retained != receipt.before
        {
            return Err(error(
                "retained task packet changed after its prepared phase",
                span,
            ));
        }
        let before_action = self.execution.head.clone();
        let first = self.equations.len();
        let counters = (self.next_identity, self.next_scope, self.next_channel);
        *retained = receipt.after.clone();
        self.finish_task_packet(receipt, first, before_action, counters, span)
    }

    fn check_retained_task_phase(
        &self,
        owner: InputCaptureOwner,
        retained: &PendingControlPack<S, W, D, E>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if let Some(actual) = self
            .equations
            .iter()
            .rev()
            .find_map(|equation| match equation {
                ControlEquation::TaskPacket {
                    owner: actual,
                    after,
                    ..
                } if *actual == owner => Some(after),
                _ => None,
            })
            && actual != retained
        {
            return Err(error(
                "retained task packet differs from its current canonical custody phase",
                span,
            ));
        }
        Ok(())
    }

    /// Trace genuine chronological affine edges once, never a sort-only job guess.
    fn admitted_task_origin(&self, mut identity: ControlIdentity) -> Option<ControlIdentity> {
        for equation in self.equations.iter().rev() {
            match equation {
                ControlEquation::Move { input, output } | ControlEquation::Borrow { input, output, .. }
                | ControlEquation::Join { input, output, .. } if *output == identity => identity = *input,
                ControlEquation::Unpack { input, results, .. } if results.iter().any(|result|
                    matches!(result, JointControlResult::Control { identity: output, .. } if *output == identity)) => {
                    identity = *input;
                }
                ControlEquation::Spawn { output, .. } if *output == identity => return Some(*output),
                _ => {}
            }
        }
        None
    }

    /// Retain the exact joined O in its original scope-owned job slot.
    /// No output identity is consumed again and no expected result pack is accepted.
    pub(crate) fn retain_joined_task_packet(
        &mut self,
        job: ControlIdentity,
        scope: ControlScope,
        joined_output: ControlIdentity,
        retained: &mut PendingControlPack<S, W, D, E>,
        span: Span,
    ) -> Result<ControlTransitionReceipt<S, W, D, E>, Diagnostic> {
        let owner = InputCaptureOwner::Pending { job, scope };
        if self.pending_jobs.get(&job) != Some(&scope)
            || !self.scopes.contains(&scope)
            || self.prepared_task_packets.contains(&owner)
        {
            return Err(error(
                "joined task packet changed its original retained job or active scope",
                span,
            ));
        }
        self.check_retained_task_phase(owner, retained, span)?;
        let joined = self.entry(joined_output, span)?;
        let ControlPacket::Task(pack @ PendingControlPack::Completed { .. }) = &joined.packet
        else {
            return Err(error(
                "joined task packet does not contain a completed actual result",
                span,
            ));
        };
        if joined.mode != ParameterMode::Take
            || self.resolved_envelope(joined.envelope) != (ControlEnvelope::Fresh { scope })
            || pack.worker() != retained.worker()
            || self.admitted_task_origin(joined_output) != Some(job)
        {
            return Err(error(
                "joined task packet differs from its genuine admitted job custody",
                span,
            ));
        }
        let recorded = self
            .equations
            .iter()
            .rev()
            .find_map(|equation| match equation {
                ControlEquation::Join {
                    output,
                    pack,
                    envelope,
                    ..
                } if *output == joined_output => Some((pack, envelope)),
                _ => None,
            })
            .ok_or_else(|| {
                error(
                    "joined task packet has no actual canonical Join execution",
                    span,
                )
            })?;
        if recorded.0 != pack || *recorded.1 != joined.envelope {
            return Err(error(
                "joined task packet changed after its actual canonical Join",
                span,
            ));
        }
        if matches!(retained, PendingControlPack::Retired { .. })
            && !self.extracted_task_packet(owner, retained, span)?
        {
            return Err(error(
                "fully retired scope-owned packet cannot regain a joined result",
                span,
            ));
        }
        if retained.is_conditional()
            || matches!(retained, PendingControlPack::Completed { .. }) && *retained != *pack
        {
            return Err(error(
                "joined task packet conflicts with its retained terminal phase",
                span,
            ));
        }
        let after = pack.clone();
        let before = retained.clone();
        self.reserve_task_packet_install(span)?;
        let first = self.equations.len();
        let before_action = self.execution.head.clone();
        let counters = (self.next_identity, self.next_scope, self.next_channel);
        *retained = after.clone();
        self.equations.push(ControlEquation::TaskPacket {
            owner,
            before,
            after,
        });
        self.extracted_task_packets.remove(&owner);
        self.execution.extracted_versions.remove(&owner);
        self.seal_transition(
            ControlTransition::RetainJoinedTaskPacket {
                job,
                scope,
                joined_output,
            },
            first,
            before_action,
            counters.0,
            counters.1,
            counters.2,
            ControlTransitionResult::Unit,
            span,
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ControlMapSite {
    DataInput(usize),
    Equation(usize),
    Live(ControlIdentity),
    Saved(ControlIdentity),
    Slot(usize),
    Result(usize),
    Entry,
    Payload,
    PacketBefore,
    PacketAfter,
    Operation,
    TransitionResult,
}

fn at_control_site<S, W, D, E, M: ControlGraphMap<S, W, D, E>, T>(
    map: &mut M,
    site: ControlMapSite,
    action: impl FnOnce(&mut M) -> Result<T, Diagnostic>,
) -> Result<T, Diagnostic> {
    map.push_site(site)?;
    let result = action(map);
    let end = map.pop_site();
    match (result, end) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), _) | (_, Err(error)) => Err(error),
    }
}

pub(crate) trait ControlGraphMap<S, W, D, E> {
    type Sort;
    type Worker;
    type Data;
    type Envelope;
    fn debit(&mut self, work: usize) -> Result<(), Diagnostic>;
    fn push_site(&mut self, site: ControlMapSite) -> Result<(), Diagnostic>;
    fn pop_site(&mut self) -> Result<(), Diagnostic>;
    fn sort(&mut self, value: &S) -> Result<Self::Sort, Diagnostic>;
    fn sort_from_data(&mut self, value: &S, _data: &D) -> Result<Self::Sort, Diagnostic> {
        self.sort(value)
    }
    fn worker(&mut self, value: &W) -> Result<Self::Worker, Diagnostic>;
    fn data(&mut self, value: &D) -> Result<Self::Data, Diagnostic>;
    fn envelope(&mut self, value: &E) -> Result<Self::Envelope, Diagnostic>;
    fn identity(&mut self, value: ControlIdentity) -> Result<ControlIdentity, Diagnostic>;
    fn scope(&mut self, value: ControlScope) -> Result<ControlScope, Diagnostic>;
    fn channel(
        &mut self,
        value: ControlChannelIdentity,
    ) -> Result<ControlChannelIdentity, Diagnostic>;
    fn local_capture(
        &mut self,
        value: &LocalCaptureIdentity,
    ) -> Result<LocalCaptureIdentity, Diagnostic>;
}

type MappedEntry<S, W, D, E, M> = ControlEntry<
    <M as ControlGraphMap<S, W, D, E>>::Sort,
    <M as ControlGraphMap<S, W, D, E>>::Worker,
    <M as ControlGraphMap<S, W, D, E>>::Data,
    <M as ControlGraphMap<S, W, D, E>>::Envelope,
>;
type MappedPack<S, W, D, E, M> = PendingControlPack<
    <M as ControlGraphMap<S, W, D, E>>::Sort,
    <M as ControlGraphMap<S, W, D, E>>::Worker,
    <M as ControlGraphMap<S, W, D, E>>::Data,
    <M as ControlGraphMap<S, W, D, E>>::Envelope,
>;
type MappedPacket<S, W, D, E, M> = ControlPacket<
    <M as ControlGraphMap<S, W, D, E>>::Sort,
    <M as ControlGraphMap<S, W, D, E>>::Worker,
    <M as ControlGraphMap<S, W, D, E>>::Data,
    <M as ControlGraphMap<S, W, D, E>>::Envelope,
>;
type MappedEquation<S, W, D, E, M> = ControlEquation<
    <M as ControlGraphMap<S, W, D, E>>::Sort,
    <M as ControlGraphMap<S, W, D, E>>::Worker,
    <M as ControlGraphMap<S, W, D, E>>::Data,
    <M as ControlGraphMap<S, W, D, E>>::Envelope,
>;
type MappedSlot<S, W, D, E, M> = ControlSlot<
    <M as ControlGraphMap<S, W, D, E>>::Sort,
    <M as ControlGraphMap<S, W, D, E>>::Data,
    <M as ControlGraphMap<S, W, D, E>>::Envelope,
>;
type MappedTransition<S, W, D, E, M> = ControlTransition<
    <M as ControlGraphMap<S, W, D, E>>::Sort,
    <M as ControlGraphMap<S, W, D, E>>::Worker,
    <M as ControlGraphMap<S, W, D, E>>::Data,
    <M as ControlGraphMap<S, W, D, E>>::Envelope,
>;

fn map_control_vec<A, B>(
    values: &[A],
    mut map: impl FnMut(&A) -> Result<B, Diagnostic>,
) -> Result<Vec<B>, Diagnostic> {
    let mut output = Vec::new();
    output
        .try_reserve_exact(values.len())
        .map_err(|_| error("portable control graph reservation failed", Span::default()))?;
    for value in values {
        output.push(map(value)?);
    }
    Ok(output)
}

fn map_control_envelope<S, W, D, E, M: ControlGraphMap<S, W, D, E>>(
    value: &ControlEnvelope<E>,
    map: &mut M,
) -> Result<ControlEnvelope<M::Envelope>, Diagnostic> {
    map.debit(1)?;
    Ok(match value {
        ControlEnvelope::Input { input_ordinal } => ControlEnvelope::Input {
            input_ordinal: *input_ordinal,
        },
        ControlEnvelope::Fresh { scope } => ControlEnvelope::Fresh {
            scope: map.scope(*scope)?,
        },
        ControlEnvelope::ScopeFree => ControlEnvelope::ScopeFree,
        ControlEnvelope::Conditional(value) => ControlEnvelope::Conditional(map.envelope(value)?),
    })
}
fn map_control_origin<S, W, D, E, M: ControlGraphMap<S, W, D, E>>(
    value: &CaptureOrigin<E>,
    map: &mut M,
) -> Result<CaptureOrigin<M::Envelope>, Diagnostic> {
    map.debit(1)?;
    Ok(match value {
        CaptureOrigin::DataInput {
            input_ordinal,
            path,
            ..
        } => {
            map.debit(path.len())?;
            CaptureOrigin::DataInput {
                input_ordinal: *input_ordinal,
                path: path.clone(),
                #[cfg(not(test))]
                envelope: std::marker::PhantomData,
            }
        }
        CaptureOrigin::EnvelopeData {
            input_ordinal,
            control_path,
            slot,
            projection,
            born_in,
        } => {
            map.debit(control_path.len().saturating_add(projection.len()))?;
            CaptureOrigin::EnvelopeData {
                input_ordinal: *input_ordinal,
                control_path: control_path.clone(),
                slot: *slot,
                projection: projection.clone(),
                born_in: born_in.map(|scope| map.scope(scope)).transpose()?,
            }
        }
        #[cfg(test)]
        CaptureOrigin::DeclarationData {
            envelope,
            control_path,
            slot,
            projection,
        } => {
            map.debit(control_path.len().saturating_add(projection.len()))?;
            CaptureOrigin::DeclarationData {
                envelope: map.envelope(envelope)?,
                control_path: control_path.clone(),
                slot: *slot,
                projection: projection.clone(),
            }
        }
        CaptureOrigin::LocalData { identity, born_in } => CaptureOrigin::LocalData {
            identity: map.local_capture(identity)?,
            born_in: born_in.map(|scope| map.scope(scope)).transpose()?,
        },
        CaptureOrigin::Control { identity } => CaptureOrigin::Control {
            identity: map.identity(*identity)?,
        },
    })
}
fn map_control_path(path: &Option<EnvelopePath>) -> Option<EnvelopePath> {
    path.clone()
}

pub(crate) fn try_map_control_pack<S, W, D, E, M: ControlGraphMap<S, W, D, E>>(
    value: &PendingControlPack<S, W, D, E>,
    map: &mut M,
    depth: usize,
) -> Result<MappedPack<S, W, D, E, M>, Diagnostic> {
    if depth >= 256 {
        return Err(error(
            "portable whole control packet nesting exhausted",
            Span::default(),
        ));
    }
    map.debit(1)?;
    Ok(match value {
        PendingControlPack::Input {
            input_ordinal,
            control_path,
            worker,
        } => {
            map.debit(control_path.len())?;
            PendingControlPack::Input {
                input_ordinal: *input_ordinal,
                control_path: control_path.clone(),
                worker: map.worker(worker)?,
            }
        }
        #[cfg(test)]
        PendingControlPack::Conditional {
            worker,
            envelope,
            control_path,
        } => {
            map.debit(control_path.len())?;
            PendingControlPack::Conditional {
                worker: map.worker(worker)?,
                envelope: map.envelope(envelope)?,
                control_path: control_path.clone(),
            }
        }
        PendingControlPack::Captured {
            worker,
            slots,
            controls,
        } => PendingControlPack::Captured {
            worker: map.worker(worker)?,
            slots: map_control_vec(slots, |slot| try_map_control_slot(slot, map))?,
            controls: map_control_vec(controls, |(identity, entry)| {
                Ok((
                    map.identity(*identity)?,
                    at_control_site(map, ControlMapSite::Saved(*identity), |map| {
                        try_map_control_entry(entry, map, depth + 1)
                    })?,
                ))
            })?,
        },
        PendingControlPack::Completed {
            worker,
            results,
            controls,
        } => PendingControlPack::Completed {
            worker: map.worker(worker)?,
            results: map_control_vec(results, |data| map.data(data))?,
            controls: map_control_vec(controls, |(ordinal, identity, entry)| {
                Ok((
                    *ordinal,
                    map.identity(*identity)?,
                    at_control_site(map, ControlMapSite::Saved(*identity), |map| {
                        try_map_control_entry(entry, map, depth + 1)
                    })?,
                ))
            })?,
        },
        PendingControlPack::Retired { worker } => PendingControlPack::Retired {
            worker: map.worker(worker)?,
        },
    })
}
pub(crate) fn try_map_control_packet<S, W, D, E, M: ControlGraphMap<S, W, D, E>>(
    value: &ControlPacket<S, W, D, E>,
    map: &mut M,
    depth: usize,
) -> Result<MappedPacket<S, W, D, E, M>, Diagnostic> {
    map.debit(1)?;
    Ok(match value {
        ControlPacket::Task(pack) => ControlPacket::Task(try_map_control_pack(pack, map, depth)?),
        ControlPacket::Endpoint { payload, channel } => ControlPacket::Endpoint {
            payload: at_control_site(map, ControlMapSite::Payload, |map| map.sort(payload))?,
            channel: map.channel(*channel)?,
        },
        ControlPacket::Send {
            payload,
            channel,
            message,
        } => ControlPacket::Send {
            payload: at_control_site(map, ControlMapSite::Payload, |map| map.sort(payload))?,
            channel: map.channel(*channel)?,
            message: map_control_origin(message, map)?,
        },
        ControlPacket::Receive { payload, channel } => ControlPacket::Receive {
            payload: at_control_site(map, ControlMapSite::Payload, |map| map.sort(payload))?,
            channel: map.channel(*channel)?,
        },
        ControlPacket::Error => ControlPacket::Error,
    })
}
pub(crate) fn try_map_control_entry<S, W, D, E, M: ControlGraphMap<S, W, D, E>>(
    value: &ControlEntry<S, W, D, E>,
    map: &mut M,
    depth: usize,
) -> Result<MappedEntry<S, W, D, E, M>, Diagnostic> {
    map.debit(
        7usize.saturating_add(
            value
                .path
                .as_ref()
                .map_or(0, |path| path.control_path.len()),
        ),
    )?;
    Ok(ControlEntry {
        sort: at_control_site(map, ControlMapSite::Entry, |map| map.sort(&value.sort))?,
        envelope: map_control_envelope(&value.envelope, map)?,
        mode: value.mode,
        packet: try_map_control_packet(&value.packet, map, depth)?,
        alternative: value.alternative,
        path: map_control_path(&value.path),
    })
}
fn map_control_result<S, W, D, E, M: ControlGraphMap<S, W, D, E>>(
    value: &JointControlResult<S, E>,
    map: &mut M,
) -> Result<JointControlResult<M::Sort, M::Envelope>, Diagnostic> {
    map.debit(1)?;
    Ok(match value {
        JointControlResult::Data {
            output_ordinal,
            sort,
        } => JointControlResult::Data {
            output_ordinal: *output_ordinal,
            sort: at_control_site(map, ControlMapSite::Result(*output_ordinal), |map| {
                map.sort(sort)
            })?,
        },
        JointControlResult::Borrowed {
            output_ordinal,
            sort,
            envelope,
            capture_input_ordinal,
            control_path,
            path,
            mode,
        } => {
            map.debit(control_path.len().saturating_add(path.len()))?;
            JointControlResult::Borrowed {
                output_ordinal: *output_ordinal,
                sort: at_control_site(map, ControlMapSite::Result(*output_ordinal), |map| {
                    map.sort(sort)
                })?,
                envelope: map_control_envelope(envelope, map)?,
                capture_input_ordinal: *capture_input_ordinal,
                control_path: control_path.clone(),
                path: path.clone(),
                mode: *mode,
            }
        }
        JointControlResult::Control {
            output_ordinal,
            identity,
        } => JointControlResult::Control {
            output_ordinal: *output_ordinal,
            identity: map.identity(*identity)?,
        },
        JointControlResult::Recovered {
            input_ordinal,
            sort,
            origin,
        } => JointControlResult::Recovered {
            input_ordinal: *input_ordinal,
            sort: at_control_site(map, ControlMapSite::Slot(*input_ordinal), |map| {
                map.sort(sort)
            })?,
            origin: map_control_origin(origin, map)?,
        },
        #[cfg(test)]
        JointControlResult::DeclaredControl {
            input_ordinal,
            sort,
            envelope,
            control_path,
        } => {
            map.debit(control_path.len())?;
            JointControlResult::DeclaredControl {
                input_ordinal: *input_ordinal,
                sort: at_control_site(map, ControlMapSite::Slot(*input_ordinal), |map| {
                    map.sort(sort)
                })?,
                envelope: map.envelope(envelope)?,
                control_path: control_path.clone(),
            }
        }
    })
}
fn map_control_equation<S, W, D, E, M: ControlGraphMap<S, W, D, E>>(
    value: &ControlEquation<S, W, D, E>,
    map: &mut M,
) -> Result<MappedEquation<S, W, D, E, M>, Diagnostic> {
    map.debit(1)?;
    Ok(match value {
        ControlEquation::ScopeEnter { scope, parent } => ControlEquation::ScopeEnter {
            scope: map.scope(*scope)?,
            parent: parent.map(|scope| map.scope(scope)).transpose()?,
        },
        ControlEquation::ScopeExit { scope } => ControlEquation::ScopeExit {
            scope: map.scope(*scope)?,
        },
        ControlEquation::EnvelopeEqual { variable, envelope } => ControlEquation::EnvelopeEqual {
            variable: map.envelope(variable)?,
            envelope: map_control_envelope(envelope, map)?,
        },
        ControlEquation::RetireJob { input, scope } => ControlEquation::RetireJob {
            input: map.identity(*input)?,
            scope: map.scope(*scope)?,
        },
        ControlEquation::Input {
            input_ordinal,
            identity,
        } => ControlEquation::Input {
            input_ordinal: *input_ordinal,
            identity: map.identity(*identity)?,
        },
        ControlEquation::Move { input, output } => ControlEquation::Move {
            input: map.identity(*input)?,
            output: map.identity(*output)?,
        },
        ControlEquation::Borrow {
            input,
            output,
            mode,
        } => ControlEquation::Borrow {
            input: map.identity(*input)?,
            output: map.identity(*output)?,
            mode: *mode,
        },
        ControlEquation::Spawn {
            output,
            envelope,
            pack,
        } => ControlEquation::Spawn {
            output: map.identity(*output)?,
            envelope: map_control_envelope(envelope, map)?,
            pack: try_map_control_pack(pack, map, 0)?,
        },
        ControlEquation::Join {
            input,
            output,
            envelope,
            pack,
        } => ControlEquation::Join {
            input: map.identity(*input)?,
            output: map.identity(*output)?,
            envelope: map_control_envelope(envelope, map)?,
            pack: try_map_control_pack(pack, map, 0)?,
        },
        ControlEquation::ImportCaptures {
            owner,
            input_ordinal,
            control_path,
            worker,
            envelope,
            results,
        } => {
            map.debit(control_path.len())?;
            ControlEquation::ImportCaptures {
                owner: match owner {
                    InputCaptureOwner::Live(identity) => {
                        InputCaptureOwner::Live(map.identity(*identity)?)
                    }
                    InputCaptureOwner::Pending { job, scope } => InputCaptureOwner::Pending {
                        job: map.identity(*job)?,
                        scope: map.scope(*scope)?,
                    },
                },
                input_ordinal: *input_ordinal,
                control_path: control_path.clone(),
                worker: map.worker(worker)?,
                envelope: map_control_envelope(envelope, map)?,
                results: map_control_vec(results, |value| map_control_result(value, map))?,
            }
        }
        #[cfg(test)]
        ControlEquation::ImportResults {
            input,
            original_input,
            input_ordinal,
            worker,
            ports,
        } => ControlEquation::ImportResults {
            input: map.identity(*input)?,
            original_input: map.identity(*original_input)?,
            input_ordinal: *input_ordinal,
            worker: map.worker(worker)?,
            ports: map_control_vec(ports, |port| {
                map.debit(port.count_tokens())?;
                Ok(OriginalInputResultPort {
                    output_ordinal: port.output_ordinal,
                    sort: at_control_site(
                        map,
                        ControlMapSite::Result(port.output_ordinal),
                        |map| map.sort(&port.sort),
                    )?,
                    relation: port.relation.clone(),
                })
            })?
            .into(),
        },
        #[cfg(test)]
        ControlEquation::MaterializeDeclaredControl {
            unpack_equation,
            result_index,
            output,
            entry,
        } => ControlEquation::MaterializeDeclaredControl {
            unpack_equation: *unpack_equation,
            result_index: *result_index,
            output: map.identity(*output)?,
            entry: at_control_site(map, ControlMapSite::Live(*output), |map| {
                try_map_control_entry(entry, map, 0)
            })?,
        },
        ControlEquation::TaskPacket {
            owner,
            before,
            after,
        } => ControlEquation::TaskPacket {
            owner: match owner {
                InputCaptureOwner::Live(identity) => {
                    InputCaptureOwner::Live(map.identity(*identity)?)
                }
                InputCaptureOwner::Pending { job, scope } => InputCaptureOwner::Pending {
                    job: map.identity(*job)?,
                    scope: map.scope(*scope)?,
                },
            },
            before: at_control_site(map, ControlMapSite::PacketBefore, |map| {
                try_map_control_pack(before, map, 0)
            })?,
            after: at_control_site(map, ControlMapSite::PacketAfter, |map| {
                try_map_control_pack(after, map, 0)
            })?,
        },
        ControlEquation::Unpack {
            input,
            envelope,
            alternative,
            results,
        } => ControlEquation::Unpack {
            input: map.identity(*input)?,
            envelope: map_control_envelope(envelope, map)?,
            alternative: *alternative,
            results: map_control_vec(results, |value| map_control_result(value, map))?,
        },
        ControlEquation::Drop {
            input,
            envelope,
            packet,
        } => ControlEquation::Drop {
            input: map.identity(*input)?,
            envelope: map_control_envelope(envelope, map)?,
            packet: try_map_control_packet(packet, map, 0)?,
        },
        ControlEquation::Channel {
            input,
            operation,
            outputs,
            envelope,
        } => ControlEquation::Channel {
            input: input.map(|identity| map.identity(identity)).transpose()?,
            operation: *operation,
            outputs: map_control_vec(outputs, |(identity, entry)| {
                Ok((
                    map.identity(*identity)?,
                    at_control_site(map, ControlMapSite::Live(*identity), |map| {
                        try_map_control_entry(entry, map, 0)
                    })?,
                ))
            })?,
            envelope: map_control_envelope(envelope, map)?,
        },
    })
}

fn map_control_packet_owner<S, W, D, E, M: ControlGraphMap<S, W, D, E>>(
    owner: InputCaptureOwner,
    map: &mut M,
) -> Result<InputCaptureOwner, Diagnostic> {
    Ok(match owner {
        InputCaptureOwner::Live(identity) => InputCaptureOwner::Live(map.identity(identity)?),
        InputCaptureOwner::Pending { job, scope } => InputCaptureOwner::Pending {
            job: map.identity(job)?,
            scope: map.scope(scope)?,
        },
    })
}

fn try_map_control_slot<S, W, D, E, M: ControlGraphMap<S, W, D, E>>(
    slot: &ControlSlot<S, D, E>,
    map: &mut M,
) -> Result<MappedSlot<S, W, D, E, M>, Diagnostic> {
    map.debit(1)?;
    Ok(ControlSlot {
        input_ordinal: slot.input_ordinal,
        sort: at_control_site(map, ControlMapSite::Slot(slot.input_ordinal), |map| {
            map.sort_from_data(&slot.sort, &slot.value)
        })?,
        mode: slot.mode,
        origin: map_control_origin(&slot.origin, map)?,
        ancestors: map_control_vec(&slot.ancestors, |origin| map_control_origin(origin, map))?,
        value: map.data(&slot.value)?,
        guard: slot.guard.as_ref().map(|data| map.data(data)).transpose()?,
    })
}

impl<S, W, D, E> ControlTransition<S, W, D, E> {
    pub(crate) fn try_map<M: ControlGraphMap<S, W, D, E>>(
        &self,
        map: &mut M,
    ) -> Result<MappedTransition<S, W, D, E, M>, Diagnostic> {
        at_control_site(map, ControlMapSite::Operation, |map| {
            map.debit(1)?;
            Ok(match self {
                Self::BindInput {
                    input_ordinal,
                    sort,
                    mode,
                } => ControlTransition::BindInput {
                    input_ordinal: *input_ordinal,
                    sort: at_control_site(map, ControlMapSite::DataInput(*input_ordinal), |map| {
                        map.sort(sort)
                    })?,
                    mode: *mode,
                },
                Self::Access { input, exclusive } => ControlTransition::Access {
                    input: map.identity(*input)?,
                    exclusive: *exclusive,
                },
                Self::Refine { input, alternative } => ControlTransition::Refine {
                    input: map.identity(*input)?,
                    alternative: *alternative,
                },
                Self::Move { input } => ControlTransition::Move {
                    input: map.identity(*input)?,
                },
                Self::Borrow { input, mode } => ControlTransition::Borrow {
                    input: map.identity(*input)?,
                    mode: *mode,
                },
                Self::Discard { input } => ControlTransition::Discard {
                    input: map.identity(*input)?,
                },
                Self::ScopeEnter => ControlTransition::ScopeEnter,
                Self::ScopeExit { scope } => ControlTransition::ScopeExit {
                    scope: map.scope(*scope)?,
                },
                Self::RetireJob { input } => ControlTransition::RetireJob {
                    input: map.identity(*input)?,
                },
                Self::EnvelopeEqual { variable, expected } => ControlTransition::EnvelopeEqual {
                    variable: map.envelope(variable)?,
                    expected: map_control_envelope(expected, map)?,
                },
                Self::Spawn {
                    scope,
                    worker,
                    slots,
                } => ControlTransition::Spawn {
                    scope: map.scope(*scope)?,
                    worker: map.worker(worker)?,
                    slots: map_control_vec(slots, |slot| try_map_control_slot(slot, map))?,
                },
                Self::Join { input } => ControlTransition::Join {
                    input: map.identity(*input)?,
                },
                Self::Unpack { input, alternative } => ControlTransition::Unpack {
                    input: map.identity(*input)?,
                    alternative: *alternative,
                },
                Self::ChannelNew { scope, payload } => ControlTransition::ChannelNew {
                    scope: map.scope(*scope)?,
                    payload: at_control_site(map, ControlMapSite::Payload, |map| {
                        map.sort(payload)
                    })?,
                },
                Self::Channel {
                    input,
                    operation,
                    payload,
                    message,
                    alternative,
                } => ControlTransition::Channel {
                    input: map.identity(*input)?,
                    operation: *operation,
                    payload: at_control_site(map, ControlMapSite::Payload, |map| {
                        map.sort(payload)
                    })?,
                    message: message
                        .as_ref()
                        .map(|origin| map_control_origin(origin, map))
                        .transpose()?,
                    alternative: *alternative,
                },
                Self::PrepareTaskPacket {
                    owner,
                    results,
                    controls,
                    retire,
                } => ControlTransition::PrepareTaskPacket {
                    owner: map_control_packet_owner::<S, W, D, E, M>(*owner, map)?,
                    results: {
                        let mut mapped = Vec::new();
                        mapped.try_reserve_exact(results.len()).map_err(|_| {
                            error("portable task result reservation failed", Span::default())
                        })?;
                        for (ordinal, value) in results.iter().enumerate() {
                            mapped.push(at_control_site(
                                map,
                                ControlMapSite::Result(ordinal),
                                |map| map.data(value),
                            )?);
                        }
                        mapped
                    },
                    controls: map_control_vec(controls, |(ordinal, identity)| {
                        map.debit(1)?;
                        Ok((*ordinal, map.identity(*identity)?))
                    })?,
                    retire: *retire,
                },
                Self::InstallTaskPacket { owner } => ControlTransition::InstallTaskPacket {
                    owner: map_control_packet_owner::<S, W, D, E, M>(*owner, map)?,
                },
                Self::RetainJoinedTaskPacket {
                    job,
                    scope,
                    joined_output,
                } => ControlTransition::RetainJoinedTaskPacket {
                    job: map.identity(*job)?,
                    scope: map.scope(*scope)?,
                    joined_output: map.identity(*joined_output)?,
                },
                Self::ImportResults {
                    input,
                    original_input,
                } => ControlTransition::ImportResults {
                    input: map.identity(*input)?,
                    original_input: map.identity(*original_input)?,
                },
                Self::MaterializeDeclaredControl {
                    unpack_equation,
                    result_index,
                } => ControlTransition::MaterializeDeclaredControl {
                    unpack_equation: *unpack_equation,
                    result_index: *result_index,
                },
            })
        })
    }
}

impl<S, E> ControlTransitionResult<S, E> {
    pub(crate) fn try_map<W, D, M: ControlGraphMap<S, W, D, E>>(
        &self,
        map: &mut M,
    ) -> Result<ControlTransitionResult<M::Sort, M::Envelope>, Diagnostic> {
        at_control_site(map, ControlMapSite::TransitionResult, |map| {
            map.debit(1)?;
            Ok(match self {
                Self::Unit => ControlTransitionResult::Unit,
                Self::Identity(identity) => {
                    ControlTransitionResult::Identity(map.identity(*identity)?)
                }
                Self::Scope(scope) => ControlTransitionResult::Scope(map.scope(*scope)?),
                Self::Identities(identities) => {
                    ControlTransitionResult::Identities(map_control_vec(identities, |identity| {
                        map.identity(*identity)
                    })?)
                }
                Self::Unpacked(results) => {
                    ControlTransitionResult::Unpacked(map_control_vec(results, |result| {
                        map_control_result(result, map)
                    })?)
                }
            })
        })
    }
}

impl<S, W, D, E> ControlEquation<S, W, D, E> {
    /// The caller enters the actual Equation ordinal in its shared graph mapper.
    pub(crate) fn try_map<M: ControlGraphMap<S, W, D, E>>(
        &self,
        map: &mut M,
    ) -> Result<MappedEquation<S, W, D, E, M>, Diagnostic> {
        map_control_equation(self, map)
    }
}

/// Actual canonical capture-import execution, not source or runtime authority.
#[derive(Clone, Debug)]
pub(crate) struct ControlCaptureImportReceipt<S, W, D, E>(Rc<ControlCaptureImportFact<S, W, D, E>>);

#[derive(Debug)]
struct ControlCaptureImportFact<S, W, D, E> {
    arena: u64,
    owner: InputCaptureOwner,
    first: usize,
    equation: ControlEquation<S, W, D, E>,
    results: Vec<JointControlResult<S, E>>,
    before_next_identity: u64,
    after_next_identity: u64,
    before_next_scope: u64,
    after_next_scope: u64,
    before_next_channel: u64,
    after_next_channel: u64,
    before_action: Option<ControlActionSeal>,
    action: ControlActionSeal,
}

impl<S, W, D, E> ControlCaptureImportReceipt<S, W, D, E> {
    pub(crate) fn owner(&self) -> InputCaptureOwner {
        self.0.owner
    }
    pub(crate) fn first_equation(&self) -> usize {
        self.0.first
    }
    pub(crate) fn equation(&self) -> &ControlEquation<S, W, D, E> {
        &self.0.equation
    }
    pub(crate) fn results(&self) -> &[JointControlResult<S, E>] {
        &self.0.results
    }
    pub(crate) fn before_action(&self) -> Option<&ControlActionSeal> {
        self.0.before_action.as_ref()
    }
    pub(crate) fn action(&self) -> &ControlActionSeal {
        &self.0.action
    }
    pub(crate) fn namespace(&self) -> (u64, u64, u64, u64, u64, u64, u64) {
        (
            self.0.arena,
            self.0.before_next_identity,
            self.0.after_next_identity,
            self.0.before_next_scope,
            self.0.after_next_scope,
            self.0.before_next_channel,
            self.0.after_next_channel,
        )
    }
    pub(crate) fn same_execution(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl<S, W, D, E> ControlFlowState<S, W, D, E>
where
    S: Copy + Eq,
    W: ControlWorker<S>,
    D: Clone + Eq,
    E: Copy + Eq,
{
    /// The caller precharges the complete packet, equation scan, receipt copy,
    /// result inventory and causal action allocation. Failure invalidates its
    /// enclosing candidate; this method never retries or repairs that candidate.
    pub(crate) fn take_original_input_captures_recorded(
        &mut self,
        adapter: &mut impl ControlSemantics<S, W>,
        custody: OriginalInputCaptureCustody<'_, S, W, D, E>,
        span: Span,
    ) -> Result<ControlCaptureImportReceipt<S, W, D, E>, Diagnostic> {
        let arena = self.arena.ok_or_else(|| {
            error(
                "recorded capture import has no actual invocation namespace",
                span,
            )
        })?;
        let owner = match &custody {
            OriginalInputCaptureCustody::Live(input) => InputCaptureOwner::Live(*input),
            OriginalInputCaptureCustody::Pending { job, scope, .. } => InputCaptureOwner::Pending {
                job: *job,
                scope: *scope,
            },
        };
        let first = self.equations.len();
        let before_action = self.execution.head.clone();
        let (before_next_identity, before_next_scope, before_next_channel) =
            (self.next_identity, self.next_scope, self.next_channel);
        let results = self.take_original_input_captures(adapter, custody, span)?;
        let end = first
            .checked_add(1)
            .ok_or_else(|| error("recorded capture import equation range overflow", span))?;
        if self.equations.len() != end {
            return Err(error(
                "recorded capture import changed its exact canonical equation arity",
                span,
            ));
        }
        let equation = self
            .equations
            .get(first)
            .ok_or_else(|| error("recorded capture import lost its canonical equation", span))?;
        match equation {
            ControlEquation::ImportCaptures {
                owner: actual,
                results: recorded,
                ..
            } if *actual == owner && *recorded == results => {}
            _ => {
                return Err(error(
                    "recorded capture import differs from its actual owner or ordered results",
                    span,
                ));
            }
        }
        let equation = equation.clone();
        let action = self.execution.record_action(span)?;
        Ok(ControlCaptureImportReceipt(Rc::new(
            ControlCaptureImportFact {
                arena,
                owner,
                first,
                equation,
                results,
                before_next_identity,
                after_next_identity: self.next_identity,
                before_next_scope,
                after_next_scope: self.next_scope,
                before_next_channel,
                after_next_channel: self.next_channel,
                before_action,
                action,
            },
        )))
    }

    pub(crate) fn authenticates_capture_import(
        &self,
        receipt: &ControlCaptureImportReceipt<S, W, D, E>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let fact = &receipt.0;
        if self.arena != Some(fact.arena)
            || self.equations.get(fact.first) != Some(&fact.equation)
            || !fact.action.follows(fact.before_action.as_ref())
            || self
                .execution
                .actions
                .get(fact.action.ordinal())
                .is_none_or(|actual| !actual.same_action(&fact.action))
            || self.next_identity < fact.after_next_identity
            || self.next_scope < fact.after_next_scope
            || self.next_channel < fact.after_next_channel
        {
            return Err(error(
                "capture import receipt is outside its actual namespace and causal history",
                span,
            ));
        }
        Ok(())
    }
}

/// A selected original Input Outcome, not a source data/result-pack authority.
/// Only the dedicated ImportResults operation may consume this nonclone capsule.
#[derive(Debug)]
pub(crate) struct ControlOriginalInputOutcome<S, W, D, E> {
    #[cfg(test)]
    arena: u64,
    #[cfg(test)]
    input: ControlIdentity,
    #[cfg(test)]
    original_input: ControlIdentity,
    #[cfg(test)]
    input_ordinal: usize,
    #[cfg(test)]
    sort: S,
    path: EnvelopePath,
    #[cfg(test)]
    worker: W,
    #[cfg(test)]
    current: ControlCurrentSeal,
    entered: ControlTransitionReceipt<S, W, D, E>,
    refined: ControlTransitionReceipt<S, W, D, E>,
}

/// Pure ordered projections of an existing entered O packet. These ports are
/// propositions only: there is no Value, data owner, Place or Loan in this receipt.
#[derive(Clone, Debug)]
pub(crate) struct ControlInputResultsReceipt<S, W, D, E>(Rc<ControlInputResultsFact<S, W, D, E>>);
#[derive(Debug)]
struct ControlInputResultsFact<S, W, D, E> {
    selected: ControlOriginalInputOutcome<S, W, D, E>,
    #[cfg(test)]
    ports: Rc<[OriginalInputResultPort<S>]>,
    transition: ControlTransitionReceipt<S, W, D, E>,
}
impl<S, W, D, E> ControlInputResultsReceipt<S, W, D, E> {
    #[cfg(test)]
    pub(crate) fn selected_input(&self) -> ControlIdentity {
        self.0.selected.input
    }
    #[cfg(test)]
    pub(crate) fn original_input(&self) -> ControlIdentity {
        self.0.selected.original_input
    }
    pub(crate) fn path(&self) -> &EnvelopePath {
        &self.0.selected.path
    }
    #[cfg(test)]
    pub(crate) fn ports(&self) -> &[OriginalInputResultPort<S>] {
        &self.0.ports
    }
    pub(crate) fn entered_input(&self) -> &ControlTransitionReceipt<S, W, D, E> {
        &self.0.selected.entered
    }
    pub(crate) fn refined(&self) -> &ControlTransitionReceipt<S, W, D, E> {
        &self.0.selected.refined
    }
    pub(crate) fn transition(&self) -> &ControlTransitionReceipt<S, W, D, E> {
        &self.0.transition
    }
    pub(crate) fn same_execution(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl<S, W, D, E> ControlFlowState<S, W, D, E>
where
    S: Copy + Eq,
    W: ControlWorker<S>,
    D: Clone + Eq,
    E: Copy + Eq,
{
    #[cfg(test)]
    /// Observe a genuine recorded Completed refinement of the original owning
    /// input. A future Join, conditional packet, or signature cannot supply it.
    pub(crate) fn select_original_input_outcome(
        &self,
        adapter: &mut impl ControlSemantics<S, W>,
        input: ControlIdentity,
        entered: &ControlTransitionReceipt<S, W, D, E>,
        refined: &ControlTransitionReceipt<S, W, D, E>,
        span: Span,
    ) -> Result<ControlOriginalInputOutcome<S, W, D, E>, Diagnostic> {
        self.authenticates_recorded(entered, span)?;
        self.authenticates_recorded(refined, span)?;
        self.access(input, true, span)?;
        let (input_ordinal, sort, original_input) = match (entered.operation(), entered.result()) {
            (
                ControlTransition::BindInput {
                    input_ordinal,
                    sort,
                    mode: ParameterMode::Take,
                },
                ControlTransitionResult::Identity(original),
            ) => (*input_ordinal, *sort, *original),
            _ => {
                return Err(error(
                    "original Outcome selection needs its actual owning input binding",
                    span,
                ));
            }
        };
        if !self.inputs.contains(&(input_ordinal, original_input)) {
            return Err(error(
                "original Outcome selection changed its entered original input",
                span,
            ));
        }
        if !matches!(refined.operation(), ControlTransition::Refine { input: actual, alternative: Some(0) } if *actual == input)
        {
            return Err(error(
                "original Outcome selection lacks its actual recorded Completed refinement",
                span,
            ));
        }
        let entry = self.entry(input, span)?;
        let path = entry
            .path
            .as_ref()
            .ok_or_else(|| error("original Outcome selection lost its whole input path", span))?;
        if entry.mode != ParameterMode::Take
            || entry.alternative != Some(0)
            || entry.envelope != (ControlEnvelope::Input { input_ordinal })
            || path.input_ordinal != input_ordinal
            || !path.control_path.is_empty()
        {
            return Err(error(
                "original Outcome selection requires the whole original owning input",
                span,
            ));
        }
        let ControlPacket::Task(PendingControlPack::Input {
            input_ordinal: packet_input,
            control_path,
            worker,
        }) = &entry.packet
        else {
            return Err(error(
                "original Outcome selection requires an existing Input O, not a future or conditional packet",
                span,
            ));
        };
        if *packet_input != input_ordinal || !control_path.is_empty() {
            return Err(error(
                "original Outcome selection changed its original packet path",
                span,
            ));
        }
        let ControlHeader::Task {
            kind: TaskControlKind::Outcome,
            worker: current_worker,
        } = Self::checked_header(adapter, entry, span)?
        else {
            return Err(error(
                "original Outcome selection requires its indexed Outcome constructor",
                span,
            ));
        };
        let Some(ControlHeader::Task {
            kind: TaskControlKind::Outcome,
            worker: entered_worker,
        }) = adapter.header(sort, span)?
        else {
            return Err(error(
                "a future Task Join cannot become an original entered Outcome",
                span,
            ));
        };
        adapter.equate(entry.sort, sort, span)?;
        adapter.equate_worker(&current_worker, &entered_worker, span)?;
        let current = self.current_control_binding(input, span)?;
        let (entered_identity, entered_control) = entered.post_control().ok_or_else(|| {
            error(
                "original Outcome input lacks its actual post-binding seal",
                span,
            )
        })?;
        let (refined_identity, refined_control) = refined.post_control().ok_or_else(|| {
            error(
                "original Outcome refinement lacks its actual post-control seal",
                span,
            )
        })?;
        if entered_identity != original_input
            || refined_identity != input
            || !current.live()
            || current.hidden()
            || current.binding().borrowed()
            || !entered_control.binding().same_binding(current.binding())
            || !entered_control.binding().same_owner(current.binding())
            || !entered_control
                .binding()
                .same_acquisition(current.binding())
            || !refined_control.same_current(current)
        {
            return Err(error(
                "original Outcome selection changed its original binding, acquisition or Completed version",
                span,
            ));
        }
        if self.equations.iter().any(|equation| matches!(equation,
            ControlEquation::ImportResults { original_input: original, .. } if *original == original_input)) {
            return Err(error("original Outcome results were already imported in this invocation", span));
        }
        Ok(ControlOriginalInputOutcome {
            arena: self.arena.ok_or_else(|| {
                error(
                    "original Outcome selection lost its invocation namespace",
                    span,
                )
            })?,
            input,
            original_input,
            input_ordinal,
            sort: entry.sort,
            path: path.clone(),
            worker: worker.clone(),
            current: current.clone(),
            entered: entered.clone(),
            refined: refined.clone(),
        })
    }

    #[cfg(test)]
    /// Consume one selected pure phase and expose only typed original Result
    /// ports. Genuine entered-packet/source-root authority is a separate input
    /// to the source adapter and is never manufactured by this operation.
    pub(crate) fn import_original_input_results(
        &mut self,
        selected: ControlOriginalInputOutcome<S, W, D, E>,
        span: Span,
    ) -> Result<ControlInputResultsReceipt<S, W, D, E>, Diagnostic> {
        self.authenticates_original_input_outcome(&selected, span)?;
        let mut ports = Vec::new();
        ports
            .try_reserve_exact(selected.worker.outputs().len())
            .map_err(|_| error("original Outcome Result port reservation failed", span))?;
        for (output_ordinal, (sort, relation)) in selected
            .worker
            .outputs()
            .iter()
            .zip(selected.worker.relations())
            .enumerate()
        {
            ports.push(OriginalInputResultPort {
                output_ordinal,
                sort: *sort,
                relation: relation.clone(),
            });
        }
        let ports: Rc<[OriginalInputResultPort<S>]> = ports.into();
        self.equations
            .try_reserve(1)
            .map_err(|_| error("original Outcome import equation reservation failed", span))?;
        self.execution
            .actions
            .try_reserve(1)
            .map_err(|_| error("original Outcome import action reservation failed", span))?;
        let first = self.equations.len();
        let before_action = self.execution.head.clone();
        let counters = (self.next_identity, self.next_scope, self.next_channel);
        self.equations.push(ControlEquation::ImportResults {
            input: selected.input,
            original_input: selected.original_input,
            input_ordinal: selected.input_ordinal,
            worker: selected.worker.clone(),
            ports: ports.clone(),
        });
        self.execution.refine(selected.input, true, false, span)?;
        let transition = self.seal_transition(
            ControlTransition::ImportResults {
                input: selected.input,
                original_input: selected.original_input,
            },
            first,
            before_action,
            counters.0,
            counters.1,
            counters.2,
            ControlTransitionResult::Unit,
            span,
        )?;
        Ok(ControlInputResultsReceipt(Rc::new(
            ControlInputResultsFact {
                selected,
                ports,
                transition,
            },
        )))
    }

    pub(crate) fn authenticates_input_results(
        &self,
        receipt: &ControlInputResultsReceipt<S, W, D, E>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.authenticates_recorded(receipt.entered_input(), span)?;
        self.authenticates_recorded(receipt.refined(), span)?;
        self.authenticates_recorded(receipt.transition(), span)
    }
}

/// Immediate pure entry evidence for one original owning Outcome input.
/// Kernel/source entry permits and the correlated O/K graph remain separate.
#[derive(Debug)]
pub(crate) struct ControlOriginalInputOutcomeEntry<S, W, D, E> {
    #[cfg(test)]
    arena: u64,
    #[cfg(test)]
    input: ControlIdentity,
    #[cfg(test)]
    input_ordinal: usize,
    #[cfg(test)]
    sort: S,
    path: EnvelopePath,
    worker: W,
    #[cfg(test)]
    current: ControlCurrentSeal,
    #[cfg(test)]
    bind: ControlTransitionReceipt<S, W, D, E>,
    #[cfg(not(test))]
    types: std::marker::PhantomData<(S, D, E)>,
}
impl<S, W, D, E> ControlOriginalInputOutcomeEntry<S, W, D, E> {
    #[cfg(test)]
    pub(crate) fn input_ordinal(&self) -> usize {
        self.input_ordinal
    }
    #[cfg(test)]
    pub(crate) fn sort(&self) -> S
    where
        S: Copy,
    {
        self.sort
    }
    #[cfg(test)]
    pub(crate) fn path(&self) -> &EnvelopePath {
        &self.path
    }
    #[cfg(test)]
    pub(crate) fn current(&self) -> &ControlCurrentSeal {
        &self.current
    }
    pub(crate) fn count_tokens(&self, worker_count: impl Fn(&W) -> usize) -> usize {
        64usize
            .saturating_add(self.path.control_path.len())
            .saturating_add(worker_count(&self.worker))
    }
}
impl<S, W, D, E> ControlFlowState<S, W, D, E>
where
    S: Copy + Eq,
    W: ControlWorker<S>,
    D: Clone + Eq,
    E: Copy + Eq,
{
    pub(crate) fn capture_original_input_outcome_entry(
        &self,
        adapter: &mut impl ControlSemantics<S, W>,
        input: ControlIdentity,
        bind: &ControlTransitionReceipt<S, W, D, E>,
        span: Span,
    ) -> Result<ControlOriginalInputOutcomeEntry<S, W, D, E>, Diagnostic> {
        self.authenticates_recorded(bind, span)?;
        self.access(input, true, span)?;
        let (input_ordinal, sort) = match (bind.operation(), bind.result()) {
            (
                ControlTransition::BindInput {
                    input_ordinal,
                    sort,
                    mode: ParameterMode::Take,
                },
                ControlTransitionResult::Identity(actual),
            ) if *actual == input => (*input_ordinal, *sort),
            _ => {
                return Err(error(
                    "original Outcome entry needs its actual owning input binding",
                    span,
                ));
            }
        };
        let (arena, _, next_identity, _, next_scope, _, next_channel) = bind.namespace();
        let end = bind
            .first_equation()
            .checked_add(bind.equations().len())
            .ok_or_else(|| error("original Outcome entry equation range overflow", span))?;
        if self.current_namespace(span)? != (arena, next_identity, next_scope, next_channel)
            || self.event_count() != end
            || self
                .control_action_head()
                .is_none_or(|actual| !actual.same_action(bind.action()))
        {
            return Err(error(
                "original Outcome entry must be captured at its genuine input-binding prefix",
                span,
            ));
        }
        let entry = self.entry(input, span)?;
        let path = entry.path.as_ref().ok_or_else(|| {
            error(
                "original Outcome entry lost its original whole input path",
                span,
            )
        })?;
        if entry.mode != ParameterMode::Take
            || entry.alternative.is_some()
            || entry.sort != sort
            || entry.envelope != (ControlEnvelope::Input { input_ordinal })
            || path.input_ordinal != input_ordinal
            || !path.control_path.is_empty()
            || !self.inputs.contains(&(input_ordinal, input))
        {
            return Err(error(
                "original Outcome entry differs from its original owning input",
                span,
            ));
        }
        let ControlPacket::Task(PendingControlPack::Input {
            input_ordinal: actual,
            control_path,
            worker,
        }) = &entry.packet
        else {
            return Err(error(
                "original Outcome entry must be an original Input packet",
                span,
            ));
        };
        if *actual != input_ordinal
            || !control_path.is_empty()
            || !matches!(
                Self::checked_header(adapter, entry, span)?,
                ControlHeader::Task {
                    kind: TaskControlKind::Outcome,
                    ..
                }
            )
        {
            return Err(error(
                "original Outcome entry changed its indexed worker or original packet path",
                span,
            ));
        }
        let current = self.current_control_binding(input, span)?;
        let (actual, bound) = bind.post_control().ok_or_else(|| {
            error(
                "original Outcome entry has no actual post-binding seal",
                span,
            )
        })?;
        if actual != input
            || !bound.same_current(current)
            || !current.live()
            || current.hidden()
            || current.binding().borrowed()
        {
            return Err(error(
                "original Outcome entry changed its owning binding or acquisition",
                span,
            ));
        }
        Ok(ControlOriginalInputOutcomeEntry {
            #[cfg(test)]
            arena,
            #[cfg(test)]
            input,
            #[cfg(test)]
            input_ordinal,
            #[cfg(test)]
            sort,
            path: path.clone(),
            worker: worker.clone(),
            #[cfg(test)]
            current: current.clone(),
            #[cfg(test)]
            bind: bind.clone(),
            #[cfg(not(test))]
            types: std::marker::PhantomData,
        })
    }

    #[cfg(test)]
    pub(crate) fn authenticates_original_input_outcome_entry(
        &self,
        entry: &ControlOriginalInputOutcomeEntry<S, W, D, E>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.authenticates_recorded(&entry.bind, span)?;
        self.access(entry.input, true, span)?;
        let current = self.entry(entry.input, span)?;
        if self.arena != Some(entry.arena)
            || current.sort != entry.sort
            || current.mode != ParameterMode::Take
            || current.alternative.is_some()
            || current.path.as_ref() != Some(&entry.path)
            || current.envelope
                != (ControlEnvelope::Input {
                    input_ordinal: entry.input_ordinal,
                })
            || !matches!(&current.packet, ControlPacket::Task(PendingControlPack::Input { input_ordinal, control_path, worker })
                if *input_ordinal == entry.input_ordinal && control_path.is_empty() && *worker == entry.worker)
            || !entry
                .current
                .same_current(self.current_control_binding(entry.input, span)?)
        {
            return Err(error(
                "original Outcome entry no longer matches its actual entered control phase",
                span,
            ));
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn authenticates_original_input_outcome(
        &self,
        selected: &ControlOriginalInputOutcome<S, W, D, E>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.authenticates_recorded(&selected.entered, span)?;
        self.authenticates_recorded(&selected.refined, span)?;
        self.access(selected.input, true, span)?;
        let entry = self.entry(selected.input, span)?;
        if self.arena != Some(selected.arena)
            || entry.sort != selected.sort
            || entry.mode != ParameterMode::Take
            || entry.alternative != Some(0)
            || entry.envelope
                != (ControlEnvelope::Input {
                    input_ordinal: selected.input_ordinal,
                })
            || entry.path.as_ref() != Some(&selected.path)
            || !matches!(&entry.packet, ControlPacket::Task(PendingControlPack::Input { input_ordinal, control_path, worker })
                if *input_ordinal == selected.input_ordinal && control_path.is_empty() && *worker == selected.worker)
            || !selected
                .current
                .same_current(self.current_control_binding(selected.input, span)?)
        {
            return Err(error(
                "selected original Outcome changed before its Result ports were imported",
                span,
            ));
        }
        if self.equations.len() >= 1_000_000 || self.equations.iter().any(|equation| matches!(equation,
            ControlEquation::ImportResults { original_input, .. } if *original_input == selected.original_input)) {
            return Err(error("original Outcome Result ports have already imported or exhausted their relation bound", span));
        }
        Self::worker_shape(&selected.worker, span)?;
        Ok(())
    }
}

/// One actual materialization of a recorded DeclaredControl port. It is not a
/// source/native owner permit; the source adapter must bind the original graph.
#[derive(Debug)]
pub(crate) struct ControlDeclaredControlReceipt<S, W, D, E> {
    unpack: ControlTransitionReceipt<S, W, D, E>,
    result_index: usize,
    unpack_equation: usize,
    #[cfg(test)]
    output: ControlIdentity,
    transition: ControlTransitionReceipt<S, W, D, E>,
}
impl<S, W, D, E> ControlDeclaredControlReceipt<S, W, D, E> {
    pub(crate) fn original_unpack(&self) -> &ControlTransitionReceipt<S, W, D, E> {
        &self.unpack
    }
    pub(crate) fn result_index(&self) -> usize {
        self.result_index
    }
    pub(crate) fn unpack_equation(&self) -> usize {
        self.unpack_equation
    }
    #[cfg(test)]
    pub(crate) fn output(&self) -> ControlIdentity {
        self.output
    }
    pub(crate) fn transition(&self) -> &ControlTransitionReceipt<S, W, D, E> {
        &self.transition
    }
    pub(crate) fn port(&self) -> Result<&JointControlResult<S, E>, Diagnostic> {
        let ControlTransitionResult::Unpacked(results) = self.unpack.result() else {
            return Err(error(
                "declared control receipt lost its actual Unpack result inventory",
                Span::default(),
            ));
        };
        results
            .get(self.result_index)
            .filter(|result| result.is_declared_control())
            .ok_or_else(|| {
                error(
                    "declared control receipt lost its actual selected port",
                    Span::default(),
                )
            })
    }
}
impl<S, W, D, E> ControlFlowState<S, W, D, E>
where
    S: Copy + Eq,
    W: ControlWorker<S>,
    D: Clone + Eq,
    E: Copy + Eq,
{
    #[cfg(test)]
    /// A conditional queue port is a variable rooted at the same original
    /// declaration projection. Distinct variables may still bind one actual queue.
    /// The canonical equations already retain this complete provenance graph.
    fn declared_channel(
        &mut self,
        envelope: E,
        control_path: &[usize],
        span: Span,
    ) -> Result<ControlChannelIdentity, Diagnostic> {
        for equation in &self.equations {
            let ControlEquation::MaterializeDeclaredControl {
                unpack_equation,
                result_index,
                entry,
                ..
            } = equation
            else {
                continue;
            };
            let Some(channel) = entry.packet.channel_identity() else {
                continue;
            };
            let Some(ControlEquation::Unpack { results, .. }) =
                self.equations.get(*unpack_equation)
            else {
                return Err(error(
                    "conditional channel port lost its actual original Unpack equation",
                    span,
                ));
            };
            if matches!(results.get(*result_index), Some(JointControlResult::DeclaredControl {
                envelope: actual, control_path: path, ..
            }) if *actual == envelope && path.as_slice() == control_path)
            {
                return Ok(channel);
            }
        }
        self.new_channel_identity(span)
    }

    #[cfg(test)]
    /// Materialize only one actual recorded Unpack result, never a naked sort,
    /// caller-built DeclaredControl or generic logged Insert operation.
    pub(crate) fn materialize_declared_control(
        &mut self,
        adapter: &mut impl ControlSemantics<S, W>,
        unpack: &ControlTransitionReceipt<S, W, D, E>,
        result_index: usize,
        span: Span,
    ) -> Result<ControlDeclaredControlReceipt<S, W, D, E>, Diagnostic> {
        self.authenticates_recorded(unpack, span)?;
        let (source_input, alternative) = match unpack.operation() {
            ControlTransition::Unpack { input, alternative } => (*input, *alternative),
            _ => {
                return Err(error(
                    "declared control materialization requires an actual recorded Unpack",
                    span,
                ));
            }
        };
        let ControlTransitionResult::Unpacked(results) = unpack.result() else {
            return Err(error(
                "declared control materialization lost its actual ordered Unpack results",
                span,
            ));
        };
        let Some(JointControlResult::DeclaredControl {
            sort,
            envelope,
            control_path,
            ..
        }) = results.get(result_index)
        else {
            return Err(error(
                "selected Unpack result is not an original DeclaredControl port",
                span,
            ));
        };
        let offset = unpack.equations().len().checked_sub(1).ok_or_else(|| {
            error(
                "declared control materialization lost its canonical Unpack equation",
                span,
            )
        })?;
        let unpack_equation = unpack
            .first_equation()
            .checked_add(offset)
            .ok_or_else(|| error("declared control Unpack equation ordinal overflow", span))?;
        if !matches!(self.equations.get(unpack_equation), Some(ControlEquation::Unpack {
            input, alternative: actual, results: recorded, ..
        }) if *input == source_input && *actual == alternative && recorded == results)
        {
            return Err(error(
                "declared control port differs from its actual canonical Unpack equation",
                span,
            ));
        }
        if self.equations.iter().any(|equation| matches!(equation,
            ControlEquation::MaterializeDeclaredControl { unpack_equation: source, result_index: index, .. }
                if *source == unpack_equation && *index == result_index)) {
            return Err(error("the same declared control port cannot materialize twice", span));
        }
        if control_path.len() > 128 || self.live.len() >= 4096 || self.equations.len() >= 1_000_000
        {
            return Err(error(
                "declared control relation or projection bound exhausted",
                span,
            ));
        }
        self.next_identity
            .checked_add(1)
            .ok_or_else(|| error("declared control identity exhausted", span))?;
        let arena = self.arena.ok_or_else(|| {
            error(
                "declared control materialization has no actual invocation",
                span,
            )
        })?;
        let enclosure = ControlEnvelope::Conditional(*envelope);
        if let ControlEnvelope::Fresh { scope } = self.resolved_envelope(enclosure)
            && (scope.arena != arena || !self.scopes.contains(&scope))
        {
            return Err(error(
                "declared control port names a foreign or ended lexical scope",
                span,
            ));
        }
        let header = adapter.header(*sort, span)?.ok_or_else(|| {
            error(
                "declared control port lost its exact normalized control header",
                span,
            )
        })?;
        if let ControlHeader::Task { worker, .. } = &header {
            Self::worker_shape(worker, span)?;
        }
        self.equations
            .try_reserve(1)
            .map_err(|_| error("declared control equation reservation failed", span))?;
        self.execution
            .actions
            .try_reserve(1)
            .map_err(|_| error("declared control action reservation failed", span))?;
        let first = self.equations.len();
        let before_action = self.execution.head.clone();
        let counters = (self.next_identity, self.next_scope, self.next_channel);
        let packet = match header {
            ControlHeader::Task { worker, .. } => {
                ControlPacket::Task(PendingControlPack::Conditional {
                    worker,
                    envelope: *envelope,
                    control_path: control_path.clone(),
                })
            }
            ControlHeader::Channel {
                kind: ChannelControlKind::Sender | ChannelControlKind::Receiver,
                payload,
            } => ControlPacket::Endpoint {
                payload,
                channel: self.declared_channel(*envelope, control_path, span)?,
            },
            ControlHeader::Channel {
                kind: ChannelControlKind::Send,
                payload,
            } => ControlPacket::Send {
                payload,
                channel: self.declared_channel(*envelope, control_path, span)?,
                message: CaptureOrigin::DeclarationData {
                    envelope: *envelope,
                    control_path: control_path.clone(),
                    slot: EnvelopeDataSlot::Message,
                    projection: Vec::new(),
                },
            },
            ControlHeader::Channel {
                kind: ChannelControlKind::Receive,
                payload,
            } => ControlPacket::Receive {
                payload,
                channel: self.declared_channel(*envelope, control_path, span)?,
            },
            ControlHeader::TaskError => ControlPacket::Error,
        };
        let entry = ControlEntry {
            sort: *sort,
            envelope: if matches!(packet, ControlPacket::Error) {
                ControlEnvelope::ScopeFree
            } else {
                enclosure
            },
            mode: ParameterMode::Take,
            packet,
            alternative: None,
            path: None,
        };
        let output = self.insert(entry.clone(), span)?;
        self.current_control_binding(output, span)?;
        self.equations
            .push(ControlEquation::MaterializeDeclaredControl {
                unpack_equation,
                result_index,
                output,
                entry,
            });
        let transition = self.seal_transition(
            ControlTransition::MaterializeDeclaredControl {
                unpack_equation,
                result_index,
            },
            first,
            before_action,
            counters.0,
            counters.1,
            counters.2,
            ControlTransitionResult::Identity(output),
            span,
        )?;
        Ok(ControlDeclaredControlReceipt {
            unpack: unpack.clone(),
            result_index,
            unpack_equation,
            output,
            transition,
        })
    }

    pub(crate) fn authenticates_declared_control(
        &self,
        receipt: &ControlDeclaredControlReceipt<S, W, D, E>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.authenticates_recorded(receipt.original_unpack(), span)?;
        self.authenticates_recorded(receipt.transition(), span)?;
        receipt.port()?;
        Ok(())
    }
}

/// Pure prefix counters, not source/root/owner authority. Actual action membership
/// must be authenticated separately against the genuine core or source ledger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ControlNamespace {
    arena: u64,
    next_identity: u64,
    next_scope: u64,
    next_channel: u64,
    equations: usize,
}
impl ControlNamespace {
    pub(crate) fn before<S, W, D, E>(
        &self,
        receipt: &ControlTransitionReceipt<S, W, D, E>,
    ) -> bool {
        let (arena, identity, _, scope, _, channel, _) = receipt.namespace();
        self.arena == arena
            && self.next_identity == identity
            && self.next_scope == scope
            && self.next_channel == channel
            && self.equations == receipt.first_equation()
    }
    pub(crate) fn after<S, W, D, E>(&self, receipt: &ControlTransitionReceipt<S, W, D, E>) -> bool {
        let (arena, _, identity, _, scope, _, channel) = receipt.namespace();
        self.arena == arena
            && self.next_identity == identity
            && self.next_scope == scope
            && self.next_channel == channel
            && receipt
                .first_equation()
                .checked_add(receipt.equations().len())
                == Some(self.equations)
    }
}
impl ControlNamespace {
    /// Advance only through a genuine successful pure-kernel receipt. This
    /// constructs no owner, binding, acquisition, or independently issued seal.
    pub(crate) fn advance<S, W, D, E>(
        &self,
        receipt: &ControlTransitionReceipt<S, W, D, E>,
    ) -> Result<Self, crate::ownership::CursorError> {
        if !self.before(receipt) {
            return Err(crate::ownership::CursorError {
                code: "O107",
                message: "source control trace skipped an actual namespace transition".into(),
            });
        }
        let (arena, _, next_identity, _, next_scope, _, next_channel) = receipt.namespace();
        let equations = receipt
            .first_equation()
            .checked_add(receipt.equations().len())
            .ok_or_else(|| crate::ownership::CursorError {
                code: "O300",
                message: "source control namespace equation boundary overflow".into(),
            })?;
        Ok(Self {
            arena,
            next_identity,
            next_scope,
            next_channel,
            equations,
        })
    }
}
impl ControlNamespace {
    /// Observe the position after an actual opaque capture-import receipt. A
    /// capture import appends exactly one ImportCaptures equation.
    pub(crate) fn after_capture_import<S, W, D, E>(
        &self,
        receipt: &ControlCaptureImportReceipt<S, W, D, E>,
    ) -> bool {
        let (arena, _, identity, _, scope, _, channel) = receipt.namespace();
        self.arena == arena
            && self.next_identity == identity
            && self.next_scope == scope
            && self.next_channel == channel
            && receipt.first_equation().checked_add(1) == Some(self.equations)
    }
    /// Advance only through an actual opaque capture-import receipt; no owner,
    /// binding, or packet authority is constructed here.
    pub(crate) fn advance_capture_import<S, W, D, E>(
        self,
        receipt: &ControlCaptureImportReceipt<S, W, D, E>,
    ) -> Result<Self, crate::ownership::CursorError> {
        let (arena, before_identity, identity, before_scope, scope, before_channel, channel) =
            receipt.namespace();
        if self.arena != arena
            || self.next_identity != before_identity
            || self.next_scope != before_scope
            || self.next_channel != before_channel
            || self.equations != receipt.first_equation()
        {
            return Err(crate::ownership::CursorError {
                code: "O107",
                message: "capture-import receipt does not continue its actual source namespace"
                    .into(),
            });
        }
        let equations = receipt.first_equation().checked_add(1).ok_or_else(|| {
            crate::ownership::CursorError {
                code: "O300",
                message: "capture-import namespace equation bound overflow".into(),
            }
        })?;
        Ok(Self {
            arena,
            next_identity: identity,
            next_scope: scope,
            next_channel: channel,
            equations,
        })
    }
}

/// Borrowed selected views have no constructor outside the actual pure kernel.
/// They contain neither a whole ControlFlowState nor a portable summary.
#[derive(Debug)]
pub(crate) struct SelectedControlRole<'a, S, W, D, E> {
    identity: ControlIdentity,
    entry: Option<&'a ControlEntry<S, W, D, E>>,
    parent: Option<(ControlIdentity, ParameterMode)>,
    hidden: bool,
    pending: Option<ControlScope>,
}
impl<'a, S, W, D, E> SelectedControlRole<'a, S, W, D, E> {
    pub(crate) fn identity(&self) -> ControlIdentity {
        self.identity
    }
    pub(crate) fn entry(&self) -> Option<&'a ControlEntry<S, W, D, E>> {
        self.entry
    }
    pub(crate) fn parent(&self) -> Option<(ControlIdentity, ParameterMode)> {
        self.parent
    }
    pub(crate) fn hidden(&self) -> bool {
        self.hidden
    }
    pub(crate) fn pending_scope(&self) -> Option<ControlScope> {
        self.pending
    }
}
#[derive(Debug)]
pub(crate) struct SelectedControlBinding<'a, S, W, D, E> {
    roles: Vec<SelectedControlRole<'a, S, W, D, E>>,
}
impl<'a, S, W, D, E> SelectedControlBinding<'a, S, W, D, E> {
    pub(crate) fn roles(&self) -> &[SelectedControlRole<'a, S, W, D, E>] {
        &self.roles
    }
}
impl<S, W, D, E> ControlFlowState<S, W, D, E>
where
    S: Copy + Eq,
    W: ControlWorker<S>,
    D: Clone + Eq,
    E: Copy + Eq,
{
    pub(crate) fn selected_binding<'a>(
        &'a self,
        identity: ControlIdentity,
        retained: Option<RetainedPackRef<'a, S, W, D, E>>,
        budget: &mut crate::ownership::CursorBudget,
        span: Span,
    ) -> Result<SelectedControlBinding<'a, S, W, D, E>, Diagnostic> {
        let namespace = self.namespace(span)?;
        if identity.arena != namespace.arena || identity.ordinal >= namespace.next_identity {
            return Err(error(
                "selected control is outside its actual original invocation",
                span,
            ));
        }
        match (self.pending_jobs.get(&identity).copied(), retained) {
            (Some(expected), Some((scope, _))) if expected == scope => {}
            (None, None) => {}
            (Some(_), None) => {
                return Err(error(
                    "selected control omitted its actual retained pending packet",
                    span,
                ));
            }
            (None, Some(_)) | (Some(_), Some(_)) => {
                return Err(error(
                    "selected control transplanted a pending packet or scope",
                    span,
                ));
            }
        }
        if !self.live.contains_key(&identity) && !self.pending_jobs.contains_key(&identity) {
            return Err(error(
                "selected control no longer has live or pending custody",
                span,
            ));
        }
        fn charge(
            budget: &mut crate::ownership::CursorBudget,
            work: usize,
            copies: usize,
            bytes: usize,
            span: Span,
        ) -> Result<(), Diagnostic> {
            budget
                .charge_metadata(work, copies, bytes)
                .map_err(|fault| Diagnostic::new(fault.code, fault.message, span))
        }
        let mut frontier = Vec::new();
        charge(budget, 1, 1, std::mem::size_of::<ControlIdentity>(), span)?;
        frontier
            .try_reserve(1)
            .map_err(|_| error("selected control frontier reservation failed", span))?;
        frontier.push(identity);
        let mut roles = Vec::new();
        let mut next = 0usize;
        while next < frontier.len() {
            if next >= 4096 {
                return Err(error(
                    "selected control acquisition graph bound exhausted",
                    span,
                ));
            }
            let current = frontier[next];
            charge(
                budget,
                self.parents
                    .len()
                    .checked_add(frontier.len())
                    .and_then(|n| n.checked_add(1))
                    .ok_or_else(|| error("selected control acquisition work overflow", span))?,
                0,
                0,
                span,
            )?;
            let parent = self.parents.get(&current).copied();
            if let Some((parent, _)) = parent {
                if parent.arena != namespace.arena
                    || parent.ordinal >= namespace.next_identity
                    || parent == current
                {
                    return Err(error(
                        "selected control has a foreign or cyclic actual parent acquisition",
                        span,
                    ));
                }
                // Walk the directed parent chain separately: the frontier below
                // is undirected and therefore cannot itself detect parent cycles.
                let mut ancestor = Some(parent);
                let mut depth = 0usize;
                while let Some(actual) = ancestor {
                    charge(budget, 1, 0, 0, span)?;
                    if actual == current || depth >= 128 {
                        return Err(error(
                            "selected control parent acquisition cycle or depth exceeded",
                            span,
                        ));
                    }
                    ancestor = self.parents.get(&actual).map(|(parent, _)| *parent);
                    depth = depth
                        .checked_add(1)
                        .ok_or_else(|| error("selected control parent depth overflow", span))?;
                }
                if !frontier.contains(&parent) {
                    charge(budget, 1, 1, std::mem::size_of::<ControlIdentity>(), span)?;
                    frontier
                        .try_reserve(1)
                        .map_err(|_| error("selected control parent reservation failed", span))?;
                    frontier.push(parent);
                }
            }
            // All current descendants matter: an exclusive descendant suspends
            // its lender even when the selected root itself is still present.
            for (child, (parent, _)) in &self.parents {
                if *parent != current || frontier.contains(child) {
                    continue;
                }
                if child.arena != namespace.arena || child.ordinal >= namespace.next_identity {
                    return Err(error(
                        "selected control has a foreign actual child acquisition",
                        span,
                    ));
                }
                charge(budget, 1, 1, std::mem::size_of::<ControlIdentity>(), span)?;
                frontier
                    .try_reserve(1)
                    .map_err(|_| error("selected control child reservation failed", span))?;
                frontier.push(*child);
            }
            let entry = self.live.get(&current);
            let hidden = self.hidden.contains(&current);
            let pending = self.pending_jobs.get(&current).copied();
            if entry.is_none() && pending.is_none() {
                return Err(error(
                    "selected control acquisition lost its actual lender or pending custody",
                    span,
                ));
            }
            charge(
                budget,
                1,
                1,
                std::mem::size_of::<SelectedControlRole<'a, S, W, D, E>>(),
                span,
            )?;
            roles
                .try_reserve(1)
                .map_err(|_| error("selected control role reservation failed", span))?;
            roles.push(SelectedControlRole {
                identity: current,
                entry,
                parent,
                hidden,
                pending,
            });
            next = next
                .checked_add(1)
                .ok_or_else(|| error("selected control frontier overflow", span))?;
        }
        Ok(SelectedControlBinding { roles })
    }
}
