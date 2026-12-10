// Integration file check/source_joint_types.rs, a child of template_regions.
// Reuses one structural FrozenRows visitor for traversal, recipes and portable rows.
// Raw Ty values remain lookup keys / typed flexible-symbol identities.
// Original witnesses stay immutable evidence. Sealed source import scopes and
// actual solver namespaces occur only inside typed symbols, never raw atoms.
use super::*;
use o::CpuWholeCallAlpha as _;

#[derive(Clone, Debug)]
pub(crate) struct CpuOriginalJointTypes {
    roots: Vec<Ty>,
    solved: std::sync::Arc<crate::infer::FrozenRows>,
    original: std::sync::Arc<crate::infer::FrozenRows>,
    program: o::CpuSymbolicSourceProgram,
    substitution: crate::infer::FrozenSubstitution,
    interface: std::rc::Rc<CpuOriginalJobInterface>,
    source_keys: std::rc::Rc<WorkerBoundaryFreezer>,
    envelopes: SourceConditionalOrigins,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct CpuOriginalFlexibleSort {
    solver: u64,
    identity: Ty,
}
impl o::CpuWholeCallAlpha for CpuOriginalFlexibleSort {
    fn cpu_alpha(&mut self, io: &mut o::CpuWholeCallAlphaIo<'_>) -> Result<(), o::CursorError> {
        io.symbol("portable-flexible-sort", self)
    }
}
impl o::CpuWholeCallAlpha for crate::infer::FrozenSubstitution {
    fn cpu_alpha(&mut self, io: &mut o::CpuWholeCallAlphaIo<'_>) -> Result<(), o::CursorError> {
        io.symbol("source-frozen-substitution", self)
    }
}
pub(in crate::check::shared_templates) fn cpu_alpha_frozen_sort(
    rows: &crate::infer::FrozenRows,
    index: usize,
    variable_domain: &'static str,
    io: &mut o::CpuWholeCallAlphaIo<'_>,
    depth: usize,
) -> Result<(), o::CursorError> {
    use crate::infer::FrozenSort as K;
    if depth >= 256 {
        return Err(original_joint_cost_fault());
    }
    io.charge(1, 0, 0)?;
    let fact = rows
        .sorts()
        .get(index)
        .ok_or_else(|| original_joint_fault("canonical source sort left its immutable DAG"))?;
    let capabilities = fact.capabilities();
    match fact.kind() {
        K::Ground(ty) => io.record("PortableGroundSort", |io| {
            io.cpu_borrowed_exact(ty, 1, std::mem::size_of_val(ty))?;
            io.cpu_borrowed_exact(&capabilities, 1, std::mem::size_of_val(&capabilities))
        }),
        K::Rigid {
            binder,
            bounds,
            domain,
        } => io.record("PortableRigidSort", |io| {
            io.cpu_borrowed_exact(binder, 1, std::mem::size_of_val(binder))?;
            io.cpu_borrowed_exact(bounds, 1, std::mem::size_of_val(bounds))?;
            io.cpu_borrowed_exact(domain, 1, std::mem::size_of_val(domain))
        }),
        K::Application {
            constructor,
            arguments,
        } => io.record("PortableApplicationSort", |io| {
            io.cpu_borrowed_exact(constructor, 1, std::mem::size_of_val(constructor))?;
            io.cpu_borrowed_exact(&capabilities, 1, std::mem::size_of_val(&capabilities))?;
            for argument in arguments {
                cpu_alpha_frozen_sort(rows, *argument, variable_domain, io, depth + 1)?;
            }
            Ok(())
        }),
        K::Control {
            head,
            reference,
            arguments,
        } => io.record("PortableControlSort", |io| {
            io.cpu_borrowed_exact(head, 1, std::mem::size_of_val(head))?;
            io.cpu_borrowed_exact(reference, 1, std::mem::size_of_val(reference))?;
            for argument in arguments {
                cpu_alpha_frozen_sort(rows, *argument, variable_domain, io, depth + 1)?;
            }
            Ok(())
        }),
        K::Variable { domain, nominal } => io.record("PortableFlexibleSort", |io| {
            io.cpu_borrowed_exact(domain, 1, std::mem::size_of_val(domain))?;
            io.cpu_borrowed_exact(nominal, 1, std::mem::size_of_val(nominal))?;
            io.cpu_borrowed_exact(&capabilities, 1, std::mem::size_of_val(&capabilities))?;
            // identity() is the actual originating solver's representative,
            // NOT this freeze's DAG index. Re-freezes of the same live solver
            // therefore retain all before/after aliases under one Io.
            let mut identity = CpuOriginalFlexibleSort {
                solver: rows.cpu_solver_namespace(),
                identity: fact.identity(),
            };
            io.symbol(variable_domain, &mut identity)
        }),
    }
}
impl CpuOriginalJointTypes {
    pub(in crate::check::shared_templates) fn conditional_origins(
        &self,
    ) -> &SourceConditionalOrigins {
        &self.envelopes
    }
    pub(in crate::check::shared_templates) fn source_keys(&self) -> &WorkerBoundaryFreezer {
        &self.source_keys
    }
    pub(in crate::check::shared_templates) fn require_same_original_job(
        &self,
        other: &Self,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        io.charge(3, 0, 0)?;
        if self.program != other.program
            || !std::rc::Rc::ptr_eq(&self.interface, &other.interface)
            || !std::sync::Arc::ptr_eq(&self.original, &other.original)
        {
            return Err(original_joint_fault(
                "control semantics crossed the registered actual Job or original FrozenRows",
            ));
        }
        Ok(())
    }
    pub(in crate::check::shared_templates) fn copy_cost(
        &self,
    ) -> Result<(usize, usize), o::CursorError> {
        Ok((1, std::mem::size_of::<std::rc::Rc<Self>>()))
    }
    pub(in crate::check::shared_templates) fn cpu_alpha_sort(
        &self,
        ty: Ty,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let mut ordinal = None;
        for (index, actual) in self.roots.iter().enumerate() {
            io.charge(1, 0, 0)?;
            if *actual == ty {
                ordinal = Some(index);
                break;
            }
        }
        let index = *self
            .solved
            .sort_roots()
            .get(ordinal.ok_or_else(|| {
                original_joint_fault("source type was not captured at its actual boundary")
            })?)
            .ok_or_else(|| original_joint_fault("source type capsule omits its solved root"))?;
        cpu_alpha_frozen_sort(&self.solved, index, "portable-flexible-sort", io, 0)
    }
    pub(crate) fn cpu_alpha_binding(
        &self,
        binding: &crate::infer::CpuSymbolicBottomTypeBinding,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        // Authenticity is checked at capture while the original solver exists.
        // This immutable key preserves the original occurrence and projection
        // by structure; it does not certify the occurrence or compare Rc values.
        if !std::sync::Arc::ptr_eq(binding.rows(), &self.original) {
            return Err(original_joint_fault(
                "source type occurrence crosses original FrozenRows",
            ));
        }
        io.record("OriginalProjectedTypeOccurrence", |io| {
            io.borrowed_field(
                "actual-import-scope",
                binding.original().substitution_token(),
            )?;
            let index = binding.original().source_index();
            io.cpu_borrowed_exact(&index, 1, std::mem::size_of::<usize>())?;
            cpu_alpha_frozen_sort(
                &self.original,
                index,
                "original-source-flexible-sort",
                io,
                0,
            )?;
            io.record("OriginalProjection", |io| {
                for projection in binding.projection() {
                    io.cpu_borrowed_exact(projection, 1, std::mem::size_of_val(projection))?;
                }
                Ok(())
            })?;
            self.cpu_alpha_sort(binding.sort(), io)
        })
    }
    pub(crate) fn cpu_alpha_interface(
        &self,
        interface: &CpuOriginalJobInterface,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        io.record("WholeOriginalJobInterface", |io| {
            io.borrowed_field("actual-import-scope", interface.substitution())?;
            let declaration = interface.declaration();
            io.cpu_borrowed_exact(&declaration, 1, std::mem::size_of_val(&declaration))?;
            for (tag, imports) in [
                ("parameters", interface.parameter_imports()),
                ("inputs", interface.input_imports()),
                ("outputs", interface.output_imports()),
            ] {
                io.record(tag, |io| {
                    for original in imports {
                        io.record("OriginalInstantiatedSort", |io| {
                            let index = original.source_index();
                            io.cpu_borrowed_exact(&index, 1, std::mem::size_of::<usize>())?;
                            cpu_alpha_frozen_sort(
                                &self.original,
                                index,
                                "original-source-flexible-sort",
                                io,
                                0,
                            )?;
                            self.cpu_alpha_sort(original.sort(), io)
                        })?;
                    }
                    Ok(())
                })?;
            }
            io.record("original-modes", |io| {
                for mode in interface.modes() {
                    io.cpu_borrowed_exact(mode, 1, std::mem::size_of_val(mode))?;
                }
                Ok(())
            })?;
            io.record("original-result-loans", |io| {
                for relation in interface.relations() {
                    let work = relation
                        .as_ref()
                        .map_or(1, |r| r.path.len().saturating_add(3));
                    io.cpu_borrowed_exact(
                        relation,
                        work,
                        work.checked_mul(64).ok_or_else(original_joint_cost_fault)?,
                    )?;
                }
                Ok(())
            })?;
            io.cpu_borrowed_exact(
                &interface.effects(),
                1,
                std::mem::size_of_val(&interface.effects()),
            )
        })
    }
}
struct CpuOriginalTypeCollector<'a> {
    roots: BTreeSet<Ty>,
    solver: &'a mut Solver,
    budget: &'a mut o::CursorBudget,
    original: &'a std::sync::Arc<crate::infer::FrozenRows>,
    span: Span,
    depth: usize,
}
trait CpuOriginalTypeData {
    fn collect_original_types(
        &self,
        collector: &mut CpuOriginalTypeCollector<'_>,
    ) -> Result<(), Diagnostic>;
}
impl CpuOriginalTypeData for Value {
    fn collect_original_types(
        &self,
        c: &mut CpuOriginalTypeCollector<'_>,
    ) -> Result<(), Diagnostic> {
        c.occurrence(self.ty, self.original_type.as_deref())?;
        if let Data::Record(fields) = &self.data {
            for field in fields {
                c.data(field)?;
            }
        }
        Ok(())
    }
}
impl CpuOriginalTypeData for FrozenSourceData {
    fn collect_original_types(
        &self,
        c: &mut CpuOriginalTypeCollector<'_>,
    ) -> Result<(), Diagnostic> {
        c.occurrence(self.ty, self.original_type.as_deref())?;
        if let FrozenSourceDataKind::Record(fields) = &self.data {
            for field in fields {
                c.data(field)?;
            }
        }
        Ok(())
    }
}
impl CpuOriginalTypeCollector<'_> {
    fn conditional_origins(
        &mut self,
        origins: &SourceConditionalOrigins,
    ) -> Result<(), Diagnostic> {
        origins.visit_types(|item| {
            self.budget
                .charge_metadata(1, 0, 0)
                .map_err(|cause| cursor_error(cause, self.span))?;
            match item {
                SourceConditionalTypeRoot::Binding(binding) => self.binding(binding),
                SourceConditionalTypeRoot::Worker(worker) => self.worker(worker),
            }
        })
    }
    fn root(&mut self, ty: Ty) -> Result<(), Diagnostic> {
        self.budget
            .charge_metadata(1, 0, 0)
            .map_err(|cause| cursor_error(cause, self.span))?;
        if !self.roots.contains(&ty) {
            self.budget
                .charge_metadata(1, 1, std::mem::size_of::<Ty>().saturating_add(64))
                .map_err(|cause| cursor_error(cause, self.span))?;
            self.roots.insert(ty);
        }
        Ok(())
    }
    fn binding(
        &mut self,
        binding: &crate::infer::CpuSymbolicBottomTypeBinding,
    ) -> Result<(), Diagnostic> {
        if !std::sync::Arc::ptr_eq(binding.rows(), self.original) {
            return Err(error(
                "source occurrence crosses original type DAG",
                self.span,
            ));
        }
        self.solver
            .validate_frozen_bottom_binding(binding, self.span)?;
        self.root(binding.sort())
    }
    fn occurrence(
        &mut self,
        ty: Option<Ty>,
        binding: Option<&crate::infer::CpuSymbolicBottomTypeBinding>,
    ) -> Result<(), Diagnostic> {
        if let Some(ty) = ty {
            self.root(ty)?;
        }
        if let Some(binding) = binding {
            self.binding(binding)?;
            if let Some(actual) = ty {
                self.solver.frozen_bottom_type_binding(
                    std::sync::Arc::clone(binding.rows()),
                    *binding.original(),
                    binding.projection(),
                    actual,
                    self.budget,
                    self.span,
                )?;
            }
        }
        Ok(())
    }
    fn data<D: CpuOriginalTypeData>(&mut self, value: &D) -> Result<(), Diagnostic> {
        if self.depth >= 256 {
            return Err(error("source type capture depth exhausted", self.span));
        }
        self.depth += 1;
        let result = value.collect_original_types(self);
        self.depth -= 1;
        result
    }
    fn worker(&mut self, worker: &UniversalWorker) -> Result<(), Diagnostic> {
        for ty in worker
            .parameters
            .iter()
            .chain(&worker.inputs)
            .chain(&worker.outputs)
        {
            self.root(*ty)?;
        }
        Ok(())
    }
    fn pack<D: CpuOriginalTypeData, Env>(
        &mut self,
        value: &control::PendingControlPack<Ty, UniversalWorker, D, Env>,
    ) -> Result<(), Diagnostic> {
        if self.depth >= 256 {
            return Err(error(
                "source packet type capture depth exhausted",
                self.span,
            ));
        }
        self.depth += 1;
        let result = (|| {
            use control::PendingControlPack as P;
            match value {
                P::Input {
                    worker,
                    input_ordinal: _,
                    control_path: _,
                }
                | P::Retired { worker } => self.worker(worker),
                #[cfg(test)]
                P::Conditional { worker, .. } => self.worker(worker),
                P::Captured {
                    worker,
                    slots,
                    controls,
                } => {
                    self.worker(worker)?;
                    for slot in slots {
                        self.root(slot.sort)?;
                        self.data(&slot.value)?;
                        if let Some(guard) = &slot.guard {
                            self.data(guard)?;
                        }
                    }
                    for (_, entry) in controls {
                        self.entry(entry)?;
                    }
                    Ok(())
                }
                P::Completed {
                    worker,
                    results,
                    controls,
                } => {
                    self.worker(worker)?;
                    for value in results {
                        self.data(value)?;
                    }
                    for (_, _, entry) in controls {
                        self.entry(entry)?;
                    }
                    Ok(())
                }
            }
        })();
        self.depth -= 1;
        result
    }
    fn packet<D: CpuOriginalTypeData, Env>(
        &mut self,
        value: &control::ControlPacket<Ty, UniversalWorker, D, Env>,
    ) -> Result<(), Diagnostic> {
        use control::ControlPacket as P;
        match value {
            P::Task(pack) => self.pack(pack),
            P::Endpoint {
                payload,
                channel: _,
            }
            | P::Receive {
                payload,
                channel: _,
            }
            | P::Send {
                payload,
                channel: _,
                message: _,
            } => self.root(*payload),
            P::Error => Ok(()),
        }
    }
    fn entry<D: CpuOriginalTypeData, Env>(
        &mut self,
        value: &control::ControlEntry<Ty, UniversalWorker, D, Env>,
    ) -> Result<(), Diagnostic> {
        self.root(value.sort)?;
        self.packet(&value.packet)
    }
    fn results<Env>(
        &mut self,
        results: &[control::JointControlResult<Ty, Env>],
    ) -> Result<(), Diagnostic> {
        for value in results {
            use control::JointControlResult as R;
            match value {
                R::Data { sort, .. } | R::Borrowed { sort, .. } | R::Recovered { sort, .. } => {
                    self.root(*sort)?
                }
                R::Control { .. } => {}
                #[cfg(test)]
                R::DeclaredControl { sort, .. } => self.root(*sort)?,
            }
        }
        Ok(())
    }
    fn equation<D: CpuOriginalTypeData, Env>(
        &mut self,
        value: &control::ControlEquation<Ty, UniversalWorker, D, Env>,
    ) -> Result<(), Diagnostic> {
        use control::ControlEquation as E;
        match value {
            E::ScopeEnter { .. }
            | E::ScopeExit { .. }
            | E::RetireJob { .. }
            | E::Input { .. }
            | E::Move { .. }
            | E::Borrow { .. } => Ok(()),
            // Conditional origin bindings come from the complete descriptor census;
            // the equality relation itself contains no direct sort handle.
            E::EnvelopeEqual { .. } => Ok(()),
            E::Spawn { pack, .. } | E::Join { pack, .. } => self.pack(pack),
            E::ImportCaptures {
                worker, results, ..
            } => {
                self.worker(worker)?;
                self.results(results)
            }
            #[cfg(test)]
            E::ImportResults { worker, ports, .. } => {
                self.worker(worker)?;
                for port in ports.iter() {
                    self.root(port.sort)?;
                }
                Ok(())
            }
            #[cfg(test)]
            E::MaterializeDeclaredControl { entry, .. } => self.entry(entry),
            E::TaskPacket { before, after, .. } => {
                self.pack(before)?;
                self.pack(after)
            }
            E::Unpack { results, .. } => self.results(results),
            E::Drop { packet, .. } => self.packet(packet),
            E::Channel { outputs, .. } => {
                for (_, entry) in outputs {
                    self.entry(entry)?;
                }
                Ok(())
            }
        }
    }
    fn frozen_boundary(&mut self, value: &FrozenSourceControlBoundary) -> Result<(), Diagnostic> {
        for (_, data) in value.core.graph.data_inputs() {
            self.data(data)?;
        }
        for equation in &value.core.graph.relation().equations {
            self.equation(equation)?;
        }
        for entry in &value.core.graph.relation().outputs {
            self.root(entry.sort)?;
            self.packet(&entry.packet)?;
        }
        for (_, entry) in &value.core.live {
            self.entry(entry)?;
        }
        for (_, _, pack) in &value.core.pending {
            self.pack(pack)?;
        }
        for data in &value.stack {
            self.data(data)?;
        }
        for (_, data) in &value.locals {
            self.data(data)?;
        }
        for (_, data) in &value.messages {
            self.data(data)?;
        }
        for (_, data) in &value.latent {
            self.data(data)?;
        }
        Ok(())
    }
}
impl Lower<'_> {
    pub(in crate::check::shared_templates) fn cpu_capture_original_joint_types(
        &mut self,
        world: &World,
        extra_values: &[&Value],
        span: Span,
    ) -> Result<std::rc::Rc<CpuOriginalJointTypes>, Diagnostic> {
        self.cpu_capture_original_joint_types_for_interfaces(world, extra_values, &[], span)
    }
    pub(in crate::check::shared_templates) fn cpu_capture_original_joint_types_for_interfaces(
        &mut self,
        world: &World,
        extra_values: &[&Value],
        extra_interfaces: &[&CpuOriginalJobInterface],
        span: Span,
    ) -> Result<std::rc::Rc<CpuOriginalJointTypes>, Diagnostic> {
        self.cpu_capture_original_joint_parts(world, extra_values, extra_interfaces, &[], span)
            .map(|(types, _, _, _)| types)
    }
    // Replay passes its EXACT authenticated registered callee Job, not caller cpu_evaluating.
    pub(in crate::check::shared_templates) fn cpu_capture_original_joint_types_for_job(
        &mut self,
        world: &World,
        actual_job: usize,
        extra_values: &[&Value],
        extra_interfaces: &[&CpuOriginalJobInterface],
        span: Span,
    ) -> Result<std::rc::Rc<CpuOriginalJointTypes>, Diagnostic> {
        self.cpu_capture_original_joint_parts_with_keys_for_job(
            world,
            Some(actual_job),
            extra_values,
            extra_interfaces,
            &[],
            &[],
            &[],
            None,
            span,
        )
        .map(|(types, _, _, _)| types)
    }
    pub(super) fn cpu_capture_original_joint_parts(
        &mut self,
        world: &World,
        extra_values: &[&Value],
        extra_interfaces: &[&CpuOriginalJobInterface],
        descriptors: &[std::rc::Rc<crate::infer::CpuSymbolicBottomTypeBinding>],
        span: Span,
    ) -> Result<
        (
            std::rc::Rc<CpuOriginalJointTypes>,
            FrozenSourceControlBoundary,
            CpuOriginalFrozenWorldSidecars,
            std::rc::Rc<WorkerBoundaryFreezer>,
        ),
        Diagnostic,
    > {
        self.cpu_capture_original_joint_parts_with_keys(
            world,
            extra_values,
            extra_interfaces,
            descriptors,
            None,
            span,
        )
    }
    // `shared` is the caller's ONGOING table (portable row before/after/relation share one). The exact world
    // crosswalk is seeded into it, the world, sidecars and extras freeze INTO it (first-use positions are
    // stable, so prefix positions are preserved), and the returned capsule/anchors carry a metered snapshot
    // taken after capture. No second registry exists; `None` seeds a fresh table.
    pub(super) fn cpu_capture_original_joint_parts_with_keys(
        &mut self,
        world: &World,
        extra_values: &[&Value],
        extra_interfaces: &[&CpuOriginalJobInterface],
        descriptors: &[std::rc::Rc<crate::infer::CpuSymbolicBottomTypeBinding>],
        shared: Option<&mut WorkerBoundaryFreezer>,
        span: Span,
    ) -> Result<
        (
            std::rc::Rc<CpuOriginalJointTypes>,
            FrozenSourceControlBoundary,
            CpuOriginalFrozenWorldSidecars,
            std::rc::Rc<WorkerBoundaryFreezer>,
        ),
        Diagnostic,
    > {
        self.cpu_capture_original_joint_parts_with_keys_for_job(
            world,
            None,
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
    pub(super) fn cpu_capture_original_joint_parts_with_keys_for_job(
        &mut self,
        world: &World,
        actual_job: Option<usize>,
        extra_values: &[&Value],
        extra_interfaces: &[&CpuOriginalJobInterface],
        phase_type_values: &[&Value],
        phase_type_roots: &[Ty],
        descriptors: &[std::rc::Rc<crate::infer::CpuSymbolicBottomTypeBinding>],
        shared: Option<&mut WorkerBoundaryFreezer>,
        span: Span,
    ) -> Result<
        (
            std::rc::Rc<CpuOriginalJointTypes>,
            FrozenSourceControlBoundary,
            CpuOriginalFrozenWorldSidecars,
            std::rc::Rc<WorkerBoundaryFreezer>,
        ),
        Diagnostic,
    > {
        let index = actual_job.or(self.cpu_evaluating).ok_or_else(|| {
            error(
                "source type capsule lacks its original registered Job",
                span,
            )
        })?;
        let interface = std::rc::Rc::clone(
            self.jobs
                .get(index)
                .and_then(|job| job.imports.as_ref())
                .ok_or_else(|| {
                    error(
                        "source type capsule lacks exact registered Job imports",
                        span,
                    )
                })?
                .original_interface(),
        );
        if !interface.source_matches(self.source)
            || self.source_root_frame(world, span)?.declaration() != interface.declaration()
        {
            return Err(error(
                "source type capsule crosses its actual original frame or Job",
                span,
            ));
        }
        let original = std::sync::Arc::clone(interface.rows());
        let program = self
            .source_root_frame(world, span)?
            .source_program()
            .clone();
        let substitution = *interface.substitution();
        // Census the SAME actual descriptor session before borrowing solver/budget for collection.
        // Persistent unknown K signatures survive even when all current controls are gone.
        let envelopes = self.cpu_bottom_conditional_origins(world, span)?;
        let session_bindings = self.cpu_bottom_type_bindings(world, span)?;
        let session_sorts = self.cpu_bottom_sort_roots(world, span)?;
        let mut collector = CpuOriginalTypeCollector {
            roots: BTreeSet::new(),
            solver: &mut self.solver,
            budget: &mut self.budget,
            original: &original,
            span,
            depth: 0,
        };
        for import in interface
            .parameter_imports()
            .iter()
            .chain(interface.input_imports())
            .chain(interface.output_imports())
        {
            collector.root(import.sort())?;
        }
        for interface in extra_interfaces {
            if !std::sync::Arc::ptr_eq(interface.rows(), &original) {
                return Err(error(
                    "source port interface crosses original FrozenRows",
                    span,
                ));
            }
            for import in interface
                .parameter_imports()
                .iter()
                .chain(interface.input_imports())
                .chain(interface.output_imports())
            {
                collector.root(import.sort())?;
            }
        }
        for value in world
            .stack
            .iter()
            .chain(world.locals.values())
            .chain(&world.inputs)
            .chain(world.cpu.messages.values())
            .chain(world.cpu.latent.values())
        {
            collector.data(value)?;
        }
        for (_, value) in &world.cpu.source_data_inputs {
            collector.data(value)?;
        }
        for value in extra_values {
            collector.data(*value)?;
        }
        // Prepared helper Values contribute original type structure only. They
        // never enter live source freezing or acquire current owner coordinates.
        for value in phase_type_values {
            collector.data(*value)?;
        }
        for sort in phase_type_roots {
            collector.root(*sort)?;
        }
        for entry in world.cpu.live.values() {
            collector.entry(entry)?;
        }
        for equation in &world.cpu.equations {
            collector.equation(equation)?;
        }
        for (_, pack) in world.cpu.pending.values() {
            collector.pack(pack)?;
        }
        if let Some(entry) = &world.cpu.external_job_entry {
            collector.frozen_boundary(&entry.boundary)?;
            collector.conditional_origins(&entry.envelopes)?;
        }
        for binding in descriptors.iter().chain(&session_bindings) {
            collector.binding(binding)?;
        }
        for sort in session_sorts {
            collector.root(sort)?;
        }
        let count = collector.roots.len();
        collector
            .budget
            .charge_metadata(
                count.saturating_add(1),
                count,
                count
                    .checked_mul(std::mem::size_of::<Ty>())
                    .ok_or_else(|| error("source type capsule roots overflow", span))?,
            )
            .map_err(|cause| cursor_error(cause, span))?;
        let roots = collector.roots.into_iter().collect::<Vec<_>>();
        let solved = self
            .solver
            .freeze_rows(&[], &roots, &mut self.budget, span)?;
        let (source, sidecars, source_keys) = match shared {
            Some(keys) => {
                self.seed_boundary_keys(keys, world, span)?;
                let (source, sidecars) =
                    self.cpu_freeze_joint_boundary_into(world, extra_values, keys, span)?;
                let (units, bytes) = keys.copy_cost();
                self.cpu_charge_joint_capsule(units, bytes, span)?;
                (source, sidecars, std::rc::Rc::new(keys.clone()))
            }
            None => {
                let mut keys = self.seeded_boundary_keys(world, span)?;
                let (source, sidecars) =
                    self.cpu_freeze_joint_boundary_into(world, extra_values, &mut keys, span)?;
                let (units, bytes) = keys.copy_cost();
                self.cpu_charge_joint_capsule(units, bytes, span)?;
                (source, sidecars, std::rc::Rc::new(keys))
            }
        };
        let types = std::rc::Rc::new(CpuOriginalJointTypes {
            roots,
            solved: std::sync::Arc::new(solved),
            original,
            program,
            substitution,
            interface,
            envelopes,
            source_keys: std::rc::Rc::clone(&source_keys),
        });
        Ok((types, source, sidecars, source_keys))
    }
}
impl Lower<'_> {
    fn cpu_freeze_joint_boundary_into(
        &mut self,
        world: &World,
        extra_values: &[&Value],
        keys: &mut WorkerBoundaryFreezer,
        span: Span,
    ) -> Result<(FrozenSourceControlBoundary, CpuOriginalFrozenWorldSidecars), Diagnostic> {
        let source = self.cpu_freeze_control_boundary(world, keys, span)?;
        let sidecars = self.cpu_original_world_sidecars(world, extra_values, keys, span)?;
        Ok((source, sidecars))
    }
    // Charged BEFORE the capsule shares or clones the table.
    fn cpu_charge_joint_capsule(
        &mut self,
        units: usize,
        bytes: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.budget
            .charge_metadata(
                units.saturating_add(3),
                units.saturating_add(3),
                std::mem::size_of::<CpuOriginalJointTypes>()
                    .saturating_add(std::mem::size_of::<crate::infer::FrozenRows>())
                    .saturating_add(bytes)
                    .saturating_add(6 * std::mem::size_of::<usize>()),
            )
            .map_err(|cause| cursor_error(cause, span))
    }
}
#[derive(Clone, Debug)]
pub(crate) struct CpuOriginalSourceValueMetadata {
    value: FrozenSourceData,
    keys: std::rc::Rc<WorkerBoundaryFreezer>,
    types: std::rc::Rc<CpuOriginalJointTypes>,
    envelopes: SourceConditionalOrigins,
}
impl CpuOriginalSourceValueMetadata {
    pub(in crate::check::shared_templates) fn cpu_alpha(
        &self,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        // The key table came from the same actual world boundary freezer.
        // Visit ONLY selected value metadata. Actual typed symbols re-intern
        // in the caller's Io; never independently normalize this port.
        CpuOriginalSourceAlpha {
            keys: &self.keys,
            types: &self.types,
            envelopes: &self.envelopes,
        }
        .value(&self.value, io)
    }
}
impl Lower<'_> {
    pub(in crate::check::shared_templates) fn cpu_capture_original_source_value_metadata(
        &mut self,
        world: &World,
        value: &Value,
        types: std::rc::Rc<CpuOriginalJointTypes>,
        span: Span,
    ) -> Result<std::rc::Rc<CpuOriginalSourceValueMetadata>, Diagnostic> {
        // The capsule owns the selected exact callee import scope; caller cpu_evaluating is irrelevant
        // during whole-helper replay. Its actual source frame must still name that original Job.
        let frame = self.source_root_frame(world, span)?;
        if !types.interface.source_matches(self.source)
            || types.interface.substitution() != &types.substitution
            || frame.declaration() != types.interface.declaration()
            || frame.source_program() != &types.program
        {
            return Err(error(
                "source value semantic capsule crosses its actual original world type context",
                span,
            ));
        }
        let envelopes = types.conditional_origins().clone();
        let keys = std::rc::Rc::clone(&types.source_keys);
        let value = cpu_freeze_source_value_readonly(value, &keys, &mut self.budget, span)?;
        let bytes = std::mem::size_of::<CpuOriginalSourceValueMetadata>()
            .checked_add(2 * std::mem::size_of::<usize>())
            .ok_or_else(|| error("source value semantic capsule metadata overflow", span))?;
        self.budget
            .charge_metadata(1, 1, bytes)
            .map_err(|cause| cursor_error(cause, span))?;
        Ok(std::rc::Rc::new(CpuOriginalSourceValueMetadata {
            value,
            keys,
            types,
            envelopes,
        }))
    }
}

