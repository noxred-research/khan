//! Checked execution owns code on the caller thread and builds each native
//! invocation on a dedicated stack. Writers never cross the thread boundary.
use super::{Generation, LeafJit, error};
use crate::{
    CheckedProgram, Diagnostic, Span,
    ast::Type,
    check::Signature,
    eval::{RunLimits, Value},
};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

#[path = "jit_cache.rs"]
mod cache;

pub struct ScalarJit {
    loader: LeafJit,
    incremental: RefCell<Option<IncrementalState>>,
    object_cache: Option<cache::PrivateObjectCache>,
    cache_diagnostics: RefCell<Vec<Diagnostic>>,
}
struct IncrementalState {
    catalog: Rc<crate::jit_incremental::PlannerCatalog>,
    bodies: BTreeMap<String, BodyBinding>,
    entries: BTreeMap<String, NativeEntry>,
}
#[derive(Clone)]
struct BodyBinding {
    owner: Rc<Generation>,
    address: u64,
    signature: Rc<Signature>,
    // The exact checked records stay immutable for the lifetime of their code.
    catalog: Rc<crate::jit_incremental::PlannerCatalog>,
}
#[derive(Clone)]
struct NativeEntry {
    owner: Rc<Generation>,
    signature: Rc<Signature>,
    call: super::CheckedCall,
}
/// Logical compilation observations, not machine-code size or timing metrics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IncrementalStats {
    pub compiled_functions: usize,
    pub reused_functions: usize,
    pub created_batches: usize,
    pub compacted: bool,
    pub object_cache_hit: bool,
    pub object_cache_published: bool,
}
impl ScalarJit {
    pub(crate) fn take_terminal_diagnostics(&self) -> Vec<Diagnostic> {
        self.loader.take_terminal_diagnostics()
    }
    #[cfg(test)]
    pub(crate) fn inject_terminal_diagnostic(&self, diagnostic: Diagnostic) {
        self.loader.accounting.record_terminal(diagnostic);
    }
    pub fn load_pinned_local_llvm() -> Result<Self, Diagnostic> {
        Ok(Self {
            loader: LeafJit::load_pinned_local_llvm()?,
            incremental: RefCell::new(None),
            object_cache: None,
            cache_diagnostics: RefCell::new(Vec::new()),
        })
    }
    /// Enable a local private executable-object cache explicitly. Ownership and
    /// permissions are checked before the loader accepts any cached bytes.
    pub fn load_pinned_local_llvm_with_cache(path: &std::path::Path) -> Result<Self, Diagnostic> {
        let cache = cache::PrivateObjectCache::open(path)?;
        let mut jit = Self::load_pinned_local_llvm()?;
        jit.object_cache = Some(cache);
        Ok(jit)
    }
    pub fn take_cache_diagnostics(&self) -> Vec<Diagnostic> {
        std::mem::take(&mut *self.cache_diagnostics.borrow_mut())
    }
    fn record_cache_diagnostic(&self, diagnostic: Diagnostic) {
        let diagnostic = if diagnostic.code == "J004" {
            diagnostic
        } else {
            Diagnostic::new(
                "J004",
                format!("{}: {}", diagnostic.code, diagnostic.message),
                diagnostic.span,
            )
        };
        let mut pending = self.cache_diagnostics.borrow_mut();
        if pending.len() < 31 {
            pending.push(diagnostic);
        } else if pending.len() == 31 {
            pending.push(Diagnostic::new(
                "J004",
                "cache diagnostic allowance exhausted",
                Span::default(),
            ));
        }
    }
    pub fn live_generations(&self) -> usize {
        self.loader.live_generations()
    }
    pub fn take_cleanup_diagnostics(&self) -> Vec<Diagnostic> {
        self.loader.take_cleanup_diagnostics()
    }
    pub fn compile(
        &self,
        program: &CheckedProgram,
        entry: &str,
    ) -> Result<NativeFunction, Diagnostic> {
        self.require_engine_slot()?;
        self.admit(program)?;
        let ir = crate::native::emit_checked_llvm(program, entry)?;
        self.install(program, entry, ir, Vec::new())
    }
    /// Package entry authority is an original public root declaration or main.
    /// A flattened program alone cannot grant access to a private module entry.
    pub fn compile_package(
        &self,
        package: &crate::modules::CheckedPackage,
        name: &str,
    ) -> Result<NativeFunction, Diagnostic> {
        self.require_engine_slot()?;
        self.admit(package.program())?;
        if package.sources().len() > 64 || package.sources().iter().any(|s| s.id.len() > 512) {
            return Err(error("native diagnostic origin allowance exhausted"));
        }
        let symbol = package
            .symbols()
            .iter()
            .find(|symbol| {
                symbol.source_id == package.root()
                    && symbol.name == name
                    && !symbol.foreign
                    && (symbol.public || name == "main")
            })
            .ok_or_else(|| error("native package entry is not an authorized root declaration"))?;
        let program = package.program();
        if name != "main"
            && package.exported_symbol(package.root(), name) != Some(symbol.internal_name.as_str())
        {
            return Err(error("native package public entry authority mismatch"));
        }
        if program.generics().is_some_and(|p| {
            p.instances()
                .iter()
                .any(|i| i.symbol() == symbol.internal_name)
        }) {
            return Err(error(
                "generated instances cannot become native package entries",
            ));
        }
        if !program.signatures().contains_key(&symbol.internal_name) {
            return Err(error("source template has no concrete native entry"));
        }
        let physical = program
            .program()
            .functions
            .iter()
            .find(|f| f.name == symbol.internal_name)
            .ok_or_else(|| error("source template has no concrete native function"))?;
        let ir = crate::native::emit_checked_verified_llvm(
            program,
            &symbol.internal_name,
            physical.span,
        )?;
        let origins = package
            .sources()
            .iter()
            .map(|s| Origin {
                id: s.id.clone(),
                span: s.virtual_span,
                local_offset: 0,
            })
            .collect();
        self.install(program, &symbol.internal_name, ir, origins)
    }
    fn admit(&self, program: &CheckedProgram) -> Result<(), Diagnostic> {
        crate::jit_metadata::admit(program)
    }
    fn require_engine_slot(&self) -> Result<(), Diagnostic> {
        if self.live_generations() >= super::MAX_GENERATIONS {
            Err(error("retained ORC generation limit exhausted"))
        } else {
            Ok(())
        }
    }
    pub fn compile_generation(
        &self,
        program: &CheckedProgram,
    ) -> Result<NativeGeneration, Diagnostic> {
        // Even an exact cache hit must pass the complete checked-source,
        // resource, foreign and logical-expansion gates first.
        crate::native::admit_checked_batch_candidate(program)?;
        if program.jit_leaf_module_origin {
            return Err(error(
                "native source generation requires standalone source authority",
            ));
        }
        let catalog = Rc::new(crate::jit_incremental::PlannerCatalog::from_checked(
            program,
            &self.loader.api.compatibility_bytes(),
        )?);
        let previous = self.incremental.borrow();
        let plan = crate::jit_incremental::plan_update(
            previous.as_ref().map(|state| state.catalog.as_ref()),
            &catalog,
        )?;
        debug_assert!(catalog.key_bytes <= 4 * 1024 * 1024);
        debug_assert!(catalog.work <= 262_144 && plan.work <= 262_144);
        debug_assert!(
            plan.removed
                .iter()
                .all(|name| !catalog.records.contains_key(name))
        );
        debug_assert!(plan.sccs.iter().all(|component| {
            component.is_disjoint(&plan.dirty) || component.is_subset(&plan.dirty)
        }));
        // Shared row tables, active-arm glue and cleanup callbacks form one
        // artifact. Never bind a changed row contract to an older code batch.
        let whole_shared_artifact =
            program.profile().is_shared() && (!plan.dirty.is_empty() || !plan.removed.is_empty());
        let planned_reuse = if whole_shared_artifact {
            0
        } else {
            plan.reused.len()
        };
        let mut definitions = if whole_shared_artifact {
            catalog.records.keys().cloned().collect()
        } else {
            plan.dirty
        };
        let mut compacted = false;
        if !definitions.is_empty() {
            // Compact while the eighth slot is available for atomic overlap.
            // Detached handles and quarantines are still charged by the loader.
            let mut closure = BTreeSet::new();
            if let Some(state) = previous.as_ref() {
                for body in state.bodies.values() {
                    closure.extend(body.owner.dependency_closure_ids()?);
                }
            }
            if closure.len() >= super::MAX_GENERATIONS - 1 {
                definitions = catalog.records.keys().cloned().collect();
                compacted = true;
            }
            self.require_engine_slot()?;
        }
        let mut candidate =
            IncrementalState::reuse_from(catalog, previous.as_ref(), &definitions, program)?;
        let cache_result = if !definitions.is_empty() {
            candidate.materialize(self, program, &definitions)?
        } else {
            (false, false)
        };
        let batches = owned_batches(&candidate.bodies);
        for batch in &batches {
            batch.ensure_healthy()?;
        }
        let result = NativeGeneration {
            _batches: batches,
            entries: candidate.entries.clone(),
            frame_values: frame_values(program),
            stats: IncrementalStats {
                compiled_functions: if cache_result.0 { 0 } else { definitions.len() },
                reused_functions: if cache_result.0 { definitions.len() } else { 0 }
                    + if compacted { 0 } else { planned_reuse },
                created_batches: usize::from(!definitions.is_empty()),
                compacted,
                object_cache_hit: cache_result.0,
                object_cache_published: cache_result.1,
            },
        };
        drop(previous);
        let retired = self.incremental.replace(Some(candidate));
        drop(retired);
        Ok(result)
    }
    /// Release the current comparison/code cache. Detached handles keep their
    /// batches and dependencies charged until their final release.
    pub fn clear_incremental_cache(&self) {
        let retired = self.incremental.take();
        drop(retired);
    }
    /// Explicit whole-generation rollback path with no incremental reuse.
    pub fn compile_generation_full(
        &self,
        program: &CheckedProgram,
    ) -> Result<NativeGeneration, Diagnostic> {
        self.admit(program)?;
        if program.jit_leaf_module_origin {
            return Err(error(
                "native source generation requires standalone source authority",
            ));
        }
        let entries: Vec<_> = program
            .program()
            .functions
            .iter()
            .filter(|f| {
                f.signature_origin != crate::ast::SignatureOrigin::Specialized
                    && !program
                        .generics()
                        .is_some_and(|p| p.instances().iter().any(|i| i.symbol() == f.name))
                    && program
                        .signatures()
                        .get(&f.name)
                        .is_some_and(|s| s.inputs.iter().chain(&s.outputs).all(|t| t.is_scalar()))
            })
            .map(|f| (f.name.clone(), f.span))
            .collect();
        if !entries.is_empty() && self.live_generations() >= super::MAX_GENERATIONS {
            return Err(error("retained ORC generation limit exhausted"));
        }
        let ir = crate::native::emit_checked_generation_llvm(program, &entries)?;
        let Some((first, _)) = entries.first() else {
            return Ok(NativeGeneration {
                _batches: Vec::new(),
                entries: Default::default(),
                frame_values: 0,
                stats: IncrementalStats::default(),
            });
        };
        let generation = Rc::new(Generation::create_with_abi(
            self.loader.api.clone(),
            self.loader.accounting.clone(),
            &ir,
            &crate::native::checked_wrapper_symbol(first),
            true,
        )?);
        let mut callable = std::collections::BTreeMap::new();
        for (name, _) in entries {
            let address = generation.lookup(&crate::native::checked_wrapper_symbol(&name))?;
            let call =
                unsafe { std::mem::transmute::<usize, super::CheckedCall>(address as usize) };
            let signature = program
                .signatures()
                .get(&name)
                .ok_or_else(|| error("native generation entry signature missing"))?;
            callable.insert(
                name,
                NativeEntry {
                    owner: generation.clone(),
                    signature: Rc::new(signature.clone()),
                    call,
                },
            );
        }
        Ok(NativeGeneration {
            _batches: vec![generation],
            entries: callable,
            frame_values: frame_values(program),
            stats: IncrementalStats {
                compiled_functions: program.typed_ir.program().functions.len(),
                created_batches: 1,
                ..Default::default()
            },
        })
    }
    fn install(
        &self,
        program: &CheckedProgram,
        entry: &str,
        ir: String,
        origins: Vec<Origin>,
    ) -> Result<NativeFunction, Diagnostic> {
        if self.live_generations() >= super::MAX_GENERATIONS {
            return Err(error("retained ORC generation limit exhausted"));
        }
        if ir.len() > 16 * 1024 * 1024 {
            return Err(error("checked native IR allowance exhausted"));
        }
        let signature = program
            .signatures()
            .get(entry)
            .ok_or_else(|| error("missing native entry signature"))?;
        if signature.inputs.len() + signature.outputs.len() > 32
            || signature
                .inputs
                .iter()
                .chain(&signature.outputs)
                .any(|t| !t.is_scalar())
        {
            return Err(error(
                "native external entry requires bounded scalar arguments and results",
            ));
        }
        let frame_values = frame_values(program);
        let generation = Generation::create_with_abi(
            self.loader.api.clone(),
            self.loader.accounting.clone(),
            &ir,
            "khan_jit_entry",
            true,
        )?;
        let call = generation
            .checked_call
            .ok_or_else(|| error("missing checked entry ABI"))?;
        Ok(NativeFunction {
            generation: Some(Rc::new(generation)),
            signature: Rc::new(signature.clone()),
            origins: Rc::new(origins),
            frame_values,
            call,
        })
    }
}

