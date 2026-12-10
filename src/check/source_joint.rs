//! Joint immutable source/data boundary and one shared alpha visitor.
use super::*;
// Artifact-only insertion in check/template_regions.rs.
// Requires cpu-original-frozen-root-key.rs, cpu-immutable-boundary-graph.rs,
// cpu-alpha-graph-import.rs and cpu-original-joint-source-alpha.rs.
// Original interfaces and source roots below are immutable semantic facts.
// No ResourceCursor, State, source frame, replay receipt, epoch or gate survives.
use o::CpuWholeCallAlpha;
#[path = "source_joint_phase_alpha.rs"]
mod source_joint_phase_alpha;
#[path = "source_joint_phase_metadata.rs"]
mod source_joint_phase_metadata;
#[path = "source_joint_receipts.rs"]
mod source_joint_receipts;

#[derive(Clone, Debug)]
pub(crate) struct CpuOriginalJointBoundary {
    program: o::CpuSymbolicSourceProgram,
    interface: std::rc::Rc<CpuOriginalJobInterface>,
    source: std::rc::Rc<FrozenSourceControlBoundary>,
    roots: std::rc::Rc<o::CpuAlphaGraph>,
    anchors: std::rc::Rc<WorkerBoundaryFreezer>,
    types: std::rc::Rc<CpuOriginalJointTypes>,
    envelopes: SourceConditionalOrigins,
    sidecars: std::rc::Rc<CpuOriginalFrozenWorldSidecars>,
    key: std::rc::Rc<o::CpuAlphaCanonicalKey>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CpuOriginalJointPairKey {
    key: std::rc::Rc<o::CpuAlphaCanonicalKey>,
}
impl CpuOriginalJointPairKey {
    pub(crate) fn from_alpha<T: o::CpuWholeCallAlpha>(
        value: &mut T,
        budget: &mut o::CursorBudget,
    ) -> Result<Self, o::CursorError> {
        let graph = o::CpuAlphaGraph::build(value, budget)?;
        let key = graph.canonical_key(budget)?;
        budget.charge_metadata(
            1,
            1,
            std::mem::size_of::<o::CpuAlphaCanonicalKey>()
                .checked_add(2 * std::mem::size_of::<usize>())
                .ok_or_else(original_joint_cost_fault)?,
        )?;
        Ok(Self {
            key: std::rc::Rc::new(key),
        })
    }
    pub(crate) fn same(
        &self,
        other: &Self,
        budget: &mut o::CursorBudget,
    ) -> Result<bool, o::CursorError> {
        let work = self
            .key
            .comparison_work()?
            .checked_add(other.key.comparison_work()?)
            .ok_or_else(|| original_joint_fault("joint boundary key comparison overflow"))?;
        budget.charge_metadata(work, 0, 0)?;
        Ok(self.key == other.key)
    }
}
pub(super) fn original_joint_fault(message: &'static str) -> o::CursorError {
    o::CursorError {
        code: "O107",
        message: message.into(),
    }
}
pub(super) fn original_joint_cost_fault() -> o::CursorError {
    o::CursorError {
        code: "O300",
        message: "joint boundary metadata overflow".into(),
    }
}
struct CpuOriginalJointView<'a> {
    program: &'a o::CpuSymbolicSourceProgram,
    interface: &'a std::rc::Rc<CpuOriginalJobInterface>,
    source: &'a FrozenSourceControlBoundary,
    roots: &'a o::CpuAlphaGraph,
    anchors: &'a WorkerBoundaryFreezer,
    types: &'a CpuOriginalJointTypes,
    envelopes: &'a SourceConditionalOrigins,
    sidecars: &'a CpuOriginalFrozenWorldSidecars,
}
impl CpuWholeCallAlpha for CpuOriginalJointView<'_> {
    fn cpu_alpha(&mut self, io: &mut o::CpuWholeCallAlphaIo<'_>) -> Result<(), o::CursorError> {
        io.record("CpuOriginalJointBoundary", |io| {
            io.borrowed_field("original-program", self.program)?;
            self.types.cpu_alpha_interface(self.interface, io)?;
            // Import, never independently canonicalize. Exact actual typed
            // identities re-intern in this Io's namespace, including aliases
            // between this boundary, another boundary and source controls.
            io.record("complete-current-data-product", |io| {
                self.roots.cpu_alpha_into(io)
            })?;
            let source = CpuOriginalSourceAlpha {
                keys: self.anchors,
                types: self.types,
                envelopes: self.envelopes,
            };
            source.anchors(io)?;
            source.boundary(self.source, io)?;
            source.world_sidecars(self.sidecars, io)
        })
    }
}
struct CpuOriginalJointSequence<'a, 'b> {
    boundaries: &'a [&'b CpuOriginalJointBoundary],
}
impl CpuWholeCallAlpha for CpuOriginalJointSequence<'_, '_> {
    fn cpu_alpha(&mut self, io: &mut o::CpuWholeCallAlphaIo<'_>) -> Result<(), o::CursorError> {
        io.record("CpuOriginalOrderedJointSequence", |io| {
            let mut length = self.boundaries.len();
            io.field("length", &mut length)?;
            // Ordered records distinguish before/after, repeated boundaries,
            // three-way merge endpoints and the genuinely empty sequence.
            for boundary in self.boundaries {
                let mut view = boundary.view();
                view.cpu_alpha(io)?;
            }
            Ok(())
        })
    }
}
impl CpuOriginalJointBoundary {
    fn view(&self) -> CpuOriginalJointView<'_> {
        CpuOriginalJointView {
            program: &self.program,
            interface: &self.interface,
            source: &self.source,
            roots: &self.roots,
            anchors: &self.anchors,
            types: &self.types,
            sidecars: &self.sidecars,
            envelopes: &self.envelopes,
        }
    }
    pub(crate) fn key(&self) -> &o::CpuAlphaCanonicalKey {
        &self.key
    }
    pub(crate) fn immutable_roots(&self) -> &o::CpuAlphaGraph {
        &self.roots
    }
    pub(crate) fn immutable_roots_shared(&self) -> std::rc::Rc<o::CpuAlphaGraph> {
        std::rc::Rc::clone(&self.roots)
    }
    pub(crate) fn interface(&self) -> &std::rc::Rc<CpuOriginalJobInterface> {
        &self.interface
    }
    pub(crate) fn program(&self) -> &o::CpuSymbolicSourceProgram {
        &self.program
    }
    pub(crate) fn types(&self) -> &CpuOriginalJointTypes {
        &self.types
    }
    pub(crate) fn cpu_alpha_into(
        &self,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        self.view().cpu_alpha(io)
    }
    pub(crate) fn copy_cost(&self) -> Result<(usize, usize), o::CursorError> {
        Ok((1, std::mem::size_of::<Self>()))
    }
    pub(crate) fn fork_immutable(
        &self,
        budget: &mut o::CursorBudget,
    ) -> Result<Self, o::CursorError> {
        let (entries, bytes) = self.copy_cost()?;
        budget.charge_metadata(entries, entries, bytes)?;
        Ok(self.clone())
    }
    pub(crate) fn pair_key(
        &self,
        after: &Self,
        budget: &mut o::CursorBudget,
    ) -> Result<CpuOriginalJointPairKey, o::CursorError> {
        Self::canonical_sequence_key(&[self, after], budget)
    }
    pub(crate) fn canonical_sequence_key(
        boundaries: &[&Self],
        budget: &mut o::CursorBudget,
    ) -> Result<CpuOriginalJointPairKey, o::CursorError> {
        let mut sequence = CpuOriginalJointSequence { boundaries };
        // One namespace covers every endpoint. Comparing cached individual
        // boundary keys instead would forget cross-boundary alias equations.
        CpuOriginalJointPairKey::from_alpha(&mut sequence, budget)
    }
}
impl Lower<'_> {
    pub(in crate::check::shared_templates) fn cpu_original_joint_boundary(
        &mut self,
        world: &World,
        span: Span,
    ) -> Result<CpuOriginalJointBoundary, Diagnostic> {
        self.cpu_original_joint_boundary_with_descriptors(world, &[], span)
    }
    // `descriptors` is EVERY sort binding held by the original descriptor session
    // paired with this world. They share this boundary's solved type capsule.
    pub(in crate::check::shared_templates) fn cpu_original_joint_boundary_with_descriptors(
        &mut self,
        world: &World,
        descriptors: &[std::rc::Rc<crate::infer::CpuSymbolicBottomTypeBinding>],
        span: Span,
    ) -> Result<CpuOriginalJointBoundary, Diagnostic> {
        self.cpu_original_joint_boundary_with_shared_keys(world, descriptors, None, span)
    }
    // `shared` is the caller's ONGOING WorkerBoundaryFreezer (portable row before/after/relation correlate
    // through one table). The world is seeded and frozen INTO it; the boundary's types/anchors hold a metered
    // snapshot taken after capture, so the caller's table keeps its prefix and no second registry exists.
    pub(in crate::check::shared_templates) fn cpu_original_joint_boundary_with_shared_keys(
        &mut self,
        world: &World,
        descriptors: &[std::rc::Rc<crate::infer::CpuSymbolicBottomTypeBinding>],
        shared: Option<&mut WorkerBoundaryFreezer>,
        span: Span,
    ) -> Result<CpuOriginalJointBoundary, Diagnostic> {
        self.cpu_original_joint_boundary_with_values_and_shared_keys(
            world,
            &[],
            descriptors,
            shared,
            span,
        )
    }
    // Actual popped operands/results remain explicit borrowed values; never insert a fake World entry.
    pub(in crate::check::shared_templates) fn cpu_original_joint_boundary_with_values_and_shared_keys(
        &mut self,
        world: &World,
        extra_values: &[&Value],
        descriptors: &[std::rc::Rc<crate::infer::CpuSymbolicBottomTypeBinding>],
        shared: Option<&mut WorkerBoundaryFreezer>,
        span: Span,
    ) -> Result<CpuOriginalJointBoundary, Diagnostic> {
        self.cpu_original_joint_boundary_with_values_interfaces_and_shared_keys(
            world,
            extra_values,
            &[],
            descriptors,
            shared,
            span,
        )
    }
    // Call-port capture includes the callee's exact original interface, especially UNUSED parameters
    // that appear in no actual Value. All sorts still join the single existing capsule/freezer.
    pub(in crate::check::shared_templates) fn cpu_original_joint_boundary_with_values_interfaces_and_shared_keys(
        &mut self,
        world: &World,
        extra_values: &[&Value],
        extra_interfaces: &[&CpuOriginalJobInterface],
        descriptors: &[std::rc::Rc<crate::infer::CpuSymbolicBottomTypeBinding>],
        shared: Option<&mut WorkerBoundaryFreezer>,
        span: Span,
    ) -> Result<CpuOriginalJointBoundary, Diagnostic> {
        self.cpu_original_joint_boundary_from_roots(
            world,
            None,
            None,
            extra_values,
            extra_interfaces,
            descriptors,
            shared,
            span,
        )
    }
    // Whole-helper replay carries the exact callee registered Job from its authentic permit/inventory.
    // No lookup by declaration, AST recheck, or mutation of caller cpu_evaluating is allowed.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::check::shared_templates) fn cpu_original_joint_boundary_for_job(
        &mut self,
        world: &World,
        actual_job: usize,
        extra_values: &[&Value],
        extra_interfaces: &[&CpuOriginalJobInterface],
        descriptors: &[std::rc::Rc<crate::infer::CpuSymbolicBottomTypeBinding>],
        shared: Option<&mut WorkerBoundaryFreezer>,
        span: Span,
    ) -> Result<CpuOriginalJointBoundary, Diagnostic> {
        self.cpu_original_joint_boundary_from_roots(
            world,
            Some(actual_job),
            None,
            extra_values,
            extra_interfaces,
            descriptors,
            shared,
            span,
        )
    }
    // Semantic assembly is private. A graph cannot create a Mark, authenticate
    // the current cursor, or issue traversal/body/omitted authority.
    #[allow(clippy::too_many_arguments)]
    fn cpu_original_joint_boundary_from_roots(
        &mut self,
        world: &World,
        actual_job: Option<usize>,
        roots: Option<std::rc::Rc<o::CpuAlphaGraph>>,
        extra_values: &[&Value],
        extra_interfaces: &[&CpuOriginalJobInterface],
        descriptors: &[std::rc::Rc<crate::infer::CpuSymbolicBottomTypeBinding>],
        shared: Option<&mut WorkerBoundaryFreezer>,
        span: Span,
    ) -> Result<CpuOriginalJointBoundary, Diagnostic> {
        self.cpu_original_joint_boundary_from_roots_with_phase_types(
            world,
            actual_job,
            roots,
            extra_values,
            extra_interfaces,
            &[],
            &[],
            descriptors,
            shared,
            span,
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn cpu_original_joint_boundary_from_roots_with_phase_types(
        &mut self,
        world: &World,
        actual_job: Option<usize>,
        roots: Option<std::rc::Rc<o::CpuAlphaGraph>>,
        extra_values: &[&Value],
        extra_interfaces: &[&CpuOriginalJobInterface],
        phase_type_values: &[&Value],
        phase_type_roots: &[Ty],
        descriptors: &[std::rc::Rc<crate::infer::CpuSymbolicBottomTypeBinding>],
        shared: Option<&mut WorkerBoundaryFreezer>,
        span: Span,
    ) -> Result<CpuOriginalJointBoundary, Diagnostic> {
        let index = actual_job.or(self.cpu_evaluating).ok_or_else(|| {
            error(
                "joint source boundary lacks its exact registered original Job",
                span,
            )
        })?;
        let imports = self
            .jobs
            .get(index)
            .and_then(|job| job.imports.as_ref())
            .ok_or_else(|| {
                error(
                    "joint source boundary lacks original frozen Job imports",
                    span,
                )
            })?;
        let interface = std::rc::Rc::clone(imports.original_interface());
        if !interface.source_matches(self.source)
            || interface.declaration() != self.jobs[index].declaration
            || self.source_root_frame(world, span)?.declaration() != interface.declaration()
        {
            return Err(error(
                "joint source boundary crosses its original Job or source",
                span,
            ));
        }
        let program = self
            .source_root_frame(world, span)?
            .source_program()
            .clone();
        let (types, source, sidecars, anchors) = self
            .cpu_capture_original_joint_parts_with_keys_for_job(
                world,
                Some(index),
                extra_values,
                extra_interfaces,
                phase_type_values,
                phase_type_roots,
                descriptors,
                shared,
                span,
            )?;
        let envelopes = types.conditional_origins().clone();
        let roots = match roots {
            Some(roots) => {
                if world.cpu_bottom.is_some() {
                    return Err(error(
                        "native walk roots cannot represent current descriptor state",
                        span,
                    ));
                }
                roots
            }
            None => {
                // The capsule was captured from this SAME restored world/session. A descriptor world emits
                // its CURRENT session product, not the immutable stopped native cursor as a current-state fallback.
                let graph = if let Some(key) = world.cpu_bottom.as_ref() {
                    let arena = self.cpu_bottom_arena.as_ref().ok_or_else(|| {
                        error(
                            "descriptor joint boundary lacks its restored original arena",
                            span,
                        )
                    })?;
                    let session = arena
                        .session(key)
                        .map_err(|cause| cursor_error(cause, span))?;
                    let mut data = CpuOriginalDescriptorDataView {
                        session,
                        types: &types,
                    };
                    o::CpuAlphaGraph::build(&mut data, &mut self.budget)
                        .map_err(|cause| cursor_error(cause, span))?
                } else {
                    world
                        .cursor
                        .actual(span)?
                        .cpu_immutable_boundary_graph(&mut self.budget)
                        .map_err(|cause| cursor_error(cause, span))?
                };
                self.budget
                    .charge_metadata(
                        1,
                        1,
                        std::mem::size_of::<o::CpuAlphaGraph>()
                            .saturating_add(2 * std::mem::size_of::<usize>()),
                    )
                    .map_err(|cause| cursor_error(cause, span))?;
                std::rc::Rc::new(graph)
            }
        };
        let mut view = CpuOriginalJointView {
            program: &program,
            interface: &interface,
            source: &source,
            roots: &roots,
            anchors: &anchors,
            types: &types,
            sidecars: &sidecars,
            envelopes: &envelopes,
        };
        let graph = o::CpuAlphaGraph::build(&mut view, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        let key = graph
            .canonical_key(&mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        let bytes = std::mem::size_of::<FrozenSourceControlBoundary>()
            .checked_add(std::mem::size_of::<o::CpuAlphaCanonicalKey>())
            .and_then(|n| n.checked_add(std::mem::size_of::<CpuOriginalFrozenWorldSidecars>()))
            .and_then(|n| n.checked_add(6 * std::mem::size_of::<usize>()))
            .ok_or_else(|| error("joint boundary shared metadata overflow", span))?;
        self.budget
            .charge_metadata(3, 3, bytes)
            .map_err(|cause| cursor_error(cause, span))?;
        Ok(CpuOriginalJointBoundary {
            program,
            interface,
            source: std::rc::Rc::new(source),
            roots,
            anchors,
            types,
            envelopes,
            sidecars: std::rc::Rc::new(sidecars),
            key: std::rc::Rc::new(key),
        })
    }
    pub(in crate::check::shared_templates) fn cpu_original_joint_boundary_after_mark(
        &mut self,
        world: &World,
        mark: &o::CpuSymbolicOriginalWalkMark,
        span: Span,
    ) -> Result<(CpuOriginalJointBoundary, o::CpuSymbolicOriginalWalkReceipt), Diagnostic> {
        let prepared = world
            .cursor
            .actual(span)?
            .prepare_original_walk_close(mark, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        let boundary = self.cpu_original_joint_boundary_from_roots(
            world,
            None,
            Some(prepared.after_arc()),
            &[],
            &[],
            &[],
            None,
            span,
        )?;
        let receipt = prepared
            .finish_complete(&boundary, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        Ok((boundary, receipt))
    }
}

struct CpuOriginalJointGraphs<'a, 'b> {
    boundaries: &'a [&'b CpuOriginalJointBoundary],
    semantics: &'a [&'b o::CpuAlphaGraph],
}
impl o::CpuWholeCallAlpha for CpuOriginalJointGraphs<'_, '_> {
    fn cpu_alpha(&mut self, io: &mut o::CpuWholeCallAlphaIo<'_>) -> Result<(), o::CursorError> {
        io.record("CpuOriginalJointBoundaryAndHelperGraphs", |io| {
            io.record("ordered-boundaries", |io| {
                for boundary in self.boundaries {
                    boundary.cpu_alpha_into(io)?;
                }
                Ok(())
            })?;
            io.record("ordered-helper-semantics", |io| {
                for graph in self.semantics {
                    graph.cpu_alpha_into(io)?;
                }
                Ok(())
            })
        })
    }
}
impl CpuOriginalJointBoundary {
    pub(crate) fn canonical_sequence_with_graphs(
        boundaries: &[&Self],
        semantics: &[&o::CpuAlphaGraph],
        budget: &mut o::CursorBudget,
    ) -> Result<CpuOriginalJointPairKey, o::CursorError> {
        let mut view = CpuOriginalJointGraphs {
            boundaries,
            semantics,
        };
        CpuOriginalJointPairKey::from_alpha(&mut view, budget)
    }
}
// RawDispatchObservation joins source boundaries and descriptor observations in
// ONE Io. The observation emitter borrows the boundary's own types capsule and
// calls `types.cpu_alpha_binding` / the shared token impls; it never carries an
// independently canonicalized descriptor key.
struct CpuOriginalJointObservation<'a, 'b, O> {
    boundaries: &'a [&'b CpuOriginalJointBoundary],
    observation: &'a mut O,
}
impl<O: o::CpuWholeCallAlpha> o::CpuWholeCallAlpha for CpuOriginalJointObservation<'_, '_, O> {
    fn cpu_alpha(&mut self, io: &mut o::CpuWholeCallAlphaIo<'_>) -> Result<(), o::CursorError> {
        io.record("CpuOriginalJointRawDispatchObservation", |io| {
            io.record("ordered-boundaries", |io| {
                for boundary in self.boundaries {
                    boundary.cpu_alpha_into(io)?;
                }
                Ok(())
            })?;
            io.field("observation", self.observation)
        })
    }
}
impl CpuOriginalJointBoundary {
    pub(crate) fn canonical_sequence_with_observation<O: o::CpuWholeCallAlpha>(
        boundaries: &[&Self],
        observation: &mut O,
        budget: &mut o::CursorBudget,
    ) -> Result<CpuOriginalJointPairKey, o::CursorError> {
        let mut view = CpuOriginalJointObservation {
            boundaries,
            observation,
        };
        CpuOriginalJointPairKey::from_alpha(&mut view, budget)
    }
}
// Borrowed only while Graph::build runs. Neither Session nor its prefix/Seed/cursor survives graph publication.
struct CpuOriginalDescriptorDataView<'a> {
    session: &'a o::CpuSymbolicBottomSession<SourceBottomControl>,
    types: &'a CpuOriginalJointTypes,
}
impl CpuWholeCallAlpha for CpuOriginalDescriptorDataView<'_> {
    fn cpu_alpha(&mut self, io: &mut o::CpuWholeCallAlphaIo<'_>) -> Result<(), o::CursorError> {
        let mut scope = o::CpuSymbolicBottomAlphaScope::new();
        self.session
            .cpu_alpha_descriptor(self.types, &mut scope, io)
    }
}

