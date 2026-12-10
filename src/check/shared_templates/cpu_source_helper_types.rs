//! Exact original row authorization for one actual outer helper result.
use super::cpu_whole_helper_hooks::CpuWholeHelperOperation as H;
use super::*;
use std::rc::Rc;

enum CpuOriginalHelperTypeAuthority {
    Native(Rc<CpuSymbolicSourceNodePermit>),
}
impl CpuOriginalHelperTypeAuthority {
    fn inventory(&self) -> &Rc<CpuOriginalBlockInventory> {
        match self {
            Self::Native(original) => original.inventory(),
        }
    }
    fn node_id(&self) -> CpuOriginalNodeId {
        match self {
            Self::Native(original) => original.node_id(),
        }
    }
    fn root_node(&self) -> Result<&o::CpuSymbolicRootNode, o::CursorError> {
        self.inventory().original_root_node(self.node_id())
    }
    fn original_node(&self) -> Result<&Node, o::CursorError> {
        self.inventory().original_node(self.node_id())
    }
}

/// Original type-only row selection, never an owner or successful helper proof.
pub(crate) struct CpuOriginalHelperResultTypePermit {
    authority: CpuOriginalHelperTypeAuthority,
    row_node: CpuOriginalNodeId,
    row_after: bool,
    depth: usize,
}
impl CpuOriginalHelperResultTypePermit {
    pub(crate) fn matches_source(&self, source: &SourceProgram) -> bool {
        std::ptr::eq(self.authority.inventory().source(), source)
    }
    pub(crate) fn original_node(&self) -> &Node {
        self.authority
            .original_node()
            .expect("private helper permit retains its immutable admitted original node")
    }
    pub(crate) fn row_node(&self) -> &Node {
        self.authority
            .inventory()
            .original_node(self.row_node)
            .expect("private helper permit retains its immutable admitted original row node")
    }
    pub(crate) fn row_is_after(&self) -> bool {
        self.row_after
    }
    pub(crate) fn after_depth(&self) -> usize {
        self.depth
    }
}

fn push_scalar_depth(
    depths: &mut Vec<usize>,
    depth: usize,
    budget: &mut o::CursorBudget,
    span: Span,
) -> Result<(), Diagnostic> {
    cpu_source_sites_reserve(depths, 1, budget).map_err(|cause| cursor_error(cause, span))?;
    depths.push(depth);
    Ok(())
}

// SharedIdentityRecovery is NOT AllocateConstructor. It selects only the
// returned identical Unwrap receiver's type at the real failure branch. Failed
// Upgrade has no affine output and therefore cannot obtain such a permit.
enum CpuOriginalHelperResultSite<'a> {
    Canonical(&'a H),
}