fn frame_values(program: &CheckedProgram) -> usize {
    program
        .typed_ir
        .program()
        .functions
        .iter()
        .map(|f| {
            f.blocks
                .iter()
                .map(|b| {
                    b.parameters.len()
                        + b.instructions
                            .iter()
                            .map(|i| i.kind.outputs().len())
                            .sum::<usize>()
                })
                .sum::<usize>()
        })
        .max()
        .unwrap_or(0)
}
impl IncrementalState {
    fn reuse_from(
        catalog: Rc<crate::jit_incremental::PlannerCatalog>,
        previous: Option<&Self>,
        definitions: &BTreeSet<String>,
        program: &CheckedProgram,
    ) -> Result<Self, Diagnostic> {
        let mut bodies = BTreeMap::new();
        let mut entries = BTreeMap::new();
        for (name, record) in &catalog.records {
            if definitions.contains(name) {
                continue;
            }
            let state = previous
                .as_ref()
                .ok_or_else(|| error("incremental reuse base missing"))?;
            let body = state
                .bodies
                .get(name)
                .ok_or_else(|| error("incremental retained body missing"))?;
            let retained = body
                .catalog
                .records
                .get(name)
                .ok_or_else(|| error("incremental retained record missing"))?;
            if retained.hash != record.hash
                || retained.bytes != record.bytes
                || retained.callees != record.callees
                || retained.entry_eligible != record.entry_eligible
                || retained.source_span != record.source_span
                || program.signatures().get(name) != Some(body.signature.as_ref())
            {
                return Err(error("incremental retained body contract mismatch"));
            }
            body.owner.ensure_healthy()?;
            bodies.insert(name.clone(), body.clone());
            if record.entry_eligible {
                let entry = state
                    .entries
                    .get(name)
                    .ok_or_else(|| error("incremental retained wrapper missing"))?;
                entry.owner.ensure_healthy()?;
                entries.insert(name.clone(), entry.clone());
            }
        }
        Ok(Self {
            catalog,
            bodies,
            entries,
        })
    }
    fn materialize(
        &mut self,
        jit: &ScalarJit,
        program: &CheckedProgram,
        definitions: &BTreeSet<String>,
    ) -> Result<(bool, bool), Diagnostic> {
        let selected_entries: Vec<_> = definitions
            .iter()
            .filter_map(|name| {
                let record = &self.catalog.records[name];
                record
                    .entry_eligible
                    .then(|| (name.clone(), record.source_span))
            })
            .collect();
        let external: BTreeSet<_> = definitions
            .iter()
            .flat_map(|name| &self.catalog.records[name].callees)
            .filter(|name| !definitions.contains(*name))
            .collect();
        let mut bindings = Vec::new();
        let mut dependencies = Vec::new();
        for name in external {
            let body = self
                .bodies
                .get(name)
                .ok_or_else(|| error("incremental stable dependency missing"))?;
            if program.signatures().get(name) != Some(body.signature.as_ref()) || body.address == 0
            {
                return Err(error("incremental stable dependency contract mismatch"));
            }
            body.owner.ensure_healthy()?;
            bindings.push((crate::native::symbol(name)[1..].to_owned(), body.address));
            dependencies.push(body.owner.clone());
        }
        let prepare = || {
            Generation::prepare_checked_batch(
                jit.loader.api.clone(),
                jit.loader.accounting.clone(),
                &bindings,
                dependencies.clone(),
            )
        };
        let mut batch = Rc::new(prepare()?);
        self.admit_batch_target(&batch)?;
        let key = if jit.object_cache.is_some() {
            match crate::jit_incremental::persistent_key(
                program,
                &batch.persistent_compatibility_bytes(),
                definitions,
            ) {
                Ok(key) => Some(key),
                Err(diagnostic) => {
                    jit.record_cache_diagnostic(diagnostic);
                    None
                }
            }
        } else {
            None
        };
        let cached = if let (Some(cache), Some(key)) = (&jit.object_cache, &key) {
            match cache.read(key) {
                Ok(object) => object,
                Err(diagnostic) => {
                    jit.record_cache_diagnostic(diagnostic);
                    None
                }
            }
        } else {
            None
        };
        let mut hit = false;
        let ready = if let Some(object) = cached {
            let result = batch
                .add_cached_object(&object)
                .and_then(|()| self.lookup_batch(program, definitions, &selected_entries, &batch));
            match result {
                Ok(ready) => {
                    hit = true;
                    ready
                }
                Err(diagnostic) => {
                    jit.record_cache_diagnostic(diagnostic);
                    drop(batch);
                    jit.require_engine_slot()?;
                    batch = Rc::new(prepare()?);
                    self.admit_batch_target(&batch)?;
                    self.compile_batch(program, definitions, &selected_entries, &batch)?
                }
            }
        } else {
            self.compile_batch(program, definitions, &selected_entries, &batch)?
        };
        let mut published = false;
        if !hit && let (Some(cache), Some(key)) = (&jit.object_cache, &key) {
            match batch
                .captured_object()
                .and_then(|object| cache.publish(key, &object))
            {
                Ok(()) => published = true,
                Err(diagnostic) => jit.record_cache_diagnostic(diagnostic),
            }
        }
        self.bodies.extend(ready.0);
        self.entries.extend(ready.1);
        Ok((hit, published))
    }
    fn admit_batch_target(&self, batch: &Generation) -> Result<(), Diagnostic> {
        let compatibility = batch.compatibility_bytes();
        for body in self.bodies.values() {
            if body.owner.compatibility_bytes() != compatibility {
                return Err(error(
                    "incremental materialized target compatibility mismatch",
                ));
            }
        }
        Ok(())
    }
    fn compile_batch(
        &self,
        program: &CheckedProgram,
        definitions: &BTreeSet<String>,
        entries: &[(String, Span)],
        batch: &Rc<Generation>,
    ) -> Result<ReadyBatch, Diagnostic> {
        let emission = crate::native::emit_checked_batch_llvm(program, definitions, entries)?;
        for (name, signature) in &emission.external_dependencies {
            if self.bodies.get(name).map(|body| body.signature.as_ref()) != Some(signature) {
                return Err(error("incremental emitted dependency contract mismatch"));
            }
        }
        batch.add_ir(&emission.ir)?;
        self.lookup_batch(program, definitions, entries, batch)
    }
    fn lookup_batch(
        &self,
        program: &CheckedProgram,
        definitions: &BTreeSet<String>,
        entries: &[(String, Span)],
        batch: &Rc<Generation>,
    ) -> Result<ReadyBatch, Diagnostic> {
        let mut bodies = BTreeMap::new();
        let mut callable = BTreeMap::new();
        // Local maps are discarded on lookup failure; neither the current good
        // cache nor candidate reusable owners ever receive a failed batch.
        for name in definitions {
            let address = batch.lookup(&crate::native::symbol(name)[1..])?;
            let signature = Rc::new(
                program
                    .signatures()
                    .get(name)
                    .ok_or_else(|| error("incremental concrete signature missing"))?
                    .clone(),
            );
            bodies.insert(
                name.clone(),
                BodyBinding {
                    owner: batch.clone(),
                    address,
                    signature,
                    catalog: self.catalog.clone(),
                },
            );
        }
        for (name, _) in entries {
            let address = batch.lookup(&crate::native::checked_wrapper_symbol(name))?;
            let call =
                unsafe { std::mem::transmute::<usize, super::CheckedCall>(address as usize) };
            callable.insert(
                name.clone(),
                NativeEntry {
                    owner: batch.clone(),
                    signature: bodies[name].signature.clone(),
                    call,
                },
            );
        }
        batch.ensure_healthy()?;
        Ok((bodies, callable))
    }
}
type ReadyBatch = (BTreeMap<String, BodyBinding>, BTreeMap<String, NativeEntry>);