// Focused insertion in source_joint_types.rs (or its child module using super::*).
// Borrowed adapter to the EXISTING whole-world source freezer convention.
// It cannot allocate an identity, add an anchor, seed a registry or issue proof.
pub(super) fn cpu_freeze_source_value_readonly(
    value: &Value,
    keys: &WorkerBoundaryFreezer,
    budget: &mut o::CursorBudget,
    span: Span,
) -> Result<FrozenSourceData, Diagnostic> {
    struct Readonly<'a> {
        keys: &'a WorkerBoundaryFreezer,
        budget: &'a mut o::CursorBudget,
        span: Span,
    }
    impl Readonly<'_> {
        fn index(&mut self, map: &BTreeMap<u64, usize>, key: u64) -> Result<usize, Diagnostic> {
            // Account ordered-map comparisons without unmetered logarithms.
            self.budget
                .charge_metadata(map.len().saturating_add(1), 0, 0)
                .map_err(|cause| cursor_error(cause, self.span))?;
            map.get(&key).copied().ok_or_else(|| {
                error(
                    "selected source metadata is absent from its actual world freezer",
                    self.span,
                )
            })
        }
        fn control(&mut self, key: ControlIdentity) -> Result<ControlIdentity, Diagnostic> {
            self.budget
                .charge_metadata(
                    self.keys.control.identity_keys().len().saturating_add(1),
                    0,
                    0,
                )
                .map_err(|cause| cursor_error(cause, self.span))?;
            self.keys
                .control
                .identity_keys()
                .get(&key)
                .copied()
                .ok_or_else(|| {
                    error(
                        "selected control is absent from its actual world freezer",
                        self.span,
                    )
                })
        }
        fn region(&mut self, key: Region) -> Result<usize, Diagnostic> {
            self.budget
                .charge_metadata(self.keys.regions.len().saturating_add(1), 0, 0)
                .map_err(|cause| cursor_error(cause, self.span))?;
            self.keys.regions.get(&key).copied().ok_or_else(|| {
                error(
                    "selected logical region is absent from its actual world freezer",
                    self.span,
                )
            })
        }
        fn binding(&mut self, key: &o::CpuProducerInstance) -> Result<usize, Diagnostic> {
            for (index, actual) in self.keys.logical_bindings.iter().enumerate() {
                self.budget
                    .charge_metadata(
                        actual
                            .cpu_alpha_comparison_work()
                            .map_err(|cause| cursor_error(cause, self.span))?,
                        0,
                        0,
                    )
                    .map_err(|cause| cursor_error(cause, self.span))?;
                if actual == key {
                    return Ok(index);
                }
            }
            Err(error(
                "selected logical binding is absent from its actual world freezer",
                self.span,
            ))
        }
        fn logical_loan(
            &mut self,
            key: Option<&o::CpuLogicalLoanKey>,
        ) -> Result<Option<usize>, Diagnostic> {
            let Some(key) = key else {
                return Ok(None);
            };
            for (index, actual) in self.keys.logical_loans.iter().enumerate() {
                // Logical loan keys are pointer-identity tokens: one comparison step each.
                self.budget
                    .charge_metadata(1, 0, 0)
                    .map_err(|cause| cursor_error(cause, self.span))?;
                if actual == key {
                    return Ok(Some(index));
                }
            }
            Err(error(
                "selected logical loan is absent from its actual world freezer",
                self.span,
            ))
        }
        fn bottom_metadata(
            &mut self,
            key: &Option<o::CpuSymbolicBottomMetadata>,
        ) -> Result<Option<usize>, Diagnostic> {
            let Some(key) = key else {
                return Ok(None);
            };
            // Ordered-map comparisons are charged by registry size, never by an unmetered logarithm.
            self.budget
                .charge_metadata(self.keys.bottom.metadata.len().saturating_add(1), 0, 0)
                .map_err(|cause| cursor_error(cause, self.span))?;
            self.keys.bottom.metadata.get(key).copied().map(Some)
                .ok_or_else(|| error("selected descriptor metadata token is absent from its actual world freezer", self.span))
        }
        fn bottom_root(
            &mut self,
            key: &Option<o::CpuSymbolicBottomLogicalRoot>,
        ) -> Result<Option<usize>, Diagnostic> {
            let Some(key) = key else {
                return Ok(None);
            };
            self.budget
                .charge_metadata(
                    self.keys
                        .bottom
                        .resolved
                        .len()
                        .saturating_add(self.keys.bottom.references.len())
                        .saturating_add(2),
                    0,
                    0,
                )
                .map_err(|cause| cursor_error(cause, self.span))?;
            let reference = self.keys.bottom.resolved.get(key).ok_or_else(|| {
                error(
                    "selected descriptor logical root was not resolved by its actual ledger",
                    self.span,
                )
            })?;
            self.keys.bottom.references.get(reference).copied().map(Some)
                .ok_or_else(|| error("selected descriptor logical reference is absent from its actual world freezer", self.span))
        }
        fn logical(
            &mut self,
            root: &o::CpuSymbolicValueRoot,
        ) -> Result<FrozenSourceLogicalRoot, Diagnostic> {
            let binding = self.binding(root.binding())?;
            let loan = self.logical_loan(root.loan())?;
            let region = self.region(root.binding_context().region())?;
            let mut parents = Vec::new();
            let mut parent = root.parent();
            while let Some(root) = parent {
                if parents.len() >= 256 {
                    return Err(error(
                        "selected logical ancestor metadata depth exhausted",
                        self.span,
                    ));
                }
                parents.try_reserve(1).map_err(|_| {
                    error(
                        "selected logical ancestor metadata reservation failed",
                        self.span,
                    )
                })?;
                parents.push((
                    self.binding(root.binding())?,
                    self.logical_loan(root.loan())?,
                    root.mode(),
                    self.region(root.binding_context().region())?,
                ));
                parent = root.parent();
            }
            Ok(FrozenSourceLogicalRoot {
                binding,
                loan,
                mode: root.mode(),
                region,
                parents,
            })
        }
        fn payload(
            &mut self,
            key: &PayloadKey,
        ) -> Result<(usize, usize, Vec<LoanPathStep>), Diagnostic> {
            Ok((
                self.index(self.keys.control.data_keys(), u64::from(key.root.0))?,
                self.index(self.keys.control.storage_keys(), key.birth)?,
                key.path.clone(),
            ))
        }
        fn inherited(value: &Value, root: Term) -> Option<&o::CpuInheritedOrigin> {
            if value.root == root
                && let Some(logical) = &value.aggregate_root
                && let o::CpuSymbolicProducerInput::Entry {
                    coordinate: o::CpuSymbolicEntryCoordinate::Inherited(origin),
                    ..
                } = logical.input()
            {
                return Some(origin);
            }
            match &value.data {
                Data::Leaf(leaf) if value.root == root => leaf.inherited_origin.as_ref(),
                Data::Record(fields) => {
                    fields.iter().find_map(|field| Self::inherited(field, root))
                }
                Data::Copy | Data::Leaf(_) | Data::Control(_) => None,
            }
        }
        fn value(&mut self, value: &Value, depth: usize) -> Result<FrozenSourceData, Diagnostic> {
            if depth >= 256 {
                return Err(error(
                    "selected source metadata nesting exhausted",
                    self.span,
                ));
            }
            let Value {
                ty,
                original_type,
                data,
                aggregate_root,
                bottom_metadata,
                bottom_aggregate_root,
                named,
                scalar,
                root,
                selection,
            } = value;
            let root = match root {
                Term::Known(Lifetime::CpuCapture(_)) => FrozenSourceRoot::Inherited(
                    Self::inherited(value, value.root).cloned().ok_or_else(|| {
                        error(
                            "selected source metadata lost its exact inherited root coordinate",
                            self.span,
                        )
                    })?,
                ),
                Term::Known(lifetime) => FrozenSourceRoot::Known(*lifetime),
                Term::Pending => FrozenSourceRoot::Pending,
            };
            let logical = aggregate_root
                .as_ref()
                .map(|root| self.logical(root))
                .transpose()?;
            let data = match data {
                Data::Copy => FrozenSourceDataKind::Copy,
                Data::Record(fields) => {
                    let mut frozen = Vec::new();
                    frozen.try_reserve_exact(fields.len()).map_err(|_| {
                        error(
                            "selected source record metadata reservation failed",
                            self.span,
                        )
                    })?;
                    for field in fields {
                        frozen.push(self.value(field, depth + 1)?);
                    }
                    FrozenSourceDataKind::Record(frozen)
                }
                Data::Control(value) => FrozenSourceDataKind::Control(ControlValue {
                    identity: value.identity.map(|id| self.control(id)).transpose()?,
                    alternative: value.alternative,
                    pending: value.pending.map(|id| self.control(id)).transpose()?,
                }),
                Data::Leaf(leaf) => {
                    // Live lens authority remains with Value/Recipe, never in the pure semantic row.
                    let Leaf {
                        place,
                        loan,
                        origin,
                        inherited_origin,
                        source_lens: _,
                        slot,
                        copy,
                        pin,
                        payload_chain,
                        grounded,
                    } = leaf;
                    let mut chain = Vec::new();
                    chain.try_reserve_exact(payload_chain.len()).map_err(|_| {
                        error(
                            "selected payload ancestry metadata reservation failed",
                            self.span,
                        )
                    })?;
                    for link in payload_chain {
                        chain.push((link.path.clone(), self.payload(&link.key)?));
                    }
                    FrozenSourceDataKind::Leaf {
                        place: self.index(self.keys.control.data_keys(), u64::from(place.0))?,
                        loan: loan
                            .map(|loan| {
                                self.index(self.keys.control.loan_keys(), u64::from(loan.0))
                            })
                            .transpose()?,
                        origin: origin
                            .as_ref()
                            .map(|origin| {
                                Ok::<_, Diagnostic>((
                                    origin.input,
                                    self.index(
                                        self.keys.control.data_keys(),
                                        u64::from(origin.root.0),
                                    )?,
                                    origin.path.clone(),
                                    origin.permission,
                                ))
                            })
                            .transpose()?,
                        inherited_origin: inherited_origin.clone(),
                        slot: *slot,
                        copy: *copy,
                        pin: pin.as_ref().map(|key| self.payload(key)).transpose()?,
                        payload_chain: chain,
                        grounded: *grounded,
                    }
                }
            };
            let bottom_metadata = self.bottom_metadata(bottom_metadata)?;
            let bottom_aggregate_root = self.bottom_root(bottom_aggregate_root)?;
            Ok(FrozenSourceData {
                ty: *ty,
                original_type: original_type.clone(),
                data,
                logical,
                bottom_metadata,
                bottom_aggregate_root,
                named: *named,
                scalar: scalar
                    .map(|scalar| self.index(self.keys.control.scalar_keys(), scalar))
                    .transpose()?,
                root,
                selection: selection.clone(),
            })
        }
    }
    let units = value.count();
    budget
        .charge_metadata(
            units,
            units,
            units
                .checked_mul(256)
                .ok_or_else(|| error("selected source metadata copy overflow", span))?,
        )
        .map_err(|cause| cursor_error(cause, span))?;
    Readonly { keys, budget, span }.value(value, 0)
}

