use super::*;

// Artifact only. shared_templates.rs addition. Called by the SAME full-session
// graph issuer under cpu_with_original_bottom_control. The issuer imports the
// genuine current CpuOriginalJointBoundary into this SAME Io, never a cached
// independently canonicalized source key. This unit emits persistent C state.
// One producer scope is shared with Storage, Logical and Metadata emitters.
impl SourceBottomControl {
    pub(crate) fn cpu_alpha_descriptor(
        &self,
        storage: &o::CpuSymbolicBottomStorage,
        logical: &o::CpuSymbolicBottomLogicalLedger,
        types: &regions::CpuOriginalJointTypes,
        scope: &mut o::CpuSymbolicBottomAlphaScope,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        if !self.seeded || !storage.matches_source_lifetimes(&self.lifetimes) {
            return Err(source_bottom_error(
                "O107",
                "source control emission lacks its complete genuine same-prefix custody",
            ));
        }
        io.record("SourceBottomPersistentControl", |io| {
            self.lifetimes.cpu_alpha_into(io)?;
            io.unordered("original-physical-births", |io| {
                for (root, birth) in &self.births {
                    io.record("PhysicalBirth", |io| {
                        storage.cpu_alpha_term(*root, io)?;
                        self.cpu_alpha_k_birth(birth, types, io)
                    })?;
                }
                Ok(())
            })?;
            io.unordered("original-physical-loan-births", |io| {
                for (loan, birth) in &self.loan_births {
                    io.record("PhysicalLoanBirth", |io| {
                        storage.cpu_alpha_loan(*loan, io)?;
                        self.cpu_alpha_k_birth(birth, types, io)
                    })?;
                }
                Ok(())
            })?;
            io.unordered("original-logical-births", |io| {
                for (root, birth) in &self.logical_births {
                    io.record("LogicalBirth", |io| {
                        io.field("reference", &mut logical.reference(*root)?)?;
                        self.cpu_alpha_k_birth(birth, types, io)
                    })?;
                }
                Ok(())
            })?;
            io.unordered("original-logical-loan-births", |io| {
                for (loan, birth) in &self.logical_loan_births {
                    io.record("LogicalLoanBirth", |io| {
                        io.field("reference", &mut logical.loan_reference(*loan)?)?;
                        self.cpu_alpha_k_birth(birth, types, io)
                    })?;
                }
                Ok(())
            })?;
            io.unordered("original-scope-parents", |io| {
                for (scope, parent) in &self.scope_parents {
                    io.record("ScopeParent", |io| {
                        io.borrowed_field("scope", scope)?;
                        io.borrowed_field("parent", parent)
                    })?;
                }
                Ok(())
            })?;
            io.unordered("full-packet-custody", |_| Ok(()))?;
            self.cpu_alpha_exported_control_custody(storage, logical, types, scope, io)?;
            io.unordered("ActualPacketAcquisitionProvenance", |_| Ok(()))?;
            self.cpu_alpha_unknown_k(storage, logical, types, io)?;
            self.cpu_alpha_universal_k(types, scope, io)?;
            self.cpu_alpha_declared_control_projections(types, scope, io)?;
            self.cpu_alpha_universal_lexical_births(types, scope, io)
        })
    }
}

// ARTIFACT ONLY shared_templates.rs. Complements unknown-k-alpha.rs and plugs
// SourceBottomControl28D9's new fields into the SAME Io as storage/logical/
// metadata/current-source-boundary. No independent semantic graph is constructed.
impl SourceBottomControl {
    fn cpu_alpha_k_envelope(
        &self,
        token: SourceConditionalEnvelope,
        types: &regions::CpuOriginalJointTypes,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        io.charge(self.declared.len().saturating_add(1), 0, 0)?;
        let origin = self
            .declared
            .get(&token.ordinal())
            .filter(|origin| origin.token == token && token.arena() == self.arena_id())
            .ok_or_else(|| {
                source_bottom_error(
                    "O107",
                    "persistent K graph names a foreign or unissued envelope",
                )
            })?;
        origin.missing.cpu_alpha_missing_control(types, io)
    }

    fn cpu_alpha_k_slot(
        &self,
        key: &o::CpuSymbolicBottomDeclaredSlotKey,
        types: &regions::CpuOriginalJointTypes,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        io.charge(self.declared.len().saturating_add(1), 0, 0)?;
        let origin = self
            .declared
            .get(&key.envelope())
            .filter(|origin| origin.token.arena() == key.arena())
            .ok_or_else(|| {
                source_bottom_error("O107", "persistent K slot has no same original envelope")
            })?;
        io.record("OriginalDeclaredKSlot", |io| {
            origin.missing.cpu_alpha_missing_control(types, io)?;
            io.record("ordered-control-path", |io| {
                for ordinal in key.control_path() {
                    io.cpu_borrowed_exact(ordinal, 1, std::mem::size_of::<usize>())?;
                }
                Ok(())
            })?;
            io.cpu_borrowed_exact(&key.slot(), 1, std::mem::size_of::<usize>())
        })
    }