pub(in crate::check::shared_templates) trait CpuOriginalAlphaEnvelope:
    Copy + Eq + std::fmt::Debug + 'static
{
    fn cpu_alpha_original_envelope(
        self,
        source: &CpuOriginalSourceAlpha<'_>,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError>;
}
impl CpuOriginalAlphaEnvelope for std::convert::Infallible {
    fn cpu_alpha_original_envelope(
        self,
        _source: &CpuOriginalSourceAlpha<'_>,
        _io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        match self {}
    }
}
impl CpuOriginalAlphaEnvelope for SourceConditionalEnvelope {
    fn cpu_alpha_original_envelope(
        self,
        source: &CpuOriginalSourceAlpha<'_>,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        source.envelopes.cpu_alpha_envelope(self, source.types, io)
    }
}

// Artifact-only check/template_regions.rs insertion. One source visitor for
// traversal keys and portable-control keys. Never canonicalize source fields
// independently. This visitor consumes the exact freezer that froze THIS row.
// Requires typed LocalCaptureIdentity/local_keys, capture_keys and relation()
// accessors from IntegrateCpuControlReceipts, and pure frozen root summaries.

fn original_joint_exact<T: Clone + Eq + std::fmt::Debug + 'static>(
    io: &mut o::CpuWholeCallAlphaIo<'_>,
    value: &T,
    work: usize,
    bytes: usize,
) -> Result<(), o::CursorError> {
    io.cpu_borrowed_exact(value, work, bytes)
}

