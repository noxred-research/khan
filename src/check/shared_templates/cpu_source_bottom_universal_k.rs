use super::*;

// A root/path/loan-chain variable is the WHOLE variable graph under one binder.
// The interpretation simultaneously ranges over ALL finite source-admitted
// storage/logical/header/loan graphs satisfying this original K interface:
// - roots may be any compatible retained original root OR external roots;
// - selected paths may be equal, prefix, extension or disjoint, including shared
//   payload transitions; no finite path sample is ever chosen;
// - each borrowed view has its own loan plus an arbitrary finite parent chain;
//   ANY old loan/root may occur in that chain when source constraints permit;
// - different slots/domains may alias and share ancestors/header backing;
// - Owned data means one logical affine obligation, including zero physical
//   leaves, NOT a distinct physical root from every opposite alias;
// - nested controls quantify their entire packet/population/independently held
//   scope descendants lazily. No selected-holder pruning is permitted.
// These propositions never create Type, Place, LoanId, AllocationId or logical
// binding owners. The quantified variables are kept intact by structural K moves.
#[derive(Clone)]
struct CpuSourceQuantifiedCapture {
    ordinal: usize,
    binding: std::rc::Rc<crate::infer::CpuSymbolicBottomTypeBinding>,
    mode: ParameterMode,
}

pub(crate) struct CpuSourceUniversalKDomain {
    nominal: o::CpuSymbolicBottomNominal,
    entry: std::rc::Rc<regions::CpuOriginalJointBoundary>,
    captures: Vec<CpuSourceQuantifiedCapture>,
    // ONE correlated source namespace, including every opposite alias, root and
    // ALL loans/masks/current installations/header backing/zero-leaf bindings,
    // every source birth and scope-held descendant. This is live verifier input,
    // never embedded as an exact alpha atom or carried in a frozen source row.
    storage: o::CpuSymbolicBottomStorage,
    logical: o::CpuSymbolicBottomLogicalLedger,
    control: SourceBottomControl,
}

// This artifact provides a sound conservative universal domain and checked
// access queries, not a complete eliminator for every K/O operation. In particular
// arbitrary returned-loan population, opaque logical field elimination and worker
// cleanup still require source-entailment rules. Keep whole closure OPEN.

// Universal Input factory reads the authentic owning packet+sealed Job input,
// but NEVER uses independently latent per-slot fresh roots as an alias universe.
// It retains formal original root/path/ALL-ancestor choices in the ONE same graph
// exactly as the Conditional factory. Quantified materialization/elimination
// remains deliberately unclosed; actual closure gate universal-custody0BD6 applies.

pub(crate) struct CpuSourceUniversalKCarryOutput {
    output_ordinal: usize,
    output_identity: regions::ControlIdentity,
    relation: crate::ast::ResultLoan,
}
pub(crate) struct CpuSourceUniversalKCarry {
    domain: std::rc::Rc<CpuSourceUniversalKDomain>,
    input_ordinal: usize,
    outputs: Vec<CpuSourceUniversalKCarryOutput>,
}

pub(crate) struct CpuSourceUniversalKOwnedExport {
    domain: std::rc::Rc<CpuSourceUniversalKDomain>,
    input_ordinal: usize,
    input_identity: regions::ControlIdentity,
    output_ordinal: usize,
    output_identity: regions::ControlIdentity,
}
impl CpuSourceUniversalKOwnedExport {
    fn cpu_alpha_owned_export(
        &self,
        types: &regions::CpuOriginalJointTypes,
        scope: &mut o::CpuSymbolicBottomAlphaScope,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        io.record("OwnedWholeInputKNamespaceExport", |io| {
            self.domain.cpu_alpha_domain(types, scope, io)?;
            io.cpu_borrowed_exact(&self.input_ordinal, 1, std::mem::size_of::<usize>())?;
            io.cpu_borrowed_exact(&self.output_ordinal, 1, std::mem::size_of::<usize>())?;
            io.borrowed_field("original-input-control", &self.input_identity)?;
            io.borrowed_field("actual-output-control", &self.output_identity)
        })
    }
}
// Caller import MUST use this exact immutable namespace together with the
// actual sourceEnteredBinding + committed Runner input/output pair under one
// joint mapping. The original domain's C is historical verifier input, NOT a
// replacement caller C. This artifact creates no assumed-success import trait,
// materialized Type/Place/Loan samples, or borrowed-to-owned conversion.