    fn cpu_alpha_k_birth(
        &self,
        birth: &SourceBottomBirth,
        types: &regions::CpuOriginalJointTypes,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        io.record("SourceBottomOriginalBirth", |io| {
            io.borrowed_field("scope", &birth.scope)?;
            io.borrowed_field("source-lifetime", &birth.source)?;
            match birth.envelope {
                Some(token) => io.record("ConditionalBirth", |io| {
                    self.cpu_alpha_k_envelope(token, types, io)
                }),
                None => io.record("LexicalBirth", |_| Ok(())),
            }
        })
    }

    pub(super) fn cpu_alpha_k_worker(
        worker: &UniversalWorker,
        types: &regions::CpuOriginalJointTypes,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        io.record("WholeOriginalWorker", |io| {
            io.cpu_borrowed_exact(&worker.declaration, 1, std::mem::size_of::<usize>())?;
            for (tag, sorts) in [
                ("parameters", &worker.parameters),
                ("inputs", &worker.inputs),
                ("outputs", &worker.outputs),
            ] {
                io.record(tag, |io| {
                    for sort in sorts {
                        types.cpu_alpha_sort(*sort, io)?;
                    }
                    Ok(())
                })?;
            }
            io.record("ordered-modes", |io| {
                for mode in &worker.modes {
                    io.cpu_borrowed_exact(mode, 1, std::mem::size_of_val(mode))?;
                }
                Ok(())
            })?;
            io.record("ordered-result-loans", |io| {
                for relation in &worker.relations {
                    let work = relation
                        .as_ref()
                        .map_or(1, |r| r.path.len().saturating_add(3));
                    let bytes = work.checked_mul(64).ok_or_else(|| {
                        source_bottom_error("O300", "K worker result-loan alpha size overflow")
                    })?;
                    io.cpu_borrowed_exact(relation, work, bytes)?;
                }
                Ok(())
            })?;
            io.cpu_borrowed_exact(&worker.effects, 1, std::mem::size_of_val(&worker.effects))
        })
    }

    pub(crate) fn cpu_alpha_unknown_k(
        &self,
        storage: &o::CpuSymbolicBottomStorage,
        logical: &o::CpuSymbolicBottomLogicalLedger,
        types: &regions::CpuOriginalJointTypes,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        io.record("CompleteSourceUnknownK", |io| {
            io.unordered("original-envelope-issuers", |io| {
                for origin in self.declared.values() {
                    io.record("EnvelopeIssuer", |io| {
                        origin.missing.cpu_alpha_missing_control(types, io)?;
                        Self::cpu_alpha_k_worker(&origin.worker, types, io)
                    })?;
                }
                Ok(())
            })?;
            io.unordered("nested-envelope-workers", |io| {
                for ((ordinal, path), worker) in &self.declared_nested {
                    let origin = self.declared.get(ordinal).ok_or_else(|| {
                        source_bottom_error("O107", "nested K graph lost its root envelope issuer")
                    })?;
                    io.record("NestedKWorker", |io| {
                        origin.missing.cpu_alpha_missing_control(types, io)?;
                        io.record("ordered-control-path", |io| {
                            for ordinal in path {
                                io.cpu_borrowed_exact(ordinal, 1, std::mem::size_of::<usize>())?;
                            }
                            Ok(())
                        })?;
                        Self::cpu_alpha_k_worker(worker, types, io)
                    })?;
                }
                Ok(())
            })?;
            io.unordered("populated-envelope-slots", |io| {
                for (key, slot) in &self.populated {
                    io.record("PopulatedKSlot", |io| {
                        self.cpu_alpha_k_slot(key, types, io)?;
                        storage.cpu_alpha_term(slot.term, io)?;
                        match slot.logical {
                            Some(root) => io.record("LogicalKSlot", |io| {
                                io.field("reference", &mut logical.reference(root)?)
                            })?,
                            None => io.record("NoLogicalKSlot", |_| Ok(()))?,
                        }
                        io.cpu_borrowed_exact(&slot.mode, 1, std::mem::size_of_val(&slot.mode))
                    })?;
                }
                Ok(())
            })
        })
    }
}
// Exact cpu-bottom-source-control-alpha28D9 edits:
//  - delete SourceBottomBirth::cpu_alpha_into (its shape omits conditional birth).
//  - all four birth.cpu_alpha_into(io) calls -> self.cpu_alpha_k_birth(birth,types,io).
//  - inside each Claim record, before mode/physical/logical:
//         self.cpu_alpha_k_claim_origin(claim, types, io)?;
//  - inside SourceBottomPersistentControl, before final Ok:
//         self.cpu_alpha_unknown_k(storage, logical, types, io)?;
// Whole input/current/source-boundary stays in the SAME caller-owned Io.

// Artifact only. shared_templates.rs addition. Extend the SAME complete source
// type capsule with immutable held packet histories, not just current roots.
impl SourceBottomControl {
    pub(crate) fn append_type_bindings(
        &self,
        out: &mut Vec<std::rc::Rc<crate::infer::CpuSymbolicBottomTypeBinding>>,
        budget: &mut o::CursorBudget,
    ) -> Result<(), o::CursorError> {
        if !self.seeded {
            return Err(source_bottom_error(
                "O107",
                "source type census precedes full original custody initialization",
            ));
        }
        self.append_exported_control_type_bindings(out, budget)?;
        self.append_declared_control_projection_types(out, budget)?;
        Ok(())
    }
}