trait CpuOriginalAlphaData {
    fn cpu_alpha_original_data(
        &self,
        source: &CpuOriginalSourceAlpha<'_>,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError>;
}
impl CpuOriginalAlphaData for FrozenSourceData {
    fn cpu_alpha_original_data(
        &self,
        source: &CpuOriginalSourceAlpha<'_>,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        source.value(self, io)
    }
}
impl CpuOriginalAlphaData for () {
    fn cpu_alpha_original_data(
        &self,
        _source: &CpuOriginalSourceAlpha<'_>,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        // This is the actual erased metadata domain, not a synthetic data Value.
        io.record("SelectedPayloadMetadataUnit", |_| Ok(()))
    }
}

pub(in crate::check::shared_templates) struct CpuOriginalSourceAlpha<'a> {
    pub(in crate::check::shared_templates) keys: &'a WorkerBoundaryFreezer,
    pub(in crate::check::shared_templates) types: &'a CpuOriginalJointTypes,
    pub(in crate::check::shared_templates) envelopes: &'a SourceConditionalOrigins,
}
impl CpuOriginalSourceAlpha<'_> {
    fn fact<T: Clone + Eq + std::fmt::Debug + 'static>(
        &self,
        value: &T,
        units: usize,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let bytes = units
            .checked_mul(256)
            .and_then(|n| n.checked_add(std::mem::size_of::<T>()))
            .ok_or_else(original_joint_cost_fault)?;
        original_joint_exact(io, value, units, bytes)
    }
    fn sort(&self, ty: &Ty, io: &mut o::CpuWholeCallAlphaIo<'_>) -> Result<(), o::CursorError> {
        self.types.cpu_alpha_sort(*ty, io)
    }
    fn inverse_u64(
        &self,
        values: &BTreeMap<u64, usize>,
        ordinal: usize,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<u64, o::CursorError> {
        let mut found = None;
        for (actual, frozen) in values {
            io.charge(1, 0, 0)?;
            if *frozen == ordinal && found.replace(*actual).is_some() {
                return Err(original_joint_fault(
                    "source freezer repeats a frozen typed key",
                ));
            }
        }
        found.ok_or_else(|| {
            original_joint_fault("source coordinate lacks its exact actual freezer key")
        })
    }
    fn data(
        &self,
        ordinal: usize,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        // This is NOT data-id == Place. Reverse the SAME freezer's map, whose
        // Data branch and source value adapter recorded u64::from(actual.0).
        // Loan, Scalar, Logical and Descriptor never enter this map.
        let actual = self.inverse_u64(self.keys.control.data_keys(), ordinal, io)?;
        let mut place = Place(
            u32::try_from(actual)
                .map_err(|_| original_joint_fault("actual source data key exceeds Place"))?,
        );
        if io.scope_free() {
            return io.symbol("original-place", &mut place);
        }
        place.cpu_alpha(io)
    }
    fn loan(
        &self,
        ordinal: usize,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let actual = self.inverse_u64(self.keys.control.loan_keys(), ordinal, io)?;
        let mut loan = LoanId(
            u32::try_from(actual)
                .map_err(|_| original_joint_fault("actual source loan key exceeds LoanId"))?,
        );
        if io.scope_free() {
            return io.symbol("original-loan", &mut loan);
        }
        loan.cpu_alpha(io)
    }
    fn scalar(
        &self,
        ordinal: usize,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let mut actual = self.inverse_u64(self.keys.control.scalar_keys(), ordinal, io)?;
        io.symbol("scalar-key", &mut actual)
    }
    fn storage(
        &self,
        ordinal: usize,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let mut actual = self.inverse_u64(self.keys.control.storage_keys(), ordinal, io)?;
        io.symbol("source-storage-birth", &mut actual)
    }
    fn region(
        &self,
        ordinal: usize,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let mut found = None;
        for (actual, frozen) in &self.keys.regions {
            io.charge(1, 0, 0)?;
            if *frozen == ordinal && found.replace(*actual).is_some() {
                return Err(original_joint_fault(
                    "source freezer repeats a region coordinate",
                ));
            }
        }
        let mut actual = found
            .ok_or_else(|| original_joint_fault("source region lacks its actual freezer key"))?;
        if io.scope_free() {
            return io.symbol("original-region", &mut actual);
        }
        actual.cpu_alpha(io)
    }
    fn binding(
        &self,
        ordinal: usize,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let actual = self.keys.logical_bindings.get(ordinal).ok_or_else(|| {
            original_joint_fault("source logical binding lacks its exact actual freezer key")
        })?;
        io.borrowed_field("actual-binding", actual)
    }
    fn logical_loan(
        &self,
        ordinal: usize,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let actual = self.keys.logical_loans.get(ordinal).ok_or_else(|| {
            original_joint_fault("source logical loan lacks its exact actual freezer key")
        })?;
        io.borrowed_field("actual-logical-loan", actual)
    }
    fn bottom_metadata(
        &self,
        ordinal: usize,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        // The shared descriptor emitter owns this symbol domain. The SAME
        // CpuWholeCallAlpha impl serves descriptor and source occurrences.
        let mut actual = None;
        for (token, frozen) in &self.keys.bottom.metadata {
            io.charge(1, 0, 0)?;
            if *frozen == ordinal && actual.replace(token.clone()).is_some() {
                return Err(original_joint_fault(
                    "source freezer repeats a descriptor metadata token",
                ));
            }
        }
        actual
            .ok_or_else(|| {
                original_joint_fault(
                    "source descriptor metadata lacks its exact actual freezer key",
                )
            })?
            .cpu_alpha(io)
    }
    fn bottom_root(
        &self,
        ordinal: usize,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        // Positions name opaque per-binding references resolved through the descriptor
        // ledger at seeding time. A raw ledger index is never emitted.
        let mut actual = None;
        for (reference, frozen) in &self.keys.bottom.references {
            io.charge(1, 0, 0)?;
            if *frozen == ordinal && actual.replace(reference.clone()).is_some() {
                return Err(original_joint_fault(
                    "source freezer repeats a descriptor logical reference",
                ));
            }
        }
        actual
            .ok_or_else(|| {
                original_joint_fault(
                    "source descriptor logical reference lacks its exact actual freezer key",
                )
            })?
            .cpu_alpha(io)
    }
    fn identity(
        &self,
        value: ControlIdentity,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let mut found = None;
        for (actual, frozen) in self.keys.control.identity_keys() {
            io.charge(1, 0, 0)?;
            if *frozen == value && found.replace(*actual).is_some() {
                return Err(original_joint_fault(
                    "source freezer repeats a control identity",
                ));
            }
        }
        let mut actual = found
            .ok_or_else(|| original_joint_fault("source control lacks its actual freezer key"))?;
        io.symbol("source-control-identity", &mut actual)
    }
    fn scope(
        &self,
        value: ControlScope,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let mut found = None;
        for (actual, frozen) in self.keys.control.scope_keys() {
            io.charge(1, 0, 0)?;
            if *frozen == value && found.replace(*actual).is_some() {
                return Err(original_joint_fault(
                    "source freezer repeats a scope identity",
                ));
            }
        }
        let mut actual = found
            .ok_or_else(|| original_joint_fault("source scope lacks its actual freezer key"))?;
        io.symbol("source-control-scope", &mut actual)
    }
    fn channel(
        &self,
        value: control::ControlChannelIdentity,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let mut found = None;
        for (actual, frozen) in self.keys.control.channel_keys() {
            io.charge(1, 0, 0)?;
            if *frozen == value && found.replace(*actual).is_some() {
                return Err(original_joint_fault(
                    "source freezer repeats a channel identity",
                ));
            }
        }
        let mut actual = found
            .ok_or_else(|| original_joint_fault("source channel lacks its actual freezer key"))?;
        io.symbol("source-control-channel", &mut actual)
    }
    fn maybe<T>(
        &self,
        value: &Option<T>,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
        visit: impl FnOnce(&Self, &T, &mut o::CpuWholeCallAlphaIo<'_>) -> Result<(), o::CursorError>,
    ) -> Result<(), o::CursorError> {
        match value {
            Some(value) => io.record("Some", |io| visit(self, value, io)),
            None => io.record("None", |_| Ok(())),
        }
    }
    pub(super) fn anchors(
        &self,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        io.unordered("CompleteActualSourceFreezerAnchors", |io| {
            for ordinal in self.keys.control.data_keys().values() {
                io.record("DataAnchor", |io| self.data(*ordinal, io))?;
            }
            for ordinal in self.keys.control.loan_keys().values() {
                io.record("LoanAnchor", |io| self.loan(*ordinal, io))?;
            }
            for ordinal in self.keys.control.scalar_keys().values() {
                io.record("ScalarAnchor", |io| self.scalar(*ordinal, io))?;
            }
            for ordinal in self.keys.control.storage_keys().values() {
                io.record("StorageAnchor", |io| self.storage(*ordinal, io))?;
            }
            for ordinal in self.keys.regions.values() {
                io.record("RegionAnchor", |io| self.region(*ordinal, io))?;
            }
            for index in 0..self.keys.logical_bindings.len() {
                io.record("LogicalBindingAnchor", |io| self.binding(index, io))?;
            }
            for index in 0..self.keys.logical_loans.len() {
                io.record("LogicalLoanAnchor", |io| self.logical_loan(index, io))?;
            }
            for ordinal in self.keys.bottom.metadata.values() {
                io.record("DescriptorMetadataAnchor", |io| {
                    self.bottom_metadata(*ordinal, io)
                })?;
            }
            for ordinal in self.keys.bottom.references.values() {
                io.record("DescriptorLogicalReferenceAnchor", |io| {
                    self.bottom_root(*ordinal, io)
                })?;
            }
            for frozen in self.keys.control.identity_keys().values() {
                io.record("ControlAnchor", |io| self.identity(*frozen, io))?;
            }
            for frozen in self.keys.control.scope_keys().values() {
                io.record("ScopeAnchor", |io| self.scope(*frozen, io))?;
            }
            for frozen in self.keys.control.channel_keys().values() {
                io.record("ChannelAnchor", |io| self.channel(*frozen, io))?;
            }
            for actual in self.keys.control.capture_keys().keys() {
                io.record("CaptureAnchor", |io| {
                    let mut actual = *actual;
                    io.symbol("source-capture-key", &mut actual)
                })?;
            }
            for (_, frozen) in self.keys.control.local_keys() {
                io.record("TypedLocalCaptureAnchor", |io| self.local(frozen, io))?;
            }
            self.envelopes.cpu_alpha_all(self.types, io)?;
            Ok(())
        })
    }
    fn local(
        &self,
        frozen: &control::LocalCaptureIdentity,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let mut found = None;
        for (actual, coordinate) in self.keys.control.local_keys() {
            io.charge(1, 0, 0)?;
            if coordinate == frozen && found.replace(actual).is_some() {
                return Err(original_joint_fault(
                    "source freezer repeats a typed capture coordinate",
                ));
            }
        }
        let actual = found.ok_or_else(|| {
            original_joint_fault("source capture lacks its exact actual typed freezer key")
        })?;
        use control::LocalCaptureIdentity as L;
        let ordinal = |value| {
            usize::try_from(value)
                .map_err(|_| original_joint_fault("typed source capture coordinate exceeds usize"))
        };
        match (actual, frozen) {
            (L::Data(_), L::Data(value)) => {
                io.record("LocalData", |io| self.data(ordinal(*value)?, io))
            }
            (L::Loan(_), L::Loan(value)) => {
                io.record("LocalLoan", |io| self.loan(ordinal(*value)?, io))
            }
            (L::Scalar(_), L::Scalar(value)) => {
                io.record("LocalScalar", |io| self.scalar(ordinal(*value)?, io))
            }
            (L::Logical(_), L::Logical(value)) => {
                io.record("LocalLogical", |io| self.binding(ordinal(*value)?, io))
            }
            _ => Err(original_joint_fault(
                "source capture changed its typed freezer domain",
            )),
        }
    }
    fn logical(
        &self,
        value: &FrozenSourceLogicalRoot,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let FrozenSourceLogicalRoot {
            binding,
            loan,
            mode,
            region,
            parents,
        } = value;
        io.record("SourceLogicalRoot", |io| {
            self.binding(*binding, io)?;
            self.maybe(loan, io, |s, loan, io| s.logical_loan(*loan, io))?;
            self.fact(mode, 1, io)?;
            self.region(*region, io)?;
            io.record("parents", |io| {
                for (binding, loan, mode, region) in parents {
                    io.record("Parent", |io| {
                        self.binding(*binding, io)?;
                        self.maybe(loan, io, |s, loan, io| s.logical_loan(*loan, io))?;
                        self.fact(mode, 1, io)?;
                        self.region(*region, io)
                    })?;
                }
                Ok(())
            })
        })
    }
    fn control_value(
        &self,
        value: &ControlValue,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let ControlValue {
            identity,
            alternative,
            pending,
        } = value;
        io.record("SourceControlValue", |io| {
            self.maybe(identity, io, |s, id, io| s.identity(*id, io))?;
            self.fact(alternative, 1, io)?;
            self.maybe(pending, io, |s, id, io| s.identity(*id, io))
        })
    }
    pub(super) fn worker(
        &self,
        value: &UniversalWorker,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let UniversalWorker {
            declaration,
            parameters,
            inputs,
            outputs,
            modes,
            relations,
            effects,
        } = value;
        io.record("WholeOriginalWorker", |io| {
            self.fact(declaration, 1, io)?;
            for (tag, sorts) in [
                ("parameters", parameters),
                ("inputs", inputs),
                ("outputs", outputs),
            ] {
                io.record(tag, |io| {
                    for sort in sorts {
                        self.sort(sort, io)?;
                    }
                    Ok(())
                })?;
            }
            self.fact(modes, modes.len().saturating_add(1), io)?;
            let work = relations
                .iter()
                .try_fold(1usize, |n, relation| {
                    n.checked_add(
                        relation
                            .as_ref()
                            .map_or(1, |r| r.path.len().saturating_add(3)),
                    )
                })
                .ok_or_else(original_joint_cost_fault)?;
            self.fact(relations, work, io)?;
            self.fact(effects, 1, io)
        })
    }

    fn conditional<Env: CpuOriginalAlphaEnvelope>(
        &self,
        token: Env,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        token.cpu_alpha_original_envelope(self, io)
    }
    fn envelope<Env: CpuOriginalAlphaEnvelope>(
        &self,
        value: &control::ControlEnvelope<Env>,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        match value {
            control::ControlEnvelope::Input { input_ordinal } => {
                io.record("InputEnvelope", |io| self.fact(input_ordinal, 1, io))
            }
            control::ControlEnvelope::Fresh { scope } => {
                io.record("FreshEnvelope", |io| self.scope(*scope, io))
            }
            control::ControlEnvelope::ScopeFree => io.record("ScopeFreeEnvelope", |_| Ok(())),
            control::ControlEnvelope::Conditional(token) => {
                io.record("ConditionalEnvelope", |io| self.conditional(*token, io))
            }
        }
    }
    fn origin<Env: CpuOriginalAlphaEnvelope>(
        &self,
        value: &control::CaptureOrigin<Env>,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        use control::CaptureOrigin as C;
        match value {
            C::DataInput {
                input_ordinal,
                path,
                ..
            } => io.record("DataInputOrigin", |io| {
                self.fact(input_ordinal, 1, io)?;
                self.fact(path, path.len().saturating_add(1), io)
            }),
            C::EnvelopeData {
                input_ordinal,
                control_path,
                slot,
                projection,
                born_in,
            } => io.record("EnvelopeDataOrigin", |io| {
                self.fact(input_ordinal, 1, io)?;
                self.fact(control_path, control_path.len().saturating_add(1), io)?;
                self.fact(slot, 1, io)?;
                self.fact(projection, projection.len().saturating_add(1), io)?;
                self.maybe(born_in, io, |s, scope, io| s.scope(*scope, io))
            }),
            #[cfg(test)]
            C::DeclarationData {
                envelope,
                control_path,
                slot,
                projection,
            } => io.record("DeclarationDataOrigin", |io| {
                self.conditional(*envelope, io)?;
                self.fact(control_path, control_path.len().saturating_add(1), io)?;
                self.fact(slot, 1, io)?;
                self.fact(projection, projection.len().saturating_add(1), io)
            }),
            C::LocalData { identity, born_in } => io.record("TypedLocalOrigin", |io| {
                self.local(identity, io)?;
                self.maybe(born_in, io, |s, scope, io| s.scope(*scope, io))
            }),
            C::Control { identity } => {
                io.record("WholeControlOrigin", |io| self.identity(*identity, io))
            }
        }
    }
    // These three helpers are actual emitters called by the exact exhaustive
    // match-arm replacements listed below, not independent cache keys.
    #[cfg(test)]
    fn conditional_pack<Env: CpuOriginalAlphaEnvelope>(
        &self,
        worker: &UniversalWorker,
        token: Env,
        path: &[usize],
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        io.record("ConditionalPack", |io| {
            self.conditional(token, io)?;
            io.record("ordered-control-path", |io| {
                for ordinal in path {
                    self.fact(ordinal, 1, io)?;
                }
                Ok(())
            })?;
            // worker() uses types.cpu_alpha_sort for every parameter/input/output
            // (including unused rigid parameters), not a raw Ty atom/signature.
            self.worker(worker, io)
        })
    }
    #[cfg(test)]
    fn declared_control_result<Env: CpuOriginalAlphaEnvelope>(
        &self,
        ordinal: usize,
        sort: Ty,
        token: Env,
        path: &[usize],
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        io.record("DeclaredControlResult", |io| {
            self.fact(&ordinal, 1, io)?;
            self.sort(&sort, io)?;
            self.conditional(token, io)?;
            io.record("ordered-control-path", |io| {
                for ordinal in path {
                    self.fact(ordinal, 1, io)?;
                }
                Ok(())
            })
        })
    }
    fn conditional_equality<Env: CpuOriginalAlphaEnvelope>(
        &self,
        token: Env,
        envelope: &control::ControlEnvelope<Env>,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        io.record("EnvelopeEqual", |io| {
            self.conditional(token, io)?;
            self.envelope(envelope, io)
        })
    }

    fn pack<D: CpuOriginalAlphaData, Env: CpuOriginalAlphaEnvelope>(
        &self,
        value: &control::PendingControlPack<Ty, UniversalWorker, D, Env>,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        use control::PendingControlPack as P;
        match value {
            P::Input {
                input_ordinal,
                control_path,
                worker,
            } => io.record("InputPack", |io| {
                self.fact(input_ordinal, 1, io)?;
                self.fact(control_path, control_path.len().saturating_add(1), io)?;
                self.worker(worker, io)
            }),
            #[cfg(test)]
            P::Conditional {
                worker,
                envelope,
                control_path,
            } => self.conditional_pack(worker, *envelope, control_path, io),
            P::Captured {
                worker,
                slots,
                controls,
            } => io.record("CapturedPack", |io| {
                self.worker(worker, io)?;
                io.record("OrderedCaptureSlots", |io| {
                    for value in slots {
                        self.control_slot(value, io)?;
                    }
                    Ok(())
                })?;
                io.unordered("SavedCaptureControls", |io| {
                    for (id, entry) in controls {
                        io.record("SavedControl", |io| {
                            self.identity(*id, io)?;
                            self.entry(entry, io)
                        })?;
                    }
                    Ok(())
                })
            }),
            P::Completed {
                worker,
                results,
                controls,
            } => io.record("CompletedPack", |io| {
                self.worker(worker, io)?;
                io.record("OrderedResults", |io| {
                    for value in results {
                        value.cpu_alpha_original_data(self, io)?;
                    }
                    Ok(())
                })?;
                io.unordered("ResultControls", |io| {
                    for (ordinal, id, entry) in controls {
                        io.record("ResultControl", |io| {
                            self.fact(ordinal, 1, io)?;
                            self.identity(*id, io)?;
                            self.entry(entry, io)
                        })?;
                    }
                    Ok(())
                })
            }),
            P::Retired { worker } => io.record("RetiredPack", |io| self.worker(worker, io)),
        }
    }
    fn packet<D: CpuOriginalAlphaData, Env: CpuOriginalAlphaEnvelope>(
        &self,
        value: &control::ControlPacket<Ty, UniversalWorker, D, Env>,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        use control::ControlPacket as P;
        match value {
            P::Task(value) => io.record("TaskPacket", |io| self.pack(value, io)),
            P::Endpoint { payload, channel } => io.record("EndpointPacket", |io| {
                self.sort(payload, io)?;
                self.channel(*channel, io)
            }),
            P::Send {
                payload,
                channel,
                message,
            } => io.record("SendPacket", |io| {
                self.sort(payload, io)?;
                self.channel(*channel, io)?;
                self.origin(message, io)
            }),
            P::Receive { payload, channel } => io.record("ReceivePacket", |io| {
                self.sort(payload, io)?;
                self.channel(*channel, io)
            }),
            P::Error => io.record("ErrorPacket", |_| Ok(())),
        }
    }
    fn entry<D: CpuOriginalAlphaData, Env: CpuOriginalAlphaEnvelope>(
        &self,
        value: &control::ControlEntry<Ty, UniversalWorker, D, Env>,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let control::ControlEntry {
            sort,
            envelope,
            mode,
            packet,
            alternative,
            path,
        } = value;
        io.record("WholeControlEntry", |io| {
            self.sort(sort, io)?;
            self.envelope(envelope, io)?;
            self.fact(mode, 1, io)?;
            self.packet(packet, io)?;
            self.fact(alternative, 1, io)?;
            self.fact(
                path,
                path.as_ref()
                    .map_or(1, |p| p.control_path.len().saturating_add(2)),
                io,
            )
        })
    }
    fn result<Env: CpuOriginalAlphaEnvelope>(
        &self,
        value: &control::JointControlResult<Ty, Env>,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        use control::JointControlResult as R;
        match value {
            R::Data {
                output_ordinal,
                sort,
            } => io.record("DataResult", |io| {
                self.fact(output_ordinal, 1, io)?;
                self.sort(sort, io)
            }),
            R::Borrowed {
                output_ordinal,
                sort,
                envelope,
                capture_input_ordinal,
                control_path,
                path,
                mode,
            } => io.record("BorrowedResult", |io| {
                self.fact(output_ordinal, 1, io)?;
                self.sort(sort, io)?;
                self.envelope(envelope, io)?;
                self.fact(capture_input_ordinal, 1, io)?;
                self.fact(control_path, control_path.len().saturating_add(1), io)?;
                self.fact(path, path.len().saturating_add(1), io)?;
                self.fact(mode, 1, io)
            }),
            R::Control {
                output_ordinal,
                identity,
            } => io.record("ControlResult", |io| {
                self.fact(output_ordinal, 1, io)?;
                self.identity(*identity, io)
            }),
            R::Recovered {
                input_ordinal,
                sort,
                origin,
            } => io.record("RecoveredResult", |io| {
                self.fact(input_ordinal, 1, io)?;
                self.sort(sort, io)?;
                self.origin(origin, io)
            }),
            #[cfg(test)]
            R::DeclaredControl {
                input_ordinal,
                sort,
                envelope,
                control_path,
            } => self.declared_control_result(*input_ordinal, *sort, *envelope, control_path, io),
        }
    }
    fn results<Env: CpuOriginalAlphaEnvelope>(
        &self,
        values: &[control::JointControlResult<Ty, Env>],
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        io.record("OrderedControlResults", |io| {
            for value in values {
                self.result(value, io)?;
            }
            Ok(())
        })
    }
    fn packet_owner(
        &self,
        owner: &control::InputCaptureOwner,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        match owner {
            control::InputCaptureOwner::Live(id) => {
                io.record("LiveOwner", |io| self.identity(*id, io))
            }
            control::InputCaptureOwner::Pending { job, scope } => io.record("PendingOwner", |io| {
                self.identity(*job, io)?;
                self.scope(*scope, io)
            }),
        }
    }
    fn equation<Env: CpuOriginalAlphaEnvelope>(
        &self,
        value: &control::ControlEquation<Ty, UniversalWorker, FrozenSourceData, Env>,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        use control::ControlEquation as E;
        match value {
            E::ScopeEnter { scope, parent } => io.record("ScopeEnter", |io| {
                self.scope(*scope, io)?;
                self.maybe(parent, io, |s, p, io| s.scope(*p, io))
            }),
            E::ScopeExit { scope } => io.record("ScopeExit", |io| self.scope(*scope, io)),
            E::EnvelopeEqual { variable, envelope } => {
                self.conditional_equality(*variable, envelope, io)
            }
            E::RetireJob { input, scope } => io.record("RetireJob", |io| {
                self.identity(*input, io)?;
                self.scope(*scope, io)
            }),
            E::Input {
                input_ordinal,
                identity,
            } => io.record("Input", |io| {
                self.fact(input_ordinal, 1, io)?;
                self.identity(*identity, io)
            }),
            E::Move { input, output } => io.record("Move", |io| {
                self.identity(*input, io)?;
                self.identity(*output, io)
            }),
            E::Borrow {
                input,
                output,
                mode,
            } => io.record("Borrow", |io| {
                self.identity(*input, io)?;
                self.identity(*output, io)?;
                self.fact(mode, 1, io)
            }),
            E::Spawn {
                output,
                envelope,
                pack,
            } => io.record("Spawn", |io| {
                self.identity(*output, io)?;
                self.envelope(envelope, io)?;
                self.pack(pack, io)
            }),
            E::Join {
                input,
                output,
                envelope,
                pack,
            } => io.record("Join", |io| {
                self.identity(*input, io)?;
                self.identity(*output, io)?;
                self.envelope(envelope, io)?;
                self.pack(pack, io)
            }),
            E::ImportCaptures {
                owner,
                input_ordinal,
                control_path,
                worker,
                envelope,
                results,
            } => io.record("ImportCaptures", |io| {
                self.packet_owner(owner, io)?;
                self.fact(input_ordinal, 1, io)?;
                self.fact(control_path, control_path.len().saturating_add(1), io)?;
                self.worker(worker, io)?;
                self.envelope(envelope, io)?;
                self.results(results, io)
            }),
            #[cfg(test)]
            E::ImportResults {
                input,
                original_input,
                input_ordinal,
                worker,
                ports,
            } => io.record("ImportResults", |io| {
                self.identity(*input, io)?;
                self.identity(*original_input, io)?;
                self.fact(input_ordinal, 1, io)?;
                self.worker(worker, io)?;
                io.record("OrderedOriginalResultPorts", |io| {
                    for port in ports.iter() {
                        let control::OriginalInputResultPort {
                            output_ordinal,
                            sort,
                            relation,
                        } = port;
                        io.record("OriginalResultPort", |io| {
                            self.fact(output_ordinal, 1, io)?;
                            self.sort(sort, io)?;
                            self.fact(
                                relation,
                                relation
                                    .as_ref()
                                    .map_or(1, |loan| loan.path.len().saturating_add(3)),
                                io,
                            )
                        })?;
                    }
                    Ok(())
                })
            }),
            #[cfg(test)]
            E::MaterializeDeclaredControl {
                unpack_equation,
                result_index,
                output,
                entry,
            } => io.record("MaterializeDeclaredControl", |io| {
                self.fact(unpack_equation, 1, io)?;
                self.fact(result_index, 1, io)?;
                self.identity(*output, io)?;
                self.entry(entry, io)
            }),
            E::TaskPacket {
                owner,
                before,
                after,
            } => io.record("TaskPacket", |io| {
                self.packet_owner(owner, io)?;
                io.record("before", |io| self.pack(before, io))?;
                io.record("after", |io| self.pack(after, io))
            }),
            E::Unpack {
                input,
                envelope,
                alternative,
                results,
            } => io.record("Unpack", |io| {
                self.identity(*input, io)?;
                self.envelope(envelope, io)?;
                self.fact(alternative, 1, io)?;
                self.results(results, io)
            }),
            E::Drop {
                input,
                envelope,
                packet,
            } => io.record("Drop", |io| {
                self.identity(*input, io)?;
                self.envelope(envelope, io)?;
                self.packet(packet, io)
            }),
            E::Channel {
                input,
                operation,
                outputs,
                envelope,
            } => io.record("Channel", |io| {
                self.maybe(input, io, |s, id, io| s.identity(*id, io))?;
                self.fact(operation, 1, io)?;
                io.record("OrderedChannelOutputs", |io| {
                    for (id, entry) in outputs {
                        io.record("ChannelOutput", |io| {
                            self.identity(*id, io)?;
                            self.entry(entry, io)
                        })?;
                    }
                    Ok(())
                })?;
                self.envelope(envelope, io)
            }),
        }
    }
    fn core<Env: CpuOriginalAlphaEnvelope>(
        &self,
        value: &control::FrozenControlBoundary<Ty, UniversalWorker, FrozenSourceData, Env>,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let control::FrozenControlBoundary {
            graph,
            live,
            scopes,
            parents,
            hidden,
            pending,
            bindings,
            extracted,
        } = value;
        let control::JointControlSummary {
            inputs,
            outputs,
            equations,
            channels,
        } = graph.relation();
        io.record("CompleteFrozenControlBoundary", |io| {
            io.record("OrderedFormalData", |io| { for (ordinal, value) in graph.data_inputs() {
                io.record("FormalData", |io| { self.fact(ordinal, 1, io)?; self.value(value, io) })?;
            } Ok(()) })?;
            io.record("OrderedFormalControls", |io| { for (ordinal, id) in inputs {
                io.record("FormalControl", |io| { self.fact(ordinal, 1, io)?; self.identity(*id, io) })?;
            } Ok(()) })?;
            io.record("OrderedEquations", |io| { for equation in equations { self.equation(equation, io)?; } Ok(()) })?;
            io.record("OrderedReturnedControls", |io| { for value in outputs { self.returned(value, io)?; } Ok(()) })?;
            io.record("FormalChannelPaths", |io| { for (ordinal, path, channel) in channels { io.record("FormalChannel", |io| {
                self.fact(ordinal, 1, io)?; self.fact(path, path.len().saturating_add(1), io)?; self.channel(*channel, io)
            })?; } Ok(()) })?;
            io.unordered("LiveControls", |io| { for (id, entry) in live { io.record("LiveControl", |io| {
                self.identity(*id, io)?; self.entry(entry, io)
            })?; } Ok(()) })?;
            io.record("LexicalScopeStack", |io| { for scope in scopes { self.scope(*scope, io)?; } Ok(()) })?;
            io.unordered("ControlLoanParents", |io| { for (child, parent, mode) in parents { io.record("ControlParent", |io| {
                self.identity(*child, io)?; self.identity(*parent, io)?; self.fact(mode, 1, io)
            })?; } Ok(()) })?;
            io.unordered("HiddenControls", |io| { for id in hidden { self.identity(*id, io)?; } Ok(()) })?;
            io.unordered("PendingJobs", |io| { for (id, scope, pack) in pending { io.record("PendingJob", |io| {
                self.identity(*id, io)?; self.scope(*scope, io)?; self.pack(pack, io)
            })?; } Ok(()) })?;
            io.unordered("ExtractedTaskPacketRoutes", |io| {
                for (owner, original, equation) in extracted {
                    // This index names the exact original ImportCaptures equation; do not reinterpret it
                    // as the current route's packet version or discard it during route movement.
                    if !matches!(equations.get(*equation), Some(control::ControlEquation::ImportCaptures { owner: imported, .. }) if imported == original) {
                        return Err(original_joint_fault("extracted packet route lacks its exact import equation"));
                    }
                    io.record("ExtractedTaskPacketRoute", |io| {
                        self.packet_owner(owner, io)?;
                        self.packet_owner(original, io)?;
                        self.fact(equation, 1, io)
                    })?;
                }
                Ok(())
            })?;
            io.record("EnvelopeBindings", |io| { for (variable, envelope) in bindings { self.conditional_equality(*variable, envelope, io)?; } Ok(()) })
        })
    }
    pub(super) fn returned<Env: CpuOriginalAlphaEnvelope>(
        &self,
        value: &control::ReturnedControl<Ty, UniversalWorker, FrozenSourceData, Env>,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let control::ReturnedControl {
            output_ordinal,
            identity,
            sort,
            envelope,
            relation,
            packet,
            path,
            alternative,
        } = value;
        io.record("ReturnedControl", |io| {
            self.fact(output_ordinal, 1, io)?;
            self.identity(*identity, io)?;
            self.sort(sort, io)?;
            self.envelope(envelope, io)?;
            self.fact(
                relation,
                relation
                    .as_ref()
                    .map_or(1, |r| r.path.len().saturating_add(3)),
                io,
            )?;
            self.packet(packet, io)?;
            self.fact(
                path,
                path.as_ref()
                    .map_or(1, |p| p.control_path.len().saturating_add(2)),
                io,
            )?;
            self.fact(alternative, 1, io)
        })
    }
    fn root_summary(
        &self,
        value: &FrozenSourceRootSummary,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let FrozenSourceRootSummary {
            origins,
            relations,
            kernel,
            units: _,
        } = value;
        io.record("PureSourceRootSummary", |io| {
            io.borrowed_field("origins", origins)?;
            io.record("PureRootRelations", |io| {
                for relation in relations {
                    let FrozenSourceRootRelation {
                        inherited,
                        input,
                        path,
                        permission,
                        equation,
                    } = relation;
                    io.record("PureRootRelation", |io| {
                        io.borrowed_field("inherited", inherited)?;
                        self.fact(input, 1, io)?;
                        self.fact(path, path.len().saturating_add(1), io)?;
                        self.fact(permission, 1, io)?;
                        io.borrowed_field("equation", equation)
                    })?;
                }
                Ok(())
            })?;
            self.maybe(kernel, io, |_, kernel, io| {
                io.borrowed_field("pure-symbolic-root-key", kernel)
            })
        })
    }
    fn stopped_call(
        &self,
        value: &FrozenWorkerCallExit,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let FrozenWorkerCallExit {
            kind,
            origin,
            roots,
        } = value;
        io.record("StoppedCall", |io| {
            self.fact(kind, 1, io)?;
            self.fact(origin, 1, io)?;
            self.root_summary(roots, io)
        })
    }
    pub(super) fn stopped_job(
        &self,
        value: &FrozenWorkerJobExit,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        match value {
            FrozenWorkerJobExit::PrestartCancelled => io.record("PrestartCancelled", |_| Ok(())),
            FrozenWorkerJobExit::Running(value) => {
                io.record("ExecutedJob", |io| self.stopped_call(value, io))
            }
        }
    }
    pub(super) fn boundary(
        &self,
        value: &FrozenSourceControlBoundary,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let FrozenSourceControlBoundary {
            core,
            stack,
            locals,
            messages,
            latent,
            pending_exits,
            call_exit,
            data_births,
            loan_births,
            data_roles,
            loan_roles,
            control_roles,
            regions,
            scopes,
            retirements,
            invocation_region,
        } = value;
        io.record("CompleteFrozenSourceControlBoundary", |io| {
            self.core(core, io)?;
            io.record("OrderedValueStack", |io| {
                for value in stack {
                    self.value(value, io)?;
                }
                Ok(())
            })?;
            io.unordered("NamedLocals", |io| {
                for (name, value) in locals {
                    io.record("Local", |io| {
                        self.fact(name, name.len().saturating_add(1), io)?;
                        self.value(value, io)
                    })?;
                }
                Ok(())
            })?;
            io.unordered("Messages", |io| {
                for (id, value) in messages {
                    io.record("Message", |io| {
                        self.identity(*id, io)?;
                        self.value(value, io)
                    })?;
                }
                Ok(())
            })?;
            io.unordered("LatentCaptures", |io| {
                for (origin, value) in latent {
                    io.record("Latent", |io| {
                        io.borrowed_field("origin", origin)?;
                        self.value(value, io)
                    })?;
                }
                Ok(())
            })?;
            io.unordered("PendingExitKeys", |io| {
                for (id, exit) in pending_exits {
                    io.record("PendingExit", |io| {
                        self.identity(*id, io)?;
                        self.stopped_job(exit, io)
                    })?;
                }
                Ok(())
            })?;
            self.maybe(call_exit, io, |s, exit, io| s.stopped_call(exit, io))?;
            for (tag, values) in [("DataBirths", data_births), ("DataRoles", data_roles)] {
                io.unordered(tag, |io| {
                    for (data, scope) in values {
                        io.record("DataScope", |io| {
                            self.data(*data, io)?;
                            self.maybe(scope, io, |s, scope, io| s.scope(*scope, io))
                        })?;
                    }
                    Ok(())
                })?;
            }
            for (tag, values) in [("LoanBirths", loan_births), ("LoanRoles", loan_roles)] {
                io.unordered(tag, |io| {
                    for (loan, scope) in values {
                        io.record("LoanScope", |io| {
                            self.loan(*loan, io)?;
                            self.maybe(scope, io, |s, scope, io| s.scope(*scope, io))
                        })?;
                    }
                    Ok(())
                })?;
            }
            io.unordered("ControlRoles", |io| {
                for (id, scope) in control_roles {
                    io.record("ControlScope", |io| {
                        self.identity(*id, io)?;
                        self.maybe(scope, io, |s, scope, io| s.scope(*scope, io))
                    })?;
                }
                Ok(())
            })?;
            io.unordered("RegionAncestry", |io| {
                for (scope, region, parent) in regions {
                    io.record("RegionEdge", |io| {
                        self.scope(*scope, io)?;
                        self.region(*region, io)?;
                        self.region(*parent, io)
                    })?;
                }
                Ok(())
            })?;
            io.unordered("NamedScopes", |io| {
                for (name, scope) in scopes {
                    io.record("NamedScope", |io| {
                        self.fact(name, name.len().saturating_add(1), io)?;
                        self.scope(*scope, io)
                    })?;
                }
                Ok(())
            })?;
            io.record("OrderedRetirements", |io| {
                for value in retirements {
                    match value {
                        FrozenWorkerRetirement::Owner { place, region } => {
                            io.record("OwnerRetirement", |io| {
                                self.data(*place, io)?;
                                self.region(*region, io)
                            })
                        }
                        FrozenWorkerRetirement::Loan { loan, region } => {
                            io.record("LoanRetirement", |io| {
                                self.loan(*loan, io)?;
                                self.region(*region, io)
                            })
                        }
                        FrozenWorkerRetirement::Aggregate { root, region } => {
                            io.record("LogicalRetirement", |io| {
                                self.logical(root, io)?;
                                self.region(*region, io)
                            })
                        }
                        FrozenWorkerRetirement::Control { control, region } => {
                            io.record("ControlRetirement", |io| {
                                self.control_value(control, io)?;
                                self.region(*region, io)
                            })
                        }
                        FrozenWorkerRetirement::Region(region) => {
                            io.record("RegionRetirement", |io| self.region(*region, io))
                        }
                        FrozenWorkerRetirement::Scope(scope) => {
                            io.record("ScopeRetirement", |io| self.scope(*scope, io))
                        }
                    }?;
                }
                Ok(())
            })?;
            self.maybe(invocation_region, io, |s, region, io| s.region(*region, io))
        })
    }
}
// These typed source IDs deliberately do not share native CPU control domains.
// E190 and every other source anchor use the SAME original typed value.
macro_rules! original_source_control_symbol {
    ($ty:ty, $sort:literal) => {
        impl o::CpuWholeCallAlpha for $ty {
            fn cpu_alpha(
                &mut self,
                io: &mut o::CpuWholeCallAlphaIo<'_>,
            ) -> Result<(), o::CursorError> {
                io.symbol($sort, self)
            }
        }
    };
}
original_source_control_symbol!(ControlIdentity, "source-control-identity");
original_source_control_symbol!(ControlScope, "source-control-scope");
original_source_control_symbol!(control::ControlChannelIdentity, "source-control-channel");

// Artifact-only template_regions.rs insertion. World sidecars affect source
// transfer and compact_worlds; they cannot be discarded from a joint key.
// These are semantic facts, never terminal/omitted/body proof attachments.
#[derive(Clone, Debug)]
pub(super) struct CpuOriginalFrozenWorldSidecars {
    inputs: Vec<FrozenSourceData>,
    extra_values: Vec<FrozenSourceData>,
    entries: Vec<(usize, Shape)>,
    payloads: Vec<(FrozenPayloadPath, Shape)>,
    dead: bool,
    cpu_exit: Option<WorkerExitKind>,
    blocked: bool,
    pending_write: bool,
    inherited_aggregate_entries: Vec<(o::CpuInheritedOrigin, InputKind, Shape)>,
    source_roots: FrozenSourceRootSummary,
    external_entry: Option<CpuOriginalFrozenExternalEntry>,
}
#[derive(Clone, Debug)]
struct CpuOriginalFrozenExternalEntry {
    boundary: std::rc::Rc<FrozenSourceControlBoundary>,
    keys: WorkerBoundaryFreezer,
    envelopes: SourceConditionalOrigins,
}
impl Lower<'_> {
    pub(super) fn cpu_original_world_sidecars(
        &mut self,
        world: &World,
        extra_values: &[&Value],
        keys: &mut WorkerBoundaryFreezer,
        span: Span,
    ) -> Result<CpuOriginalFrozenWorldSidecars, Diagnostic> {
        let units = world
            .inputs
            .iter()
            .fold(1usize, |n, value| n.saturating_add(value.count()))
            .saturating_add(
                extra_values
                    .iter()
                    .fold(0usize, |n, value| n.saturating_add(value.count())),
            )
            .saturating_add(
                world
                    .entries
                    .iter()
                    .fold(0usize, |n, (_, shape)| n.saturating_add(shape.count())),
            )
            .saturating_add(
                world
                    .payloads
                    .iter()
                    .fold(0usize, |n, fact| n.saturating_add(fact.count())),
            )
            .saturating_add(world.cpu.source_inherited_aggregate_entries.iter().fold(
                0usize,
                |n, (origin, (_, shape))| {
                    n.saturating_add(origin.control_path.len())
                        .saturating_add(origin.projection.len())
                        .saturating_add(shape.count())
                        .saturating_add(4)
                },
            ))
            .saturating_add(
                world
                    .cpu
                    .external_job_entry
                    .as_ref()
                    .map_or(0, |entry| entry.units),
            );
        self.budget
            .charge_metadata(
                units,
                units,
                units
                    .checked_mul(256)
                    .ok_or_else(|| error("joint source sidecar metadata overflow", span))?,
            )
            .map_err(|cause| cursor_error(cause, span))?;
        let inputs = world
            .inputs
            .iter()
            .map(|value| keys.freeze_value(value.clone()))
            .collect::<Result<Vec<_>, _>>()?;
        // Ordered helper-local and popped operands are semantic metadata, including historical/missing
        // roles. Freezing never requires liveness, reconstructs ownership, or retains live lens receipts.
        let extra_values = extra_values
            .iter()
            .map(|value| keys.freeze_value((*value).clone()))
            .collect::<Result<Vec<_>, _>>()?;
        let entries = world.entries.clone();
        let payloads = world
            .payloads
            .iter()
            .map(|fact| {
                (
                    (
                        keys.control.data(u64::from(fact.key.root.0)),
                        keys.control.storage(fact.key.birth),
                        fact.key.path.clone(),
                    ),
                    fact.shape.clone(),
                )
            })
            .collect();
        let inherited_aggregate_entries = world
            .cpu
            .source_inherited_aggregate_entries
            .iter()
            .map(|(origin, (mode, shape))| (origin.clone(), *mode, shape.clone()))
            .collect();
        let source_roots =
            FrozenSourceRootSummary::freeze(&world.cpu.source_roots, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))?;
        let external_entry =
            world
                .cpu
                .external_job_entry
                .as_ref()
                .map(|entry| CpuOriginalFrozenExternalEntry {
                    boundary: std::rc::Rc::clone(&entry.boundary),
                    keys: entry.keys.clone(),
                    envelopes: entry.envelopes.clone(),
                });
        Ok(CpuOriginalFrozenWorldSidecars {
            inputs,
            extra_values,
            entries,
            payloads,
            dead: world.dead,
            cpu_exit: world.cpu_exit,
            blocked: world.blocked,
            pending_write: world.pending_write,
            inherited_aggregate_entries,
            source_roots,
            external_entry,
        })
    }
}
impl CpuOriginalSourceAlpha<'_> {
    fn world_sidecars(
        &self,
        value: &CpuOriginalFrozenWorldSidecars,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let CpuOriginalFrozenWorldSidecars {
            inputs,
            extra_values,
            entries,
            payloads,
            dead,
            cpu_exit,
            blocked,
            pending_write,
            inherited_aggregate_entries,
            source_roots,
            external_entry,
        } = value;
        io.record("CompleteSourceWorldSidecars", |io| {
            io.record("OriginalInputs", |io| {
                for value in inputs {
                    self.value(value, io)?;
                }
                Ok(())
            })?;
            io.record("OrderedHelperLocalValues", |io| {
                for value in extra_values {
                    self.value(value, io)?;
                }
                Ok(())
            })?;
            io.record("OriginalEntrySelections", |io| {
                for (ordinal, shape) in entries {
                    io.record("EntrySelection", |io| {
                        self.fact(ordinal, 1, io)?;
                        self.fact(shape, shape.count(), io)
                    })?;
                }
                Ok(())
            })?;
            io.unordered("PayloadStorageFacts", |io| {
                for (key, shape) in payloads {
                    io.record("PayloadStorageFact", |io| {
                        self.payload(key, io)?;
                        self.fact(shape, shape.count(), io)
                    })?;
                }
                Ok(())
            })?;
            // These observed bits classify the current semantic state only.
            // No body/NoNormal/omitted receipt can be derived from them.
            self.fact(dead, 1, io)?;
            self.fact(cpu_exit, 1, io)?;
            self.fact(blocked, 1, io)?;
            self.fact(pending_write, 1, io)?;
            io.unordered("InheritedAggregateEntries", |io| {
                for (origin, mode, shape) in inherited_aggregate_entries {
                    io.record("InheritedAggregateEntry", |io| {
                        io.borrowed_field("origin", origin)?;
                        self.fact(mode, 1, io)?;
                        self.fact(shape, shape.count(), io)
                    })?;
                }
                Ok(())
            })?;
            self.root_summary(source_roots, io)?;
            self.maybe(external_entry, io, |s, entry, io| {
                let external = CpuOriginalSourceAlpha {
                    keys: &entry.keys,
                    types: s.types,
                    envelopes: &entry.envelopes,
                };
                external.anchors(io)?;
                external.boundary(&entry.boundary, io)
            })
        })
    }
}