pub(crate) struct CpuSourceUniversalKBorrowEnd {
    domain: std::rc::Rc<CpuSourceUniversalKDomain>,
    input_ordinal: usize,
    local_identity: regions::ControlIdentity,
    mode: ParameterMode,
}

impl CpuSourceUniversalKDomain {
    fn cpu_alpha_domain(
        &self,
        types: &regions::CpuOriginalJointTypes,
        scope: &mut o::CpuSymbolicBottomAlphaScope,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        io.record("UniversalSourceKDomain", |io| {
            io.field("domain", &mut self.nominal.clone())?;
            if !scope.first_universal_domain(&self.nominal, io)? {
                return io.record("UniversalDomainReference", |_| Ok(()));
            }
            // Immutable actual complete pre-hydration/source ingress: contains
            // every original opposite data/control/header/scope correlation.
            io.record("original-joint-environment", |io| {
                self.entry.cpu_alpha_into(io)
            })?;
            io.record("ordered-quantified-captures", |io| {
                for capture in &self.captures {
                    io.record("CaptureVariable", |io| {
                        io.cpu_borrowed_exact(&capture.ordinal, 1, std::mem::size_of::<usize>())?;
                        io.cpu_borrowed_exact(
                            &capture.mode,
                            1,
                            std::mem::size_of_val(&capture.mode),
                        )?;
                        types.cpu_alpha_binding(&capture.binding, io)
                    })?;
                }
                Ok(())
            })?;
            // Current and historical context is emitted through the SAME real
            // descriptor algorithms, never summarized by counts or copied into
            // newly initialized owners. Earlier nested domains are shared refs.
            self.storage.cpu_alpha_descriptor(types, scope, io)?;
            self.logical.cpu_alpha_descriptor(types, scope, io)?;
            self.control
                .cpu_alpha_descriptor(&self.storage, &self.logical, types, scope, io)
        })
    }
}
impl SourceBottomControl {
    pub(crate) fn cpu_alpha_universal_k(
        &self,
        types: &regions::CpuOriginalJointTypes,
        scope: &mut o::CpuSymbolicBottomAlphaScope,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        io.record("AllUniversalKObligations", |io| {
            io.unordered("locally-held", |io| {
                for domain in &self.universal_k {
                    domain.cpu_alpha_domain(types, scope, io)?;
                }
                Ok(())
            })?;
            io.unordered("carried-outside", |io| {
                for carry in &self.carried_universal_k {
                    io.record("WholeBorrowedInputCarryBundle", |io| {
                        carry.domain.cpu_alpha_domain(types, scope, io)?;
                        io.cpu_borrowed_exact(
                            &carry.input_ordinal,
                            1,
                            std::mem::size_of::<usize>(),
                        )?;
                        io.unordered("distinct-output-acquisitions", |io| {
                            for output in &carry.outputs {
                                io.record("BorrowedWholeKOutput", |io| {
                                    io.cpu_borrowed_exact(
                                        &output.output_ordinal,
                                        1,
                                        std::mem::size_of::<usize>(),
                                    )?;
                                    io.borrowed_field("output-control", &output.output_identity)?;
                                    let work =
                                        output.relation.path.len().checked_add(4).ok_or_else(
                                            || {
                                                source_bottom_error(
                                                    "O300",
                                                    "universal carry alpha work overflow",
                                                )
                                            },
                                        )?;
                                    io.cpu_borrowed_exact(
                                        &output.relation,
                                        work,
                                        work.checked_mul(64).ok_or_else(|| {
                                            source_bottom_error(
                                                "O300",
                                                "universal carry alpha size overflow",
                                            )
                                        })?,
                                    )
                                })?;
                            }
                            Ok(())
                        })
                    })?;
                }
                Ok(())
            })?;
            io.unordered("owning-exported-outside", |io| {
                for owned in &self.owned_universal_k {
                    owned.cpu_alpha_owned_export(types, scope, io)?;
                }
                Ok(())
            })?;
            io.unordered("borrow-ended-outside", |io| {
                for ended in &self.outside_universal_k {
                    io.record("OriginalOutsideKAfterLocalBorrowEnd", |io| {
                        ended.domain.cpu_alpha_domain(types, scope, io)?;
                        io.cpu_borrowed_exact(
                            &ended.input_ordinal,
                            1,
                            std::mem::size_of::<usize>(),
                        )?;
                        io.cpu_borrowed_exact(&ended.mode, 1, std::mem::size_of_val(&ended.mode))?;
                        io.borrowed_field("ended-local-control", &ended.local_identity)
                    })?;
                }
                Ok(())
            })
        })
    }
}