fn owned_batches(bodies: &BTreeMap<String, BodyBinding>) -> Vec<Rc<Generation>> {
    let mut seen = BTreeSet::new();
    bodies
        .values()
        .filter(|body| seen.insert(Rc::as_ptr(&body.owner) as usize))
        .map(|body| body.owner.clone())
        .collect()
}
pub struct NativeGeneration {
    // Retain all concrete code, including a candidate with only private bodies.
    _batches: Vec<Rc<Generation>>,
    entries: BTreeMap<String, NativeEntry>,
    frame_values: usize,
    stats: IncrementalStats,
}
impl NativeGeneration {
    pub fn incremental_stats(&self) -> &IncrementalStats {
        &self.stats
    }
    pub fn function(&self, name: &str) -> Result<NativeFunction, Diagnostic> {
        let entry = self
            .entries
            .get(name)
            .ok_or_else(|| error("name is not an original scalar native generation entry"))?;
        Ok(NativeFunction {
            generation: Some(entry.owner.clone()),
            signature: entry.signature.clone(),
            origins: Rc::new(Vec::new()),
            frame_values: self.frame_values,
            call: entry.call,
        })
    }
}

#[derive(Clone)]
struct Origin {
    id: String,
    span: Span,
    local_offset: usize,
}
#[derive(Clone)]
pub struct NativeFunction {
    generation: Option<Rc<Generation>>,
    signature: Rc<Signature>,
    origins: Rc<Vec<Origin>>,
    frame_values: usize,
    call: super::CheckedCall,
}
#[derive(Clone, Debug)]
pub struct NativeRunResult {
    pub values: Vec<Value>,
    pub output: String,
    /// KIR instruction and terminator charges, not reference AST steps.
    pub steps: usize,
    pub released_bytes: Vec<usize>,
    pub cleanup_trace_truncated: bool,
    pub live_buffer_bytes: usize,
    pub live_buffer_handles: usize,
}
// Only scalar bits and owned runtime metadata cross the invocation thread.
// Reference values may contain thread-confined ownership observations.
struct NativeRunCells {
    cells: Vec<u64>,
    output: String,
    steps: usize,
    released_bytes: Vec<usize>,
    cleanup_trace_truncated: bool,
    live_buffer_bytes: usize,
    live_buffer_handles: usize,
}
#[derive(Clone, Debug)]
pub struct NativeRunError {
    pub diagnostic: Diagnostic,
    pub source_id: Option<String>,
    pub output: String,
    pub steps: usize,
    pub released_bytes: Vec<usize>,
    pub cleanup_trace_truncated: bool,
    pub live_buffer_bytes: usize,
    pub live_buffer_handles: usize,
}
impl std::fmt::Display for NativeRunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.diagnostic.fmt(f)
    }
}
impl std::error::Error for NativeRunError {}
fn failed(diagnostic: Diagnostic) -> Box<NativeRunError> {
    Box::new(NativeRunError {
        diagnostic,
        source_id: None,
        output: String::new(),
        steps: 0,
        released_bytes: Vec::new(),
        cleanup_trace_truncated: false,
        live_buffer_bytes: 0,
        live_buffer_handles: 0,
    })
}
impl NativeFunction {
    /// The REPL derives these immutable origins from the complete source it
    /// checked. They transport diagnostics; they do not claim a source hash.
    pub(crate) fn with_repl_origins(
        mut self,
        origins: Vec<(String, Span, usize)>,
    ) -> Result<Self, Diagnostic> {
        if origins.len() > 128
            || origins.iter().any(|(id, span, offset)| {
                id.len() > 512
                    || span.start > span.end
                    || offset.checked_add(span.end - span.start).is_none()
            })
        {
            return Err(error("native diagnostic origin allowance exhausted"));
        }
        self.origins = Rc::new(
            origins
                .into_iter()
                .map(|(id, span, local_offset)| Origin {
                    id,
                    span,
                    local_offset,
                })
                .collect(),
        );
        Ok(self)
    }
    pub fn run(
        &self,
        arguments: &[Value],
        limits: &RunLimits,
    ) -> Result<NativeRunResult, Box<NativeRunError>> {
        self.invoke(arguments, limits, None)
    }
    pub fn run_with_writer(
        &self,
        arguments: &[Value],
        limits: &RunLimits,
        writer: &mut dyn Write,
    ) -> Result<NativeRunResult, Box<NativeRunError>> {
        self.invoke(arguments, limits, Some(writer))
    }
    pub fn close(&mut self) -> Result<(), Diagnostic> {
        if self
            .generation
            .as_ref()
            .is_some_and(|g| Rc::strong_count(g) != 1)
        {
            return Err(error(
                "native generation is retained by another handle or invocation",
            ));
        }
        let Some(generation) = self.generation.take() else {
            return Ok(());
        };
        let mut generation =
            Rc::try_unwrap(generation).map_err(|_| error("native generation still retained"))?;
        generation.cleanup()
    }
    fn invoke(
        &self,
        arguments: &[Value],
        limits: &RunLimits,
        mut writer: Option<&mut dyn Write>,
    ) -> Result<NativeRunResult, Box<NativeRunError>> {
        let generation = self
            .generation
            .as_ref()
            .filter(|g| !g.jit.is_null())
            .ok_or_else(|| failed(error("native function handle is closed")))?
            .clone();
        generation.ensure_healthy().map_err(failed)?;
        let call = self.call;
        if arguments.len() != self.signature.inputs.len()
            || arguments
                .iter()
                .zip(&self.signature.inputs)
                .any(|(v, t)| Some(v.ty()) != t.data())
        {
            return Err(failed(error(
                "native argument count or scalar type mismatch",
            )));
        }
        if self.frame_values > limits.max_stack_values {
            return Err(failed(error(
                "native logical SSA frame allowance exhausted",
            )));
        }
        let inputs = arguments
            .iter()
            .map(encode)
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)?;
        let output_count = self.signature.outputs.len();
        let mut effective = limits.clone();
        effective.max_call_depth = effective.max_call_depth.min(effective.max_control_frames);
        let streamed = writer.is_some();
        let (chunks_send, chunks_receive) = sync_channel::<Vec<u8>>(1);
        let (ack_send, ack_receive) = sync_channel::<io::Result<()>>(1);
        // The engine is held by generation throughout scope/join. Only the
        // private immutable code function pointer and scalar bits are Send.
        // A context and any borrowed !Send writer are never moved as raw pointers.
        let outcome = std::thread::scope(|scope| {
            let worker = std::thread::Builder::new()
                .name("khan-native-invocation".into())
                .stack_size(8 * 1024 * 1024)
                .spawn_scoped(scope, move || {
                    let mut relay = RelayWriter {
                        sender: chunks_send,
                        acknowledgements: ack_receive,
                    };
                    let context = if streamed {
                        crate::jit_runtime::RuntimeContext::with_writer(
                            &effective,
                            Some(&mut relay),
                        )
                    } else {
                        crate::jit_runtime::RuntimeContext::new(&effective)
                    };
                    let mut context = context.map_err(failed)?;
                    let mut cells = vec![0u64; output_count];
                    let status = unsafe {
                        call(context.as_opaque_ptr(), inputs.as_ptr(), cells.as_mut_ptr())
                    };
                    context.finish_cleanup();
                    let result = NativeRunCells {
                        cells,
                        output: context.output().into(),
                        steps: context.steps(),
                        released_bytes: context.releases().into(),
                        cleanup_trace_truncated: context.trace_truncated(),
                        live_buffer_bytes: context.live_bytes(),
                        live_buffer_handles: context.live_handles(),
                    };
                    if let Some(diagnostic) = context.diagnostic() {
                        return Err(Box::new(NativeRunError {
                            diagnostic,
                            source_id: None,
                            output: result.output,
                            steps: result.steps,
                            released_bytes: result.released_bytes,
                            cleanup_trace_truncated: result.cleanup_trace_truncated,
                            live_buffer_bytes: result.live_buffer_bytes,
                            live_buffer_handles: result.live_buffer_handles,
                        }));
                    }
                    if status != 0 {
                        return Err(failed(error(
                            "native status lacks matching runtime diagnostic",
                        )));
                    }
                    Ok(result)
                })
                .map_err(|e| failed(error(format!("native invocation thread unavailable: {e}"))))?;
            for bytes in chunks_receive {
                let acknowledgement = match &mut writer {
                    Some(writer) => write_on_host(*writer, &bytes),
                    None => Err(io::Error::other("unexpected native output relay")),
                };
                if ack_send.send(acknowledgement).is_err() {
                    break;
                }
            }
            worker.join().unwrap_or_else(|payload| {
                dispose_panic(payload);
                Err(failed(error("native invocation worker panicked")))
            })
        });
        let outcome = outcome.and_then(|result| {
            let values = self
                .signature
                .outputs
                .iter()
                .copied()
                .zip(result.cells)
                .map(|(ty, bits)| decode(crate::native::data_sort(ty)?, bits))
                .collect::<Result<_, _>>()
                .map_err(failed)?;
            Ok(NativeRunResult {
                values,
                output: result.output,
                steps: result.steps,
                released_bytes: result.released_bytes,
                cleanup_trace_truncated: result.cleanup_trace_truncated,
                live_buffer_bytes: result.live_buffer_bytes,
                live_buffer_handles: result.live_buffer_handles,
            })
        });
        // Invocation teardown has drained every counted control and heap leaf
        // before the scoped worker returns, including failure paths.
        drop(generation);
        outcome.map_err(|mut failure| {
            if let Some(origin) = self.origins.iter().find(|o| {
                failure.diagnostic.span != Span::default()
                    && failure.diagnostic.span.start >= o.span.start
                    && failure.diagnostic.span.end <= o.span.end
            }) {
                failure.source_id = Some(origin.id.clone());
                failure.diagnostic.span = Span::new(
                    origin.local_offset + failure.diagnostic.span.start - origin.span.start,
                    origin.local_offset + failure.diagnostic.span.end - origin.span.start,
                );
            }
            failure
        })
    }
}
fn encode(value: &Value) -> Result<u64, Diagnostic> {
    Ok(match value {
        Value::I64(v) => *v as u64,
        Value::I32(v) => *v as u32 as u64,
        Value::Bool(v) => u64::from(*v),
        Value::F32(v) => v.to_bits() as u64,
        Value::F64(v) => v.to_bits(),
        #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
        Value::Shared(_) | Value::Owned(_) => {
            return Err(error(
                "shared owners cannot cross the native scalar boundary",
            ));
        }
        Value::Octets(_) | Value::Buffer(_) | Value::Record(_) | Value::Variant(_) => {
            return Err(error(
                "resource and nominal values cannot cross the native scalar boundary",
            ));
        }
    })
}
fn decode(ty: Type, bits: u64) -> Result<Value, Diagnostic> {
    Ok(match ty {
        Type::I64 => Value::I64(bits as i64),
        Type::I32 => Value::I32(bits as u32 as i32),
        Type::Bool if bits <= 1 => Value::Bool(bits == 1),
        Type::Bool => return Err(error("noncanonical native bool result")),
        Type::F32 => Value::F32(f32::from_bits(bits as u32)),
        Type::F64 => Value::F64(f64::from_bits(bits)),
        Type::BufferI64 | Type::Defined(_) => {
            return Err(error(
                "native resource or nominal result cannot cross scalar boundary",
            ));
        }
    })
}
struct RelayWriter {
    sender: SyncSender<Vec<u8>>,
    acknowledgements: Receiver<io::Result<()>>,
}
impl Write for RelayWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > crate::jit_runtime::MAX_OUTPUT_CHUNK_BYTES {
            return Err(io::Error::other("native scalar output chunk allowance"));
        }
        self.sender
            .send(bytes.to_vec())
            .map_err(|_| io::Error::other("native output consumer closed"))?;
        self.acknowledgements
            .recv()
            .map_err(|_| io::Error::other("native output acknowledgement closed"))??;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn dispose_panic(payload: Box<dyn std::any::Any + Send>) {
    if let Err(secondary) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(payload)))
    {
        std::mem::forget(secondary);
    }
}
fn write_on_host(writer: &mut dyn Write, bytes: &[u8]) -> io::Result<()> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| writer.write_all(bytes))) {
        Ok(result) => result,
        Err(payload) => {
            dispose_panic(payload);
            Err(io::Error::other("native output writer panicked"))
        }
    }
}