impl Lower<'_> {
    /// Stack depths of the Copy scalar outputs the original node defines.
    /// A call defines exactly the outputs `call_resolved` materializes as
    /// bare scalars: no control envelope and no borrowed-result relation.
    fn cpu_original_scalar_output_depths(
        &mut self,
        world: &World,
        node: &Node,
        span: Span,
    ) -> Result<Vec<usize>, Diagnostic> {
        let mut depths = Vec::new();
        match &node.kind {
            NodeKind::Push(_)
            | NodeKind::VariantTest { .. }
            | NodeKind::VariantPayload { .. }
            | NodeKind::Cpu(crate::ast::CpuOperation::Cancelled) => {
                push_scalar_depth(&mut depths, 0, &mut self.budget, span)?
            }
            NodeKind::Word(name) if world.locals.contains_key(name) => {}
            NodeKind::Word(name) => {
                if let Some(primitive) = Primitive::parse(name) {
                    let transfer = primitive.transfer();
                    for (index, output) in transfer.outputs.iter().enumerate() {
                        if matches!(output, Output::Scalar) {
                            push_scalar_depth(
                                &mut depths,
                                transfer.outputs.len() - index - 1,
                                &mut self.budget,
                                span,
                            )?;
                        }
                    }
                } else {
                    let signature = self.signature(name, None, span)?;
                    self.cpu_call_scalar_depths(&mut depths, &signature, span)?;
                }
            }
            NodeKind::ForeignCall(name) => {
                let signature = self.signature(name, None, span)?;
                self.cpu_call_scalar_depths(&mut depths, &signature, span)?;
            }
            NodeKind::GenericCall {
                callee,
                type_arguments,
            } => {
                let signature = self.signature(callee, Some(type_arguments), span)?;
                self.cpu_call_scalar_depths(&mut depths, &signature, span)?;
            }
            NodeKind::OctetOperation(operation)
                if operation.output_text().is_none()
                    && *operation != crate::octets::Operation::TextPrint =>
            {
                push_scalar_depth(&mut depths, 0, &mut self.budget, span)?
            }
            NodeKind::Cpu(crate::ast::CpuOperation::Atomic { operation, .. }) => {
                use crate::ast::CpuAtomicOperation as A;
                match operation {
                    A::New | A::Store => {}
                    A::CompareExchange | A::CompareExchangeWeak => {
                        push_scalar_depth(&mut depths, 1, &mut self.budget, span)?;
                        push_scalar_depth(&mut depths, 0, &mut self.budget, span)?;
                    }
                    _ => push_scalar_depth(&mut depths, 0, &mut self.budget, span)?,
                }
            }
            _ => {}
        }
        Ok(depths)
    }

    fn cpu_call_scalar_depths(
        &mut self,
        depths: &mut Vec<usize>,
        signature: &CallSignature,
        span: Span,
    ) -> Result<(), Diagnostic> {
        for (ordinal, ty) in signature.outputs.iter().enumerate() {
            if self.solver.control_parts(*ty, span)?.is_some()
                || signature
                    .relations
                    .get(ordinal)
                    .and_then(Option::as_ref)
                    .is_some()
                || !self.solver.proves_copy(*ty, span)?
            {
                continue;
            }
            push_scalar_depth(
                depths,
                signature.outputs.len() - ordinal - 1,
                &mut self.budget,
                span,
            )?;
        }
        Ok(())
    }

    // Existing native/replay callers retain the same signature and native check.
    pub(super) fn cpu_original_helper_result_type_permit(
        &mut self,
        world: &World,
        permit: &Rc<CpuSymbolicSourceNodePermit>,
        operation: &H,
        port_ordinal: usize,
        span: Span,
    ) -> Result<CpuOriginalHelperResultTypePermit, Diagnostic> {
        permit
            .matches_original_node(
                permit.root_node(),
                self.source_root_frame(world, span)?,
                &mut self.budget,
            )
            .map_err(|cause| cursor_error(cause, span))?;
        self.cpu_original_helper_result_type_from_authority(
            world,
            CpuOriginalHelperTypeAuthority::Native(Rc::clone(permit)),
            CpuOriginalHelperResultSite::Canonical(operation),
            port_ordinal,
            span,
        )
    }

    // This replaces, rather than duplicates, the original0128 helper matcher.
    // Both authority lanes enter this ONE operation/source-kind match.
    fn cpu_original_helper_result_type_from_authority(
        &mut self,
        world: &World,
        authority: CpuOriginalHelperTypeAuthority,
        site: CpuOriginalHelperResultSite<'_>,
        port_ordinal: usize,
        span: Span,
    ) -> Result<CpuOriginalHelperResultTypePermit, Diagnostic> {
        use CpuOriginalHelperResultSite as S;
        let node = authority
            .original_node()
            .map_err(|cause| cursor_error(cause, span))?;
        let mut child = None;
        let mut depth = 0;
        let matched = match (site, &node.kind) {
            (S::Canonical(H::AssignScalars { after_depths }), _) => {
                let actual = self.cpu_original_scalar_output_depths(world, node, span)?;
                if actual != *after_depths {
                    false
                } else if let Some(selected) = actual.get(port_ordinal) {
                    depth = *selected;
                    true
                } else {
                    false
                }
            }
            _ if port_ordinal != 0 => false,
            (S::Canonical(H::PackFields { record_type }), NodeKind::RecordNewExpr(original)) => {
                record_type == original
            }
            (
                S::Canonical(H::PackFields {
                    record_type: TypeExpr::Ground(ty),
                }),
                NodeKind::RecordNew(original),
            ) => ty == original,
            (
                S::Canonical(H::VariantNew {
                    union_type,
                    variant,
                }),
                NodeKind::VariantNewExpr {
                    union_type: original,
                    variant: selected,
                },
            ) => union_type == original && variant == selected,
            (
                S::Canonical(H::VariantNew {
                    union_type: TypeExpr::Ground(ty),
                    variant,
                }),
                NodeKind::VariantNew {
                    union_type: original,
                    variant: selected,
                },
            ) => ty == original && variant == selected,
            (
                S::Canonical(H::ProjectPayload { family, payload }),
                NodeKind::SharedOperation {
                    operation: SharedOperation::Payload,
                    family: original_family,
                    payload: original_payload,
                },
            ) => family == original_family && payload == original_payload,
            (S::Canonical(H::Allocate { .. }), NodeKind::Word(name)) => {
                Primitive::parse(name) == Some(Primitive::BufferNew)
            }
            (S::Canonical(H::Allocate { .. }), NodeKind::OctetLiteral { .. }) => true,
            (S::Canonical(H::Allocate { .. }), NodeKind::OctetOperation(operation)) => {
                operation.output_text().is_some()
            }
            (
                S::Canonical(H::Allocate { .. }),
                NodeKind::Cpu(crate::ast::CpuOperation::Atomic {
                    operation: crate::ast::CpuAtomicOperation::New,
                    ..
                }),
            ) => true,
            (
                S::Canonical(H::SharedNew { family, payload }),
                NodeKind::SharedOperation {
                    operation: SharedOperation::New,
                    family: original_family,
                    payload: original_payload,
                },
            ) => family == original_family && payload == original_payload,
            (
                S::Canonical(H::SharedRetain {
                    family,
                    operation,
                    payload,
                }),
                NodeKind::SharedOperation {
                    operation: original_operation,
                    family: original_family,
                    payload: original_payload,
                },
            ) => {
                family == original_family
                    && operation == original_operation
                    && payload == original_payload
                    && matches!(
                        operation,
                        SharedOperation::Retain | SharedOperation::Downgrade
                    )
            }
            (
                S::Canonical(H::AllocateConstructor { primitive }),
                NodeKind::SharedMatch { operation, .. },
            ) => {
                let branch = matches!(
                    (operation, primitive),
                    (
                        SharedMatchOperation::Upgrade,
                        o::CpuRootPrimitive::UpgradeSuccess
                    ) | (
                        SharedMatchOperation::Unwrap,
                        o::CpuRootPrimitive::UnwrapSuccess
                    )
                );
                if branch {
                    child = Some(CpuOriginalChildRole::SharedSuccess);
                }
                branch
            }
            (
                S::Canonical(H::AllocateConstructor { primitive }),
                NodeKind::SharedOperation { .. },
            ) => authority
                .root_node()
                .map_err(|cause| cursor_error(cause, span))?
                .allows_primitive(*primitive),
            (
                S::Canonical(H::AllocateConstructor {
                    primitive: o::CpuRootPrimitive::Aggregate,
                }),
                NodeKind::RecordNew(_)
                | NodeKind::RecordNewExpr(_)
                | NodeKind::VariantNew { .. }
                | NodeKind::VariantNewExpr { .. },
            ) => true,
            _ => false,
        };
        if !matched {
            return Err(error(
                "helper result type authorization does not match its exact original helper and whole-result port",
                span,
            ));
        }
        let mut row_node = authority.node_id();
        let mut row_after = true;
        if let Some(role) = child {
            let inventory = authority.inventory();
            let block = inventory
                .child(authority.node_id(), role)
                .map_err(|cause| cursor_error(cause, span))?;
            if !inventory
                .original_block(block)
                .map_err(|cause| cursor_error(cause, span))?
                .is_empty()
            {
                row_node = inventory
                    .node_id(block, 0)
                    .map_err(|cause| cursor_error(cause, span))?;
                row_after = false;
            }
            // Preserve exact existing convention: nonempty selected child FIRST
            // BEFORE row; empty selected child PARENT JOIN/AFTER row. No fake
            // first/last occurrence and no newly inferred type is introduced.
        }
        self.budget
            .charge_metadata(
                1,
                1,
                std::mem::size_of::<CpuOriginalHelperResultTypePermit>(),
            )
            .map_err(|cause| cursor_error(cause, span))?;
        Ok(CpuOriginalHelperResultTypePermit {
            authority,
            row_node,
            row_after,
            depth,
        })
    }
}