impl CpuOriginalJointTypes {
    pub(in crate::check::shared_templates) fn require_original_call_job(
        &self,
        interface: &std::rc::Rc<CpuOriginalJobInterface>,
        budget: &mut o::CursorBudget,
    ) -> Result<(), o::CursorError> {
        budget.charge_metadata(1, 0, 0)?;
        if !std::rc::Rc::ptr_eq(&self.interface, interface) {
            return Err(o::CursorError {
                code: "O107",
                message:
                    "whole source call observation uses another exact original Job/import scope"
                        .into(),
            });
        }
        Ok(())
    }
}

impl CpuOriginalSourceValueMetadata {
    pub(in crate::check::shared_templates) fn original_type(
        &self,
    ) -> Option<&std::rc::Rc<crate::infer::CpuSymbolicBottomTypeBinding>> {
        self.value.original_type.as_ref()
    }
    pub(in crate::check::shared_templates) fn same_call_sort_and_selection(
        &self,
        other: &Self,
        budget: &mut o::CursorBudget,
    ) -> Result<bool, o::CursorError> {
        let work = self
            .value
            .selection
            .as_ref()
            .map_or(1, |shape| shape.count())
            .checked_add(
                other
                    .value
                    .selection
                    .as_ref()
                    .map_or(1, |shape| shape.count()),
            )
            .ok_or_else(|| o::CursorError {
                code: "O300",
                message: "source call selected metadata comparison work overflow".into(),
            })?;
        budget.charge_metadata(work, 0, 0)?;
        Ok(self.value.ty == other.value.ty
            && self.value.original_type == other.value.original_type
            && self.value.selection == other.value.selection)
    }
}

impl CpuOriginalSourceValueMetadata {
    pub(in crate::check::shared_templates) fn cpu_alpha_with_native_transport(
        &self,
        native: &CpuSymbolicNativeSourceCallValueKind,
        supplied: &CpuOriginalJointTypes,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        self.types.require_same_original_job(supplied, io)?;
        CpuOriginalSourceAlpha {
            keys: &self.keys,
            types: &self.types,
            envelopes: &self.envelopes,
        }
        .value_with_native_transport(&self.value, native, io)
    }
}