impl SourceBottomControl {
    pub(crate) fn cpu_alpha_universal_lexical_births(
        &self,
        types: &regions::CpuOriginalJointTypes,
        scope: &mut o::CpuSymbolicBottomAlphaScope,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        io.unordered("original-universal-lexical-births", |io| {
            for birth in &self.universal_lexical_births {
                io.record("EarlierUniversalCaptureEnvironment", |io| {
                    birth.cpu_alpha_site(io)?;
                    io.unordered("earlier-environments", |io| {
                        for domain in birth.domains() {
                            domain.cpu_alpha_domain(types, scope, io)?;
                        }
                        Ok(())
                    })
                })?;
            }
            Ok(())
        })
    }
}
// Soundness boundary: this rule closes ONLY possible ORIGINAL K capture/root/
// ALL ancestor loan births in this NEW region. It does not end the K holder,
// discharge independently held jobs, prove publication, or retire later owners.
// Canonical storage/logical/control/publication checks still execute normally.
// A domain created after this recorded birth is not in birth.domains and does
// not inherit this rule. No equality, numeric ordering or absence-of-loans proof.

// ARTIFACT ONLY. Append to the EXISTING cpu_source_bottom_universal_k.rs module.
// This is header projection provenance, not quantified joint-graph elimination.
// The canonical core alone creates controls; this adapter creates no DATA owner,
// payload, native place, loan, queue backing, or complete certificate.

pub(super) struct SourceDeclaredControlProjection {
    parent: std::rc::Rc<CpuSourceUniversalKDomain>,
    receipt: std::rc::Rc<regions::SourceDeclaredControlReceipt>,
    binding: std::rc::Rc<crate::infer::CpuSymbolicBottomTypeBinding>,
}

impl SourceBottomControl {
    pub(super) fn declared_control_projection_copy_cost(
        &self,
    ) -> Result<(usize, usize), o::CursorError> {
        let count = self.declared_control_projections.len();
        let bytes = count
            .checked_mul(std::mem::size_of::<
                std::rc::Rc<SourceDeclaredControlProjection>,
            >())
            .ok_or_else(|| {
                source_bottom_error("O300", "declared control provenance copy bytes overflow")
            })?;
        Ok((count, bytes))
    }

    pub(crate) fn append_declared_control_projection_types(
        &self,
        bindings: &mut Vec<std::rc::Rc<crate::infer::CpuSymbolicBottomTypeBinding>>,
        budget: &mut o::CursorBudget,
    ) -> Result<(), o::CursorError> {
        let count = self.declared_control_projections.len();
        let bytes = count
            .checked_mul(std::mem::size_of::<
                std::rc::Rc<crate::infer::CpuSymbolicBottomTypeBinding>,
            >())
            .ok_or_else(|| {
                source_bottom_error("O300", "declared control provenance type census overflow")
            })?;
        budget.charge_metadata(count.saturating_add(1), 1, bytes)?;
        bindings.try_reserve(count).map_err(|_| {
            source_bottom_error(
                "O300",
                "declared control provenance type census reservation failed",
            )
        })?;
        for projection in &self.declared_control_projections {
            bindings.push(std::rc::Rc::clone(&projection.binding));
        }
        // Parents remain in held_universal_domains. The existing universal
        // census MUST still traverse all three parent partitions and snapshots.
        Ok(())
    }

    pub(crate) fn cpu_alpha_declared_control_projections(
        &self,
        types: &regions::CpuOriginalJointTypes,
        scope: &mut o::CpuSymbolicBottomAlphaScope,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        io.unordered("original-declared-control-projections", |io| {
            for projection in &self.declared_control_projections {
                io.record("UnclosedOriginalJointControlProjection", |io| {
                    types.cpu_alpha_binding(&projection.binding, io)?;
                    types.cpu_alpha_executed_declared_control(&projection.receipt, io)?;
                    projection.parent.cpu_alpha_domain(types, scope, io)
                })?;
            }
            Ok(())
        })
    }
}