// ARTIFACT ONLY template_regions.rs beside generic SourceAlpha1DFC.
// One pure semantic encoder over mapped original SOURCE operation DATA. No receipt
// Rc, causal seal, namespace/counter, execution nonce or checked proof is emitted.
impl CpuOriginalSourceAlpha<'_> {
    // Factor FB33 pack::Captured's existing slot-record body into this helper;
    // replace that loop body with self.control_slot(value,io)? so both paths reuse it.
    fn control_slot<D: CpuOriginalAlphaData, Env: CpuOriginalAlphaEnvelope>(
        &self,
        value: &control::ControlSlot<Ty, D, Env>,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let control::ControlSlot {
            input_ordinal,
            sort,
            mode,
            origin,
            ancestors,
            value,
            guard,
        } = value;
        io.record("CaptureSlot", |io| {
            self.fact(input_ordinal, 1, io)?;
            self.sort(sort, io)?;
            self.fact(mode, 1, io)?;
            self.origin(origin, io)?;
            io.record("Ancestors", |io| {
                for origin in ancestors {
                    self.origin(origin, io)?;
                }
                Ok(())
            })?;
            value.cpu_alpha_original_data(self, io)?;
            self.maybe(guard, io, |s, value, io| {
                value.cpu_alpha_original_data(s, io)
            })
        })
    }
    pub(super) fn transition<Env: CpuOriginalAlphaEnvelope>(
        &self,
        value: &control::ControlTransition<Ty, UniversalWorker, FrozenSourceData, Env>,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        use control::ControlTransition as T;
        match value {
            T::BindInput {
                input_ordinal,
                sort,
                mode,
            } => io.record("BindInput", |io| {
                self.fact(input_ordinal, 1, io)?;
                self.sort(sort, io)?;
                self.fact(mode, 1, io)
            }),
            T::Access { input, exclusive } => io.record("Access", |io| {
                self.identity(*input, io)?;
                self.fact(exclusive, 1, io)
            }),
            T::Refine { input, alternative } => io.record("Refine", |io| {
                self.identity(*input, io)?;
                self.fact(alternative, 1, io)
            }),
            T::Move { input } => io.record("Move", |io| self.identity(*input, io)),
            T::Borrow { input, mode } => io.record("Borrow", |io| {
                self.identity(*input, io)?;
                self.fact(mode, 1, io)
            }),
            T::Discard { input } => io.record("Discard", |io| self.identity(*input, io)),
            T::ScopeEnter => io.record("ScopeEnter", |_| Ok(())),
            T::ScopeExit { scope } => io.record("ScopeExit", |io| self.scope(*scope, io)),
            T::RetireJob { input } => io.record("RetireJob", |io| self.identity(*input, io)),
            T::EnvelopeEqual { variable, expected } => {
                self.conditional_equality(*variable, expected, io)
            }
            T::Spawn {
                scope,
                worker,
                slots,
            } => io.record("Spawn", |io| {
                self.scope(*scope, io)?;
                self.worker(worker, io)?;
                io.record("OrderedCaptureSlots", |io| {
                    for slot in slots {
                        self.control_slot(slot, io)?;
                    }
                    Ok(())
                })
            }),
            T::Join { input } => io.record("Join", |io| self.identity(*input, io)),
            T::Unpack { input, alternative } => io.record("Unpack", |io| {
                self.identity(*input, io)?;
                self.fact(alternative, 1, io)
            }),
            T::ImportResults {
                input,
                original_input,
            } => io.record("ImportResults", |io| {
                self.identity(*input, io)?;
                self.identity(*original_input, io)
            }),
            T::MaterializeDeclaredControl {
                unpack_equation,
                result_index,
            } => io.record("MaterializeDeclaredControl", |io| {
                self.fact(unpack_equation, 1, io)?;
                self.fact(result_index, 1, io)
            }),
            T::ChannelNew { scope, payload } => io.record("ChannelNew", |io| {
                self.scope(*scope, io)?;
                self.sort(payload, io)
            }),
            T::Channel {
                input,
                operation,
                payload,
                message,
                alternative,
            } => io.record("Channel", |io| {
                self.identity(*input, io)?;
                self.fact(operation, 1, io)?;
                self.sort(payload, io)?;
                self.maybe(message, io, |s, origin, io| s.origin(origin, io))?;
                self.fact(alternative, 1, io)
            }),
            T::PrepareTaskPacket {
                owner,
                results,
                controls,
                retire,
            } => io.record("PrepareTaskPacket", |io| {
                self.packet_owner(owner, io)?;
                self.fact(retire, 1, io)?;
                io.record("OrderedResults", |io| {
                    for result in results {
                        self.value(result, io)?;
                    }
                    Ok(())
                })?;
                io.record("OrderedResultControls", |io| {
                    for (ordinal, identity) in controls {
                        io.record("ResultControl", |io| {
                            self.fact(ordinal, 1, io)?;
                            self.identity(*identity, io)
                        })?;
                    }
                    Ok(())
                })
            }),
            T::InstallTaskPacket { owner } => {
                io.record("InstallTaskPacket", |io| self.packet_owner(owner, io))
            }
            T::RetainJoinedTaskPacket {
                job,
                scope,
                joined_output,
            } => io.record("RetainJoinedTaskPacket", |io| {
                self.identity(*job, io)?;
                self.scope(*scope, io)?;
                self.identity(*joined_output, io)
            }),
        }
    }
    pub(super) fn transition_result<Env: CpuOriginalAlphaEnvelope>(
        &self,
        value: &control::ControlTransitionResult<Ty, Env>,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        use control::ControlTransitionResult as R;
        match value {
            R::Unit => io.record("Unit", |_| Ok(())),
            R::Identity(identity) => io.record("Identity", |io| self.identity(*identity, io)),
            R::Scope(scope) => io.record("Scope", |io| self.scope(*scope, io)),
            R::Identities(identities) => io.record("OrderedIdentities", |io| {
                for identity in identities {
                    self.identity(*identity, io)?;
                }
                Ok(())
            }),
            R::Unpacked(results) => io.record("Unpacked", |io| self.results(results, io)),
        }
    }
    pub(super) fn executed_transition<Env: CpuOriginalAlphaEnvelope>(
        &self,
        operation: &control::ControlTransition<Ty, UniversalWorker, FrozenSourceData, Env>,
        result: &control::ControlTransitionResult<Ty, Env>,
        equations: &[control::ControlEquation<Ty, UniversalWorker, FrozenSourceData, Env>],
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        io.record("OriginalExecutedControlSemantics", |io| {
            io.record("operation", |io| self.transition(operation, io))?;
            io.record("result", |io| self.transition_result(result, io))?;
            io.record("ordered-equations", |io| {
                for equation in equations {
                    self.equation(equation, io)?;
                }
                Ok(())
            })
        })
    }
}
// BottomCheckedNodes keeps the actual receipt/private namespace authentication
// in its checked log. For semantic snapshots, use canonical transition-map-final972A through the
// SAME actual source freezer/crosswalk as the boundary to map Value->FrozenSourceData
// and typed ids; pass mapped operation/result/equations to executed_transition
// above. CpuOriginalSourceAlpha uses that SAME freezer+types+origin registry.
// NEVER emit action()/before_action()/namespace()/receipt Rc through io.atom.
// Scope/pending/packet sidecar obligations remain separate required node checks.