// ARTIFACT ONLY. shared_templates.rs. Extend the EXISTING descriptor census,
// never collect a separately solved type capsule or sample a worker signature.
// These callbacks include persistent metadata even after its K was discarded.
impl SourceBottomControl {
    pub(crate) fn append_unknown_k_type_bindings(
        &self,
        out: &mut Vec<std::rc::Rc<crate::infer::CpuSymbolicBottomTypeBinding>>,
        budget: &mut o::CursorBudget,
    ) -> Result<(), o::CursorError> {
        let count = self.declared.len();
        let bytes = count
            .checked_mul(std::mem::size_of::<
                std::rc::Rc<crate::infer::CpuSymbolicBottomTypeBinding>,
            >())
            .ok_or_else(|| source_bottom_error("O300", "historical K binding census overflow"))?;
        budget.charge_metadata(count.saturating_add(1), count, bytes)?;
        out.try_reserve(count).map_err(|_| {
            source_bottom_error("O300", "historical K binding census reservation failed")
        })?;
        for declared in self.declared.values() {
            out.push(std::rc::Rc::clone(declared.missing.binding()));
        }
        Ok(())
    }

    pub(crate) fn append_unknown_k_sort_roots(
        &self,
        out: &mut Vec<Ty>,
        budget: &mut o::CursorBudget,
    ) -> Result<(), o::CursorError> {
        // Parameters are intentional: unused rigid parameters remain part of
        // the exact worker identity even when both value rows are empty.
        let mut count = 0usize;
        let workers = self
            .declared
            .values()
            .map(|entry| &entry.worker)
            .chain(self.declared_nested.values());
        for worker in workers {
            budget.charge_metadata(1, 0, 0)?;
            count = count
                .checked_add(worker.parameters.len())
                .and_then(|n| n.checked_add(worker.inputs.len()))
                .and_then(|n| n.checked_add(worker.outputs.len()))
                .ok_or_else(|| {
                    source_bottom_error("O300", "historical K worker sort census count overflow")
                })?;
        }
        let bytes = count
            .checked_mul(std::mem::size_of::<Ty>())
            .ok_or_else(|| {
                source_bottom_error("O300", "historical K worker sort census bytes overflow")
            })?;
        budget.charge_metadata(count.saturating_add(1), count, bytes)?;
        out.try_reserve(count).map_err(|_| {
            source_bottom_error("O300", "historical K worker sort census reservation failed")
        })?;
        for worker in self
            .declared
            .values()
            .map(|entry| &entry.worker)
            .chain(self.declared_nested.values())
        {
            // These are actual originating Lower solver handles; no parsing,
            // re-instantiation, raw Ty alpha atom or inferred signature.
            out.extend_from_slice(&worker.parameters);
            out.extend_from_slice(&worker.inputs);
            out.extend_from_slice(&worker.outputs);
        }
        Ok(())
    }
}

// Exact integration into EXISTING whole-session census:
// Session census3EE6 calls append_unknown_k_type_bindings(out,budget) directly ONCE.
// Whole-session capture also builds descriptor_sorts with
// control.append_unknown_k_sort_roots(&mut descriptor_sorts,budget).
//
// JointBoundary collector integration is NOW cpu-original-joint-types.rs#FF8E:
// collector packet/result/equation methods are generic over Env, retaining both
// Infallible portable and SourceConditionalEnvelope source schemas. Conditional
// visits worker, DeclaredControl visits sort, EnvelopeEqual adds no direct Ty.
// Do NOT apply the obsolete broad Infallible replacement from the earlier draft.
//
// Actual-session capture should invoke append_unknown_k_sort_roots automatically
// from its existing descriptor-census path and feed each actual sort to the SAME
// collector.root before its existing freeze_rows. There is no second type capsule.
// Bottom and JointBoundary coordinate that injection; no new public caller API
// is necessary. Do NOT duplicate the binding census call in C.append_type_bindings1089.

// Exact separation contract for BottomDeclaredControl:
//  - validate_birth validates scope-parent existence and optional envelope via
//    validate_original_envelope; where the real storage/logical producer exists,
//    additionally call validate_original_envelope_producer(birth,producer,budget).
//  - current duration comes from your genuine publication relation after cutover,
//    not birth.source or declared_envelope_region(token). Original conditional
//    provenance still emits via persistent-alpha7B33's SAME missing nonce helper.
//  - declared_envelope_region in unknown-k8F8B remains a PRE-publication lifetime
//    entailment query only. It resolves pure bindings, errors on unknown E, and
//    must never be reused to mint/validate an owning publication.
//  - no original own/ancestor loan is invented for a conditional slot. Percreation
//    source loans retain their canonical birth/history. The universal-K domain
//    quantifies unknown parent chains without converting them to actual LoanId.
