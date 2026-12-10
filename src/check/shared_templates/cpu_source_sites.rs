//! Original lexical source inventory, typed source sites, and their exact
//! issuance rules. These values authenticate source positions only; they never
//! grant storage, constructor, closure, native-source, or execution authority.
use super::template_types::CpuFrozenRowCheck;
use super::*;
use std::rc::Rc;
use std::sync::Arc;

pub(super) fn cpu_source_sites_fault(message: &str) -> o::CursorError {
    o::CursorError {
        code: "O107",
        message: message.to_owned(),
    }
}
pub(super) fn cpu_source_sites_limit(message: &str) -> o::CursorError {
    o::CursorError {
        code: "O300",
        message: message.to_owned(),
    }
}
pub(super) fn cpu_source_sites_reserve<T>(
    values: &mut Vec<T>,
    count: usize,
    budget: &mut o::CursorBudget,
) -> Result<(), o::CursorError> {
    let bytes = count
        .checked_mul(std::mem::size_of::<T>())
        .ok_or_else(|| cpu_source_sites_limit("original source metadata size overflow"))?;
    budget.charge_metadata(count, count, bytes)?;
    values
        .try_reserve_exact(count)
        .map_err(|_| cpu_source_sites_limit("original source metadata reservation failed"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct CpuOriginalBlockId(usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct CpuOriginalNodeId {
    block: CpuOriginalBlockId,
    ordinal: usize,
}
impl CpuOriginalNodeId {
    pub(crate) fn block(self) -> CpuOriginalBlockId {
        self.block
    }
    pub(crate) fn ordinal(self) -> usize {
        self.ordinal
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CpuOriginalChildRole {
    IfThen,
    IfElse,
    WhileCondition,
    WhileBody,
    CpuScope,
    CpuMatch {
        kind: crate::ast::CpuMatchKind,
        ordinal: usize,
    },
    SharedSuccess,
    SharedFailure,
    Variant {
        ordinal: usize,
        discriminant: usize,
    },
    VariantExpr {
        ordinal: usize,
        discriminant: usize,
    },
    FieldWith,
    FieldWithExpr,
    OctetWith,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CpuOriginalBlockEdge {
    parent_node: CpuOriginalNodeId,
    role: CpuOriginalChildRole,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CpuOriginalBlockPath(Rc<[CpuOriginalBlockEdge]>);

#[derive(Debug)]
struct CpuOriginalNodeInventory {
    address: usize,
    original: o::CpuSymbolicRootNode,
    before: usize,
    after: usize,
    continues: bool,
    children: Vec<(CpuOriginalChildRole, CpuOriginalBlockId)>,
}
#[derive(Debug)]
struct CpuOriginalBlockRecord {
    // Address of the Vec OBJECT, not Vec::as_ptr(). Distinguishes empty blocks.
    object: usize,
    path: CpuOriginalBlockPath,
    parent: Option<CpuOriginalBlockEdge>,
    before: usize,
    after: usize,
    continues: bool,
    nodes: Vec<CpuOriginalNodeInventory>,
}
/// Metered once per registered Job from the canonical compiled source Arc.
#[derive(Debug)]
pub(crate) struct CpuOriginalBlockInventory {
    source: Arc<SourceProgram>,
    program: o::CpuSymbolicSourceProgram,
    interface: Rc<CpuOriginalJobInterface>,
    blocks: Vec<CpuOriginalBlockRecord>,
    objects: BTreeMap<usize, CpuOriginalBlockId>,
}

pub(super) fn cpu_original_each_child<'a>(
    node: &'a Node,
    mut visit: impl FnMut(CpuOriginalChildRole, &'a Block) -> Result<(), o::CursorError>,
) -> Result<(), o::CursorError> {
    use crate::ast::{CpuOperation as C, NodeKind as N};
    use CpuOriginalChildRole as R;
    match &node.kind {
        N::If {
            then_body,
            else_body,
        } => {
            visit(R::IfThen, then_body)?;
            visit(R::IfElse, else_body)?;
        }
        N::While { condition, body } => {
            visit(R::WhileCondition, condition)?;
            visit(R::WhileBody, body)?;
        }
        N::Cpu(operation) => match operation {
            C::Scope { body, .. } => visit(R::CpuScope, body)?,
            C::Match { kind, arms } => {
                for (ordinal, body) in arms.iter().enumerate() {
                    visit(
                        R::CpuMatch {
                            kind: *kind,
                            ordinal,
                        },
                        body,
                    )?;
                }
            }
            C::Spawn { .. }
            | C::Join
            | C::ChannelNew { .. }
            | C::Channel { .. }
            | C::Cancel { .. }
            | C::CancelCurrent
            | C::Cancelled
            | C::WaitCancelled
            | C::ErrorPropagate
            | C::Atomic { .. } => {}
        },
        N::SharedMatch {
            success_body,
            failure_body,
            ..
        } => {
            visit(R::SharedSuccess, success_body)?;
            visit(R::SharedFailure, failure_body)?;
        }
        N::VariantMatch { arms, .. } => {
            for (ordinal, (discriminant, body)) in arms.iter().enumerate() {
                visit(
                    R::Variant {
                        ordinal,
                        discriminant: *discriminant,
                    },
                    body,
                )?;
            }
        }
        N::VariantMatchExpr { arms, .. } => {
            for (ordinal, (discriminant, body)) in arms.iter().enumerate() {
                visit(
                    R::VariantExpr {
                        ordinal,
                        discriminant: *discriminant,
                    },
                    body,
                )?;
            }
        }
        N::FieldWith { body, .. } => visit(R::FieldWith, body)?,
        N::FieldWithExpr { body, .. } => visit(R::FieldWithExpr, body)?,
        N::OctetWith { body, .. } => visit(R::OctetWith, body)?,
        N::SharedOperation { .. }
        | N::VariantNewExpr { .. }
        | N::VariantNew { .. }
        | N::VariantTest { .. }
        | N::VariantPayload { .. }
        | N::OctetLiteral { .. }
        | N::OctetOperation(_)
        | N::FieldAction { .. }
        | N::FieldActionExpr { .. }
        | N::FieldBorrow { .. }
        | N::FieldBorrowExpr { .. }
        | N::RecordNewExpr(_)
        | N::RecordGetExpr { .. }
        | N::RecordNew(_)
        | N::RecordGet { .. }
        | N::GenericCall { .. }
        | N::Trap
        | N::Push(_)
        | N::Word(_)
        | N::ForeignCall(_)
        | N::Let(_) => {}
    }
    Ok(())
}

/// Resolves ONE typed original edge; never substitutes a discriminant for an
/// arm's source ordinal.
fn cpu_original_resolve_child(
    node: &Node,
    role: CpuOriginalChildRole,
) -> Result<&Block, o::CursorError> {
    use crate::ast::{CpuOperation as C, NodeKind as N};
    use CpuOriginalChildRole as R;
    let selected = match (role, &node.kind) {
        (R::IfThen, N::If { then_body, .. }) => Some(then_body),
        (R::IfElse, N::If { else_body, .. }) => Some(else_body),
        (R::WhileCondition, N::While { condition, .. }) => Some(condition),
        (R::WhileBody, N::While { body, .. }) => Some(body),
        (R::CpuScope, N::Cpu(C::Scope { body, .. })) => Some(body),
        (
            R::CpuMatch { kind, ordinal },
            N::Cpu(C::Match {
                kind: original,
                arms,
            }),
        ) if kind == *original => arms.get(ordinal),
        (R::SharedSuccess, N::SharedMatch { success_body, .. }) => Some(success_body),
        (R::SharedFailure, N::SharedMatch { failure_body, .. }) => Some(failure_body),
        (
            R::Variant {
                ordinal,
                discriminant,
            },
            N::VariantMatch { arms, .. },
        ) => arms
            .get(ordinal)
            .filter(|(original, _)| *original == discriminant)
            .map(|(_, body)| body),
        (
            R::VariantExpr {
                ordinal,
                discriminant,
            },
            N::VariantMatchExpr { arms, .. },
        ) => arms
            .get(ordinal)
            .filter(|(original, _)| *original == discriminant)
            .map(|(_, body)| body),
        (R::FieldWith, N::FieldWith { body, .. }) => Some(body),
        (R::FieldWithExpr, N::FieldWithExpr { body, .. }) => Some(body),
        (R::OctetWith, N::OctetWith { body, .. }) => Some(body),
        _ => None,
    };
    selected.ok_or_else(|| {
        cpu_source_sites_fault(
            "typed original child role does not resolve to its original AST block",
        )
    })
}

fn cpu_original_edge_ordinal(role: CpuOriginalChildRole) -> usize {
    match role {
        CpuOriginalChildRole::IfThen
        | CpuOriginalChildRole::WhileCondition
        | CpuOriginalChildRole::SharedSuccess
        | CpuOriginalChildRole::CpuScope
        | CpuOriginalChildRole::FieldWith
        | CpuOriginalChildRole::FieldWithExpr
        | CpuOriginalChildRole::OctetWith => 0,
        CpuOriginalChildRole::IfElse
        | CpuOriginalChildRole::WhileBody
        | CpuOriginalChildRole::SharedFailure => 1,
        CpuOriginalChildRole::CpuMatch { ordinal, .. }
        | CpuOriginalChildRole::Variant { ordinal, .. }
        | CpuOriginalChildRole::VariantExpr { ordinal, .. } => ordinal,
    }
}

/// Private admission comes ONLY from the metered original lexical inventory
/// collector, never raw source spans or copied AST.
pub(crate) struct CpuOriginalNodeAdmission<'a> {
    source: &'a SourceProgram,
    declaration: usize,
    node: &'a Node,
    path: Vec<usize>,
}
impl CpuOriginalNodeAdmission<'_> {
    pub(crate) fn source(&self) -> &SourceProgram {
        self.source
    }
    pub(crate) fn declaration(&self) -> usize {
        self.declaration
    }
    pub(crate) fn node(&self) -> &Node {
        self.node
    }
    pub(crate) fn path(&self) -> &[usize] {
        &self.path
    }
}
fn cpu_original_admitted_path(
    edges: &[CpuOriginalBlockEdge],
    ordinal: usize,
    budget: &mut o::CursorBudget,
) -> Result<Vec<usize>, o::CursorError> {
    let count = edges
        .len()
        .checked_mul(2)
        .and_then(|n| n.checked_add(1))
        .ok_or_else(|| cpu_source_sites_limit("original node admission path overflow"))?;
    let mut path = Vec::new();
    cpu_source_sites_reserve(&mut path, count, budget)?;
    for edge in edges {
        path.push(edge.parent_node.ordinal);
        path.push(cpu_original_edge_ordinal(edge.role));
    }
    path.push(ordinal);
    Ok(path)
}

impl CpuOriginalBlockInventory {
    pub(super) fn build(
        source: Arc<SourceProgram>,
        program: o::CpuSymbolicSourceProgram,
        interface: Rc<CpuOriginalJobInterface>,
        facts: &super::super::CpuTemplateSourceFacts<'_>,
        budget: &mut o::CursorBudget,
    ) -> Result<Rc<Self>, o::CursorError> {
        if !program.matches_original_source(&source)
            || !interface.source_matches(&source)
            || !std::ptr::eq(interface.rows().as_ref(), facts.rows())
        {
            return Err(cpu_source_sites_fault(
                "original block inventory crosses its canonical source or typed Job",
            ));
        }
        let declaration = interface.declaration();
        let body = match source.declarations.get(declaration) {
            Some(Declaration::Function(function)) => &function.body,
            Some(Declaration::GenericWord(word)) => &word.body,
            None => {
                return Err(cpu_source_sites_fault(
                    "original block inventory has no declaration",
                ));
            }
        };
        let mut blocks = Vec::new();
        let mut objects = BTreeMap::new();
        let mut units = 0usize;
        Self::collect(
            &source,
            &program,
            declaration,
            body,
            None,
            &[],
            facts,
            &mut blocks,
            &mut objects,
            &mut units,
            budget,
        )?;
        budget.charge_metadata(
            1,
            1,
            std::mem::size_of::<Self>() + 2 * std::mem::size_of::<usize>(),
        )?;
        Ok(Rc::new(Self {
            source,
            program,
            interface,
            blocks,
            objects,
        }))
    }
    #[allow(clippy::too_many_arguments)]
    fn collect(
        source: &SourceProgram,
        program: &o::CpuSymbolicSourceProgram,
        declaration: usize,
        body: &Block,
        parent: Option<CpuOriginalBlockEdge>,
        prefix: &[CpuOriginalBlockEdge],
        facts: &super::super::CpuTemplateSourceFacts<'_>,
        blocks: &mut Vec<CpuOriginalBlockRecord>,
        objects: &mut BTreeMap<usize, CpuOriginalBlockId>,
        units: &mut usize,
        budget: &mut o::CursorBudget,
    ) -> Result<CpuOriginalBlockId, o::CursorError> {
        if prefix.len() >= 128 {
            return Err(cpu_source_sites_limit(
                "original lexical block depth exhausted",
            ));
        }
        let mut path = Vec::new();
        cpu_source_sites_reserve(
            &mut path,
            prefix.len() + usize::from(parent.is_some()),
            budget,
        )?;
        path.extend_from_slice(prefix);
        if let Some(parent) = parent {
            path.push(parent);
        }
        let id = CpuOriginalBlockId(blocks.len());
        let object = body as *const Block as usize;
        budget.charge_metadata(1, 1, 96)?;
        if objects.insert(object, id).is_some() {
            return Err(cpu_source_sites_fault(
                "original block Vec object occurs twice",
            ));
        }
        let block_types = facts
            .block_types(
                source,
                declaration,
                body,
                body.first().map_or(Span::default(), |node| node.span),
            )
            .map_err(|cause| o::CursorError {
                code: cause.code,
                message: cause.message,
            })?;
        if facts.rows().rows().get(block_types.before).is_none()
            || facts.rows().rows().get(block_types.after).is_none()
        {
            return Err(cpu_source_sites_fault(
                "original block has a foreign frozen type row",
            ));
        }
        let mut nodes = Vec::new();
        cpu_source_sites_reserve(&mut nodes, body.len(), budget)?;
        for (ordinal, node) in body.iter().enumerate() {
            let typed = facts
                .node_types(source, declaration, node)
                .map_err(|cause| o::CursorError {
                    code: cause.code,
                    message: cause.message,
                })?;
            if facts.rows().rows().get(typed.before).is_none()
                || facts.rows().rows().get(typed.after).is_none()
            {
                return Err(cpu_source_sites_fault(
                    "original node has a foreign frozen type row",
                ));
            }
            let admitted = CpuOriginalNodeAdmission {
                source,
                declaration,
                node,
                path: cpu_original_admitted_path(&path, ordinal, budget)?,
            };
            let original = program.original_node_from_inventory(&admitted, budget)?;
            nodes.push(CpuOriginalNodeInventory {
                address: node as *const Node as usize,
                original,
                before: typed.before,
                after: typed.after,
                continues: typed.continues,
                children: Vec::new(),
            });
        }
        cpu_source_sites_reserve(blocks, 1, budget)?;
        *units = units
            .checked_add(body.len())
            .and_then(|n| n.checked_add(path.len() + 1))
            .ok_or_else(|| cpu_source_sites_limit("original inventory work overflow"))?;
        budget.charge_metadata(1, 1, 2 * std::mem::size_of::<usize>())?;
        let path: Rc<[CpuOriginalBlockEdge]> = path.into();
        blocks.push(CpuOriginalBlockRecord {
            object,
            path: CpuOriginalBlockPath(Rc::clone(&path)),
            parent,
            before: block_types.before,
            after: block_types.after,
            continues: block_types.continues,
            nodes,
        });
        for (ordinal, node) in body.iter().enumerate() {
            let parent_node = CpuOriginalNodeId { block: id, ordinal };
            cpu_original_each_child(node, |role, child| {
                let edge = CpuOriginalBlockEdge { parent_node, role };
                let child = Self::collect(
                    source,
                    program,
                    declaration,
                    child,
                    Some(edge),
                    &path,
                    facts,
                    blocks,
                    objects,
                    units,
                    budget,
                )?;
                let children = &mut blocks[id.0].nodes[ordinal].children;
                cpu_source_sites_reserve(children, 1, budget)?;
                children.push((role, child));
                Ok(())
            })?;
        }
        Ok(id)
    }
    pub(crate) fn program(&self) -> &o::CpuSymbolicSourceProgram {
        &self.program
    }
    pub(crate) fn interface(&self) -> &Rc<CpuOriginalJobInterface> {
        &self.interface
    }
    pub(crate) fn source(&self) -> &SourceProgram {
        &self.source
    }
    pub(crate) fn root(&self) -> CpuOriginalBlockId {
        CpuOriginalBlockId(0)
    }
    fn record(&self, id: CpuOriginalBlockId) -> Result<&CpuOriginalBlockRecord, o::CursorError> {
        self.blocks
            .get(id.0)
            .ok_or_else(|| cpu_source_sites_fault("original lexical block is absent"))
    }
    fn node_record(
        &self,
        id: CpuOriginalNodeId,
    ) -> Result<&CpuOriginalNodeInventory, o::CursorError> {
        self.record(id.block)?
            .nodes
            .get(id.ordinal)
            .ok_or_else(|| cpu_source_sites_fault("original typed node is absent"))
    }
    pub(crate) fn block_path(
        &self,
        id: CpuOriginalBlockId,
    ) -> Result<&CpuOriginalBlockPath, o::CursorError> {
        Ok(&self.record(id)?.path)
    }
    pub(crate) fn block_parent(
        &self,
        id: CpuOriginalBlockId,
    ) -> Result<Option<CpuOriginalBlockEdge>, o::CursorError> {
        Ok(self.record(id)?.parent)
    }
    pub(crate) fn block_rows(
        &self,
        id: CpuOriginalBlockId,
    ) -> Result<(usize, usize, bool), o::CursorError> {
        let block = self.record(id)?;
        Ok((block.before, block.after, block.continues))
    }
    pub(crate) fn original_block(&self, id: CpuOriginalBlockId) -> Result<&Block, o::CursorError> {
        let record = self.record(id)?;
        let mut body = match self.source.declarations.get(self.interface.declaration()) {
            Some(Declaration::Function(function)) => &function.body,
            Some(Declaration::GenericWord(word)) => &word.body,
            None => {
                return Err(cpu_source_sites_fault(
                    "original inventory lost its declaration",
                ));
            }
        };
        for edge in record.path.0.iter() {
            let node = body
                .get(edge.parent_node.ordinal)
                .ok_or_else(|| cpu_source_sites_fault("original lexical parent node is absent"))?;
            body = cpu_original_resolve_child(node, edge.role)?;
        }
        if body as *const Block as usize != record.object {
            return Err(cpu_source_sites_fault(
                "original block differs from its exact Vec object",
            ));
        }
        Ok(body)
    }
    pub(crate) fn original_node(&self, id: CpuOriginalNodeId) -> Result<&Node, o::CursorError> {
        let node = self
            .original_block(id.block)?
            .get(id.ordinal)
            .ok_or_else(|| cpu_source_sites_fault("original node ordinal is absent"))?;
        if node as *const Node as usize != self.node_record(id)?.address {
            return Err(cpu_source_sites_fault(
                "original node differs from its exact AST object",
            ));
        }
        Ok(node)
    }
    pub(crate) fn block_id(
        &self,
        body: &Block,
        budget: &mut o::CursorBudget,
    ) -> Result<CpuOriginalBlockId, o::CursorError> {
        budget.charge_metadata(
            usize::BITS as usize - self.blocks.len().leading_zeros() as usize + 2,
            0,
            0,
        )?;
        let id = *self
            .objects
            .get(&(body as *const Block as usize))
            .ok_or_else(|| cpu_source_sites_fault("block is not an original lexical Vec object"))?;
        if !std::ptr::eq(body, self.original_block(id)?) {
            return Err(cpu_source_sites_fault(
                "block does not belong to its original inventory",
            ));
        }
        Ok(id)
    }
    pub(crate) fn child(
        &self,
        node: CpuOriginalNodeId,
        role: CpuOriginalChildRole,
    ) -> Result<CpuOriginalBlockId, o::CursorError> {
        self.node_record(node)?
            .children
            .iter()
            .find_map(|(candidate, block)| (*candidate == role).then_some(*block))
            .ok_or_else(|| cpu_source_sites_fault("node has no such typed original child role"))
    }
    pub(crate) fn node_rows(
        &self,
        id: CpuOriginalNodeId,
    ) -> Result<(usize, usize, bool), o::CursorError> {
        let node = self.node_record(id)?;
        Ok((node.before, node.after, node.continues))
    }
    pub(crate) fn node_id(
        &self,
        block: CpuOriginalBlockId,
        ordinal: usize,
    ) -> Result<CpuOriginalNodeId, o::CursorError> {
        let id = CpuOriginalNodeId { block, ordinal };
        self.node_record(id)?;
        Ok(id)
    }
    pub(crate) fn original_root_node(
        &self,
        node: CpuOriginalNodeId,
    ) -> Result<&o::CpuSymbolicRootNode, o::CursorError> {
        Ok(&self.node_record(node)?.original)
    }
}

/// Exact original before/after type row checked by the actual annotator.
#[derive(Clone)]
pub(crate) struct CpuOriginalRowWitness(Rc<CpuFrozenRowCheck>);
impl std::fmt::Debug for CpuOriginalRowWitness {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("CpuOriginalRowWitness")
            .field("row", &self.0.row)
            .field("declaration", &self.0.declaration)
            .finish()
    }
}
impl CpuOriginalRowWitness {
    pub(super) fn retain(
        checked: CpuFrozenRowCheck,
        inventory: &CpuOriginalBlockInventory,
        node: CpuOriginalNodeId,
        after: bool,
        budget: &mut o::CursorBudget,
    ) -> Result<Self, o::CursorError> {
        let (before, output, _) = inventory.node_rows(node)?;
        if checked.source != inventory.source() as *const SourceProgram as usize
            || checked.declaration != inventory.interface.declaration()
            || checked.row != if after { output } else { before }
        {
            return Err(cpu_source_sites_fault(
                "node walk has a foreign original before/after row witness",
            ));
        }
        budget.charge_metadata(
            1,
            1,
            std::mem::size_of::<CpuFrozenRowCheck>() + 2 * std::mem::size_of::<usize>(),
        )?;
        Ok(Self(Rc::new(checked)))
    }
    pub(crate) fn row(&self) -> usize {
        self.0.row
    }
}

enum CpuOriginalInputOrigin {
    Native {
        frame: Rc<o::CpuSymbolicSourceFrame>,
    },
}
impl std::fmt::Debug for CpuOriginalInputOrigin {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Native { frame, .. } => out.debug_tuple("Native").field(frame).finish(),
        }
    }
}

/// One actual invocation of one registered Job: exact typed original Job,
/// actual entered source frame, and the complete actual entry boundary.
#[derive(Debug)]
pub(crate) struct CpuOriginalInputContext {
    inventory: Rc<CpuOriginalBlockInventory>,
    registered_job: usize,
    origin: CpuOriginalInputOrigin,
    entry: Rc<regions::CpuOriginalJointBoundary>,
    // Full correlated entry product, not its interface signature alone.
    product: Vec<(usize, regions::Shape)>,
}
impl CpuOriginalInputContext {
    pub(super) fn new(
        inventory: Rc<CpuOriginalBlockInventory>,
        frame: Rc<o::CpuSymbolicSourceFrame>,
        entry: Rc<regions::CpuOriginalJointBoundary>,
        product: Vec<(usize, regions::Shape)>,
        original_inputs: Vec<regions::CpuSymbolicNativeSourceCallValue>,
        registered_job: usize,
        budget: &mut o::CursorBudget,
    ) -> Result<Rc<Self>, o::CursorError> {
        if frame.source_program() != inventory.program()
            || frame.declaration() != inventory.interface.declaration()
            || entry.program() != inventory.program()
            || !Rc::ptr_eq(entry.interface(), &inventory.interface)
            || original_inputs.len() != inventory.interface.input_imports().len()
            || original_inputs.len() != inventory.interface.modes().len()
        {
            return Err(cpu_source_sites_fault(
                "original input context crosses its actual typed Job or invocation",
            ));
        }
        budget.charge_metadata(
            1,
            1,
            std::mem::size_of::<Self>() + 2 * std::mem::size_of::<usize>(),
        )?;
        Ok(Rc::new(Self {
            inventory,
            origin: CpuOriginalInputOrigin::Native { frame },
            entry,
            product,
            registered_job,
        }))
    }
    pub(crate) fn inventory(&self) -> &Rc<CpuOriginalBlockInventory> {
        &self.inventory
    }
    pub(crate) fn registered_job(&self) -> usize {
        self.registered_job
    }
    pub(crate) fn native_frame(&self) -> Result<&o::CpuSymbolicSourceFrame, o::CursorError> {
        Ok(self.native_frame_shared()?.as_ref())
    }
    pub(crate) fn native_frame_shared(
        &self,
    ) -> Result<&Rc<o::CpuSymbolicSourceFrame>, o::CursorError> {
        match &self.origin {
            CpuOriginalInputOrigin::Native { frame, .. } => Ok(frame),
        }
    }
    /// Static formal body provenance only; never the entered descriptor frame.
    pub(crate) fn original_native_frame(
        &self,
    ) -> Result<&o::CpuSymbolicSourceFrame, o::CursorError> {
        match &self.origin {
            CpuOriginalInputOrigin::Native { frame, .. } => Ok(frame),
        }
    }
    pub(crate) fn program(&self) -> &o::CpuSymbolicSourceProgram {
        self.inventory.program()
    }
    pub(crate) fn entry(&self) -> &Rc<regions::CpuOriginalJointBoundary> {
        &self.entry
    }
    fn validate_boundary(
        &self,
        boundary: &regions::CpuOriginalJointBoundary,
        budget: &mut o::CursorBudget,
    ) -> Result<(), o::CursorError> {
        budget.charge_metadata(1, 0, 0)?;
        if boundary.program() != self.inventory.program()
            || !Rc::ptr_eq(boundary.interface(), &self.inventory.interface)
        {
            return Err(cpu_source_sites_fault(
                "original boundary has another authentic typed Job context",
            ));
        }
        Ok(())
    }
    pub(crate) fn validate_frame(
        &self,
        frame: &o::CpuSymbolicSourceFrame,
        budget: &mut o::CursorBudget,
    ) -> Result<(), o::CursorError> {
        budget.charge_metadata(1, 0, 0)?;
        if !frame.same_original_invocation(self.native_frame()?) {
            return Err(cpu_source_sites_fault(
                "source site crosses its actual original invocation",
            ));
        }
        Ok(())
    }
}

#[derive(Debug)]
pub(crate) struct CpuOriginalBlockOpen {
    context: Rc<CpuOriginalInputContext>,
    block: CpuOriginalBlockId,
    parent: Option<Rc<CpuSymbolicSourceNodePermit>>,
    before: Rc<regions::CpuOriginalJointBoundary>,
}
impl CpuOriginalBlockOpen {
    pub(super) fn new(
        context: Rc<CpuOriginalInputContext>,
        block: CpuOriginalBlockId,
        parent: Option<Rc<CpuSymbolicSourceNodePermit>>,
        before: Rc<regions::CpuOriginalJointBoundary>,
        budget: &mut o::CursorBudget,
    ) -> Result<Rc<Self>, o::CursorError> {
        context.validate_boundary(&before, budget)?;
        let expected = context.inventory.block_parent(block)?;
        match (&parent, expected) {
            (None, None) if block == context.inventory.root() => {}
            (Some(permit), Some(edge))
                if permit.node == edge.parent_node
                    && permit
                        .walk_context()
                        .is_some_and(|actual| Rc::ptr_eq(actual, &context)) => {}
            _ => {
                return Err(cpu_source_sites_fault(
                    "opened block lacks its actual original parent node walk",
                ));
            }
        }
        budget.charge_metadata(
            1,
            1,
            std::mem::size_of::<Self>() + 2 * std::mem::size_of::<usize>(),
        )?;
        Ok(Rc::new(Self {
            context,
            block,
            parent,
            before,
        }))
    }
    pub(crate) fn parent(&self) -> Option<&Rc<CpuSymbolicSourceNodePermit>> {
        self.parent.as_ref()
    }
}

#[derive(Clone, Debug)]
enum CpuOriginalNodeAuthority {
    Walk {
        context: Rc<CpuOriginalInputContext>,
        block_open: Rc<CpuOriginalBlockOpen>,
        before: Rc<regions::CpuOriginalJointBoundary>,
    },
}
#[derive(Clone, Debug)]
pub(crate) struct CpuSymbolicSourceNodePermit {
    inventory: Rc<CpuOriginalBlockInventory>,
    node: CpuOriginalNodeId,
    original: o::CpuSymbolicRootNode,
    frame: Rc<o::CpuSymbolicSourceFrame>,
    before_type: CpuOriginalRowWitness,
    authority: CpuOriginalNodeAuthority,
}
impl CpuSymbolicSourceNodePermit {
    pub(super) fn walk(
        block_open: &Rc<CpuOriginalBlockOpen>,
        node: CpuOriginalNodeId,
        checked: CpuFrozenRowCheck,
        before: Rc<regions::CpuOriginalJointBoundary>,
        budget: &mut o::CursorBudget,
    ) -> Result<Rc<Self>, o::CursorError> {
        let context = &block_open.context;
        if node.block != block_open.block {
            return Err(cpu_source_sites_fault(
                "node permit is outside its actual opened original block",
            ));
        }
        context.validate_boundary(&before, budget)?;
        let before_type =
            CpuOriginalRowWitness::retain(checked, &context.inventory, node, false, budget)?;
        let original = context.inventory.original_root_node(node)?;
        let cost = original.source_inventory_copy_cost()?;
        budget.charge_metadata(
            cost.0.saturating_add(1),
            cost.0.saturating_add(1),
            cost.1.saturating_add(std::mem::size_of::<Self>()),
        )?;
        Ok(Rc::new(Self {
            inventory: Rc::clone(&context.inventory),
            node,
            original: original.clone(),
            frame: Rc::clone(context.native_frame_shared()?),
            before_type,
            authority: CpuOriginalNodeAuthority::Walk {
                context: Rc::clone(context),
                block_open: Rc::clone(block_open),
                before,
            },
        }))
    }
    pub(crate) fn program(&self) -> &o::CpuSymbolicSourceProgram {
        self.inventory.program()
    }
    pub(crate) fn inventory(&self) -> &Rc<CpuOriginalBlockInventory> {
        &self.inventory
    }
    pub(crate) fn original_node(&self) -> Result<&Node, o::CursorError> {
        self.inventory.original_node(self.node)
    }
    pub(crate) fn node_id(&self) -> CpuOriginalNodeId {
        self.node
    }
    pub(crate) fn root_node(&self) -> &o::CpuSymbolicRootNode {
        &self.original
    }
    pub(crate) fn frame(&self) -> &o::CpuSymbolicSourceFrame {
        &self.frame
    }
    pub(crate) fn frame_shared(&self) -> &Rc<o::CpuSymbolicSourceFrame> {
        &self.frame
    }
    pub(crate) fn before_type(&self) -> &CpuOriginalRowWitness {
        &self.before_type
    }
    pub(crate) fn walk_context(&self) -> Option<&Rc<CpuOriginalInputContext>> {
        match &self.authority {
            CpuOriginalNodeAuthority::Walk { context, .. } => Some(context),
        }
    }
    pub(crate) fn walk_before(&self) -> Option<&Rc<regions::CpuOriginalJointBoundary>> {
        match &self.authority {
            CpuOriginalNodeAuthority::Walk { before, .. } => Some(before),
        }
    }
    /// Retaining an existing permit shares its immutable Rc facts.
    pub(crate) fn copy_cost(&self) -> Result<(usize, usize), o::CursorError> {
        Ok((1, std::mem::size_of::<Rc<Self>>()))
    }
    pub(crate) fn block_open(&self) -> Option<&Rc<CpuOriginalBlockOpen>> {
        match &self.authority {
            CpuOriginalNodeAuthority::Walk { block_open, .. } => Some(block_open),
        }
    }
    pub(crate) fn matches_original_node(
        &self,
        original: &o::CpuSymbolicRootNode,
        frame: &o::CpuSymbolicSourceFrame,
        budget: &mut o::CursorBudget,
    ) -> Result<(), o::CursorError> {
        budget.charge_metadata(1, 0, 0)?;
        if !frame.same_original_invocation(&self.frame) {
            return Err(cpu_source_sites_fault(
                "source helper permit crosses its actual original invocation",
            ));
        }
        original.validate_same_original(&self.original, self.program(), budget)
    }
    pub(crate) fn source_site(
        &self,
        budget: &mut o::CursorBudget,
    ) -> Result<o::CpuSymbolicSourceSite, o::CursorError> {
        let cost = self.original.source_inventory_copy_cost()?;
        budget.charge_metadata(cost.0, cost.0, cost.1)?;
        Ok(o::CpuSymbolicSourceSite::Node(self.original.clone()))
    }
    /// Replay permits must also satisfy the kernel's sealed mapping for every
    /// actual event they authorize.
    pub(crate) fn authorize_replay_event(
        &self,
        _program: &o::CpuSymbolicSourceProgram,
        _kind: &o::CpuSymbolicSemanticEventKind,
        _budget: &mut o::CursorBudget,
    ) -> Result<(), o::CursorError> {
        match &self.authority {
            CpuOriginalNodeAuthority::Walk { .. } => Ok(()),
        }
    }
}

#[derive(Clone, Debug)]
enum CpuOriginalSiteBinding {
    Recorded,
}
#[derive(Clone, Debug)]
struct CpuOriginalReboundBlock {
    context: Rc<CpuOriginalInputContext>,
    block: CpuOriginalBlockId,
}

/// Lexical block entry. Invocation entry precedes the source tape and never
/// uses this site.
#[derive(Clone, Debug)]
pub(crate) struct CpuSymbolicSourceEntrySite {
    open: Rc<CpuOriginalBlockOpen>,
    region: Region,
    binding: CpuOriginalSiteBinding,
    rebound: Option<CpuOriginalReboundBlock>,
}
impl CpuSymbolicSourceEntrySite {
    pub(super) fn recorded(
        open: &Rc<CpuOriginalBlockOpen>,
        region: Region,
    ) -> Result<Self, o::CursorError> {
        if open.parent.is_none() {
            return Err(cpu_source_sites_fault(
                "invocation root block has no lexical EnterRegion site",
            ));
        }
        Ok(Self {
            open: Rc::clone(open),
            region,
            binding: CpuOriginalSiteBinding::Recorded,
            rebound: None,
        })
    }
    pub(crate) fn matches_source(&self, program: &o::CpuSymbolicSourceProgram) -> bool {
        self.open.context.program() == program
    }
    pub(crate) fn same_original(
        &self,
        other: &Self,
        budget: &mut o::CursorBudget,
    ) -> Result<bool, o::CursorError> {
        budget.charge_metadata(1, 0, 0)?;
        Ok(Rc::ptr_eq(&self.open, &other.open) && self.region == other.region)
    }
    pub(crate) fn copy_cost(&self) -> Result<(usize, usize), o::CursorError> {
        Ok((1, std::mem::size_of::<Self>()))
    }
    pub(crate) fn original_block(&self) -> CpuOriginalBlockId {
        self.rebound
            .as_ref()
            .map_or(self.open.block, |actual| actual.block)
    }
    pub(crate) fn context(&self) -> &Rc<CpuOriginalInputContext> {
        self.rebound
            .as_ref()
            .map_or(&self.open.context, |actual| &actual.context)
    }
    pub(crate) fn inventory(&self) -> &Rc<CpuOriginalBlockInventory> {
        &self.context().inventory
    }
    pub(crate) fn authorize_recording(
        &self,
        frame: &o::CpuSymbolicSourceFrame,
        program: &o::CpuSymbolicSourceProgram,
        kind: &o::CpuSymbolicSemanticEventKind,
        budget: &mut o::CursorBudget,
    ) -> Result<(), o::CursorError> {
        if !self.matches_source(program) {
            return Err(cpu_source_sites_fault(
                "block entry belongs to another original source",
            ));
        }
        match &self.binding {
            CpuOriginalSiteBinding::Recorded => {
                self.open.context.validate_frame(frame, budget)?;
                if !matches!(kind, o::CpuSymbolicSemanticEventKind::EnterRegion { region } if *region == self.region)
                {
                    return Err(cpu_source_sites_fault(
                        "block-open source token only permits its exact actual EnterRegion",
                    ));
                }
                Ok(())
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CpuOriginalLexicalBindingRole {
    Let(CpuOriginalNodeId),
    FieldProjection { parent: CpuOriginalNodeId },
    OctetProjection { parent: CpuOriginalNodeId },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CpuOriginalImplicitRole {
    BlockLocalRetire {
        binding: CpuOriginalLexicalBindingRole,
    },
    LexicalExit {
        binding: CpuOriginalLexicalBindingRole,
    },
    BlockLocalExport {
        bindings: Vec<(String, CpuOriginalLexicalBindingRole)>,
        stack_ordinal: usize,
    },
    WholeBlockCleanup,
    Export {
        ordinal: usize,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum CpuOriginalImplicitAction {
    EndBorrow,
    Retire { partial: bool },
    Export(o::CpuSymbolicDataCoordinate),
    ExitRegion(Region),
    BlockLocalExport(Rc<CpuOriginalBlockLocalExportGrant>),
    OrdinaryBlockCleanup,
}

/// Original block completion is issued only after every actual ordered node,
/// child walk, and helper receipt; implicit cleanup may still fail afterwards.
#[derive(Debug)]
pub(crate) struct CpuOriginalCompletedBlock {
    open: Rc<CpuOriginalBlockOpen>,
    boundary: Rc<regions::CpuOriginalJointBoundary>,
    walk: o::CpuSymbolicOriginalWalkReceipt,
    frontier: CpuOriginalFrontierRef,
    input_row: CpuOriginalBlockRowWitness,
    output_row: CpuOriginalBlockRowWitness,
}
impl CpuOriginalCompletedBlock {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn issue(
        open: Rc<CpuOriginalBlockOpen>,
        boundary: Rc<regions::CpuOriginalJointBoundary>,
        walk: o::CpuSymbolicOriginalWalkReceipt,
        frontier: CpuOriginalFrontierRef,
        input_row: CpuOriginalBlockRowWitness,
        output_row: CpuOriginalBlockRowWitness,
        owner: &mut CpuOriginalTraversalOwner,
        budget: &mut o::CursorBudget,
    ) -> Result<Rc<Self>, o::CursorError> {
        open.context.validate_boundary(&boundary, budget)?;
        if input_row.block != open.block
            || input_row.after
            || output_row.block != open.block
            || !output_row.after
            || !Arc::ptr_eq(&input_row.rows, open.context.inventory.interface.rows())
            || !Arc::ptr_eq(&output_row.rows, open.context.inventory.interface.rows())
        {
            return Err(cpu_source_sites_fault(
                "completed block rows are not its actual original input and output",
            ));
        }
        let state = owner.frontier(&frontier, budget)?;
        owner.context_for(&open.context, state.context, budget)?;
        if state.block != open.block
            || state.next != open.context.inventory.original_block(open.block)?.len()
        {
            return Err(cpu_source_sites_fault(
                "completed block lacks its exact complete ordered original AST traversal",
            ));
        }
        for actual in frontier.current.iter() {
            let path = owner.path(actual.semantic)?;
            if path.active.is_some()
                || actual.active.is_some()
                || !Rc::ptr_eq(&actual.context, &open.context)
                || actual.nodes.len() != state.next
            {
                return Err(cpu_source_sites_fault(
                    "completed block lost its exact correlated actual node prefix",
                ));
            }
            for (ordinal, local) in actual.nodes.iter().enumerate() {
                budget.charge_metadata(1, 0, 0)?;
                let CpuOriginalCheckedLocal::Actual(step) = local.receipt.as_ref();
                if step.permit.node != open.context.inventory.node_id(open.block, ordinal)?
                    || !Rc::ptr_eq(step.permit.require_walk_context()?, &open.context)
                {
                    return Err(cpu_source_sites_fault(
                        "completed block substituted another actual typed original node occurrence",
                    ));
                }
            }
        }
        walk.validate_complete_semantic_range(budget)?;
        if !walk
            .frame()
            .same_original_invocation(open.context.native_frame()?)
        {
            return Err(cpu_source_sites_fault(
                "completed original block crosses its actual invocation",
            ));
        }
        budget.charge_metadata(
            1,
            1,
            std::mem::size_of::<Self>() + 2 * std::mem::size_of::<usize>(),
        )?;
        let receipt = Rc::new(Self {
            open,
            boundary,
            walk,
            frontier,
            input_row,
            output_row,
        });
        owner.collect_completed(&receipt, budget)?;
        Ok(receipt)
    }
    pub(crate) fn block(&self) -> CpuOriginalBlockId {
        self.open.block
    }
    pub(crate) fn open(&self) -> &Rc<CpuOriginalBlockOpen> {
        &self.open
    }
    pub(crate) fn context(&self) -> &Rc<CpuOriginalInputContext> {
        &self.open.context
    }
    pub(crate) fn events(&self) -> &o::CpuSymbolicOriginalWalkReceipt {
        &self.walk
    }
    fn exit(
        self: &Rc<Self>,
        role: CpuOriginalImplicitRole,
        action: CpuOriginalImplicitAction,
    ) -> CpuSymbolicSourceExitSite {
        CpuSymbolicSourceExitSite {
            completed: Rc::clone(self),
            role,
            action,
            binding: CpuOriginalSiteBinding::Recorded,
            rebound: None,
        }
    }
    fn lexical_role(&self, binding: &CpuOriginalLexicalBindingRole) -> Result<(), o::CursorError> {
        let inventory = &self.open.context.inventory;
        let parent = match binding {
            CpuOriginalLexicalBindingRole::Let(node) => {
                if node.block != self.open.block
                    || !matches!(inventory.original_node(*node)?.kind, NodeKind::Let(_))
                {
                    return Err(cpu_source_sites_fault(
                        "implicit local retirement is not a binding introduced in this original block",
                    ));
                }
                return Ok(());
            }
            CpuOriginalLexicalBindingRole::FieldProjection { parent } => {
                if !matches!(
                    inventory.original_node(*parent)?.kind,
                    NodeKind::FieldWith { .. } | NodeKind::FieldWithExpr { .. }
                ) {
                    return Err(cpu_source_sites_fault(
                        "field projection exit has no original field-with node",
                    ));
                }
                parent
            }
            CpuOriginalLexicalBindingRole::OctetProjection { parent } => {
                if !matches!(
                    inventory.original_node(*parent)?.kind,
                    NodeKind::OctetWith { .. }
                ) {
                    return Err(cpu_source_sites_fault(
                        "octet projection exit has no original octet-with node",
                    ));
                }
                parent
            }
        };
        if !self
            .open
            .parent
            .as_ref()
            .is_some_and(|permit| permit.node == *parent)
        {
            return Err(cpu_source_sites_fault(
                "lexical projection exit is not this completed child block's parent",
            ));
        }
        Ok(())
    }
    pub(super) fn local_retirement(
        self: &Rc<Self>,
        binding: CpuOriginalLexicalBindingRole,
        partial: bool,
    ) -> Result<CpuSymbolicSourceExitSite, o::CursorError> {
        self.lexical_role(&binding)?;
        Ok(self.exit(
            CpuOriginalImplicitRole::BlockLocalRetire { binding },
            CpuOriginalImplicitAction::Retire { partial },
        ))
    }
    pub(super) fn local_end_borrow(
        self: &Rc<Self>,
        binding: CpuOriginalLexicalBindingRole,
    ) -> Result<CpuSymbolicSourceExitSite, o::CursorError> {
        self.lexical_role(&binding)?;
        Ok(self.exit(
            CpuOriginalImplicitRole::BlockLocalRetire { binding },
            CpuOriginalImplicitAction::EndBorrow,
        ))
    }
    pub(super) fn lexical_exit(
        self: &Rc<Self>,
        binding: CpuOriginalLexicalBindingRole,
        region: Region,
        budget: &mut o::CursorBudget,
    ) -> Result<CpuSymbolicSourceExitSite, o::CursorError> {
        if matches!(binding, CpuOriginalLexicalBindingRole::Let(_)) {
            return Err(cpu_source_sites_fault(
                "a local binding has no lexical region exit",
            ));
        }
        self.lexical_role(&binding)?;
        let mut entered = false;
        for event in self.walk.events() {
            budget.charge_metadata(1, 0, 0)?;
            if let o::CpuSymbolicSourceSite::Entry(site) = event.site()
                && Rc::ptr_eq(&site.open, &self.open)
            {
                if entered
                    || site.region != region
                    || !matches!(event.kind(), o::CpuSymbolicSemanticEventKind::EnterRegion { region: actual } if *actual == region)
                {
                    return Err(cpu_source_sites_fault(
                        "lexical exit does not match its single genuine original block entry",
                    ));
                }
                entered = true;
            }
        }
        if !entered {
            return Err(cpu_source_sites_fault(
                "lexical exit has no actual EnterRegion in this original block walk",
            ));
        }
        Ok(self.exit(
            CpuOriginalImplicitRole::LexicalExit { binding },
            CpuOriginalImplicitAction::ExitRegion(region),
        ))
    }
    pub(super) fn export(
        self: &Rc<Self>,
        coordinate: o::CpuSymbolicDataCoordinate,
    ) -> Result<CpuSymbolicSourceExitSite, o::CursorError> {
        self.require_invocation_root()?;
        let o::CpuSymbolicDataCoordinate::Output { ordinal, .. } = &coordinate else {
            return Err(cpu_source_sites_fault(
                "implicit source export requires an original declared result ordinal",
            ));
        };
        let ordinal = *ordinal;
        if self
            .open
            .context
            .inventory
            .interface
            .output_imports()
            .get(ordinal)
            .is_none()
        {
            return Err(cpu_source_sites_fault(
                "implicit export exceeds its complete original output interface",
            ));
        }
        Ok(self.exit(
            CpuOriginalImplicitRole::Export { ordinal },
            CpuOriginalImplicitAction::Export(coordinate),
        ))
    }
    fn require_invocation_root(&self) -> Result<(), o::CursorError> {
        if self.open.block != self.open.context.inventory.root() || self.open.parent.is_some() {
            return Err(cpu_source_sites_fault(
                "implicit invocation boundary requires its completed actual original root block",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub(crate) struct CpuSymbolicSourceExitSite {
    completed: Rc<CpuOriginalCompletedBlock>,
    role: CpuOriginalImplicitRole,
    action: CpuOriginalImplicitAction,
    binding: CpuOriginalSiteBinding,
    rebound: Option<CpuOriginalReboundBlock>,
}
impl CpuSymbolicSourceExitSite {
    pub(crate) fn matches_source(&self, program: &o::CpuSymbolicSourceProgram) -> bool {
        self.completed.open.context.program() == program
    }
    pub(crate) fn same_original(
        &self,
        other: &Self,
        budget: &mut o::CursorBudget,
    ) -> Result<bool, o::CursorError> {
        budget.charge_metadata(1, 0, 0)?;
        Ok(Rc::ptr_eq(&self.completed, &other.completed)
            && self.role == other.role
            && self.action == other.action)
    }
    pub(crate) fn copy_cost(&self) -> Result<(usize, usize), o::CursorError> {
        if let CpuOriginalImplicitAction::BlockLocalExport(grant) = &self.action {
            let (entries, bytes) = grant.role_copy_cost()?;
            return Ok((
                entries
                    .checked_add(1)
                    .ok_or_else(|| cpu_source_sites_limit("local export site size overflow"))?,
                bytes
                    .checked_add(std::mem::size_of::<Self>())
                    .ok_or_else(|| cpu_source_sites_limit("local export site bytes overflow"))?,
            ));
        }
        let path = match &self.action {
            CpuOriginalImplicitAction::Export(o::CpuSymbolicDataCoordinate::Output {
                path,
                ..
            }) => path.len(),
            CpuOriginalImplicitAction::Export(o::CpuSymbolicDataCoordinate::Packet {
                origin,
                ..
            }) => origin
                .control_path
                .len()
                .checked_add(origin.projection.len())
                .ok_or_else(|| cpu_source_sites_limit("implicit packet path overflow"))?,
            CpuOriginalImplicitAction::Retire { .. }
            | CpuOriginalImplicitAction::EndBorrow
            | CpuOriginalImplicitAction::ExitRegion(_)
            | CpuOriginalImplicitAction::OrdinaryBlockCleanup => 0,
            CpuOriginalImplicitAction::BlockLocalExport(_) => unreachable!(),
        };
        Ok((
            path.checked_add(1)
                .ok_or_else(|| cpu_source_sites_limit("implicit source site size overflow"))?,
            path.checked_mul(std::mem::size_of::<usize>())
                .and_then(|n| n.checked_add(std::mem::size_of::<Self>()))
                .ok_or_else(|| cpu_source_sites_limit("implicit source site bytes overflow"))?,
        ))
    }
    pub(crate) fn authorize_recording(
        &self,
        frame: &o::CpuSymbolicSourceFrame,
        program: &o::CpuSymbolicSourceProgram,
        kind: &o::CpuSymbolicSemanticEventKind,
        budget: &mut o::CursorBudget,
    ) -> Result<(), o::CursorError> {
        use o::CpuSymbolicSemanticEventKind as K;
        if !self.matches_source(program) {
            return Err(cpu_source_sites_fault(
                "implicit source action belongs to another original source",
            ));
        }
        let rebound = false;
        let permitted = match (&self.action, kind) {
            (CpuOriginalImplicitAction::Retire { partial: expected }, K::Retire { partial }) => {
                expected == partial
            }
            (CpuOriginalImplicitAction::EndBorrow, K::EndBorrow) => true,
            (CpuOriginalImplicitAction::Export(expected), K::Export { coordinate }) => {
                expected == coordinate
            }
            (CpuOriginalImplicitAction::ExitRegion(expected), K::ExitRegion { region }) => {
                rebound || expected == region
            }
            (CpuOriginalImplicitAction::BlockLocalExport(_), K::Move) => true,
            (CpuOriginalImplicitAction::OrdinaryBlockCleanup, K::OrdinaryBlockCleanup) => true,
            _ => false,
        };
        if !permitted {
            return Err(cpu_source_sites_fault(
                "completed original block only permits its exact implicit retirement/export/exit role",
            ));
        }
        match &self.binding {
            CpuOriginalSiteBinding::Recorded => {
                self.completed.open.context.validate_frame(frame, budget)
            }
        }
    }
    pub(crate) fn role(&self) -> &CpuOriginalImplicitRole {
        &self.role
    }
    pub(crate) fn completed(&self) -> &Rc<CpuOriginalCompletedBlock> {
        &self.completed
    }
    pub(crate) fn context(&self) -> &Rc<CpuOriginalInputContext> {
        self.rebound
            .as_ref()
            .map_or(&self.completed.open.context, |actual| &actual.context)
    }
    pub(crate) fn original_block(&self) -> CpuOriginalBlockId {
        self.rebound
            .as_ref()
            .map_or(self.completed.block(), |actual| actual.block)
    }
    pub(crate) fn validate_completed_block(
        &self,
        completed: &Rc<CpuOriginalCompletedBlock>,
        budget: &mut o::CursorBudget,
    ) -> Result<(), o::CursorError> {
        budget.charge_metadata(1, 0, 0)?;
        if !Rc::ptr_eq(&self.completed, completed) {
            return Err(cpu_source_sites_fault(
                "implicit source action belongs to another actually completed original block",
            ));
        }
        Ok(())
    }
}

/// Exact actual typed ABI input authority for one entered source frame. It is
/// issued before the input context exists, because initial storage links must
/// be registered before the entry boundary is frozen. It authorizes no body
/// event and no header role; typed header classification is the kernel's
/// projected-header birth, not this permit.
#[derive(Clone, Debug)]
pub(crate) struct CpuSymbolicSourceEntryPermit {
    inventory: Rc<CpuOriginalBlockInventory>,
    frame: Rc<o::CpuSymbolicSourceFrame>,
}
impl CpuSymbolicSourceEntryPermit {
    pub(super) fn new(
        inventory: &Rc<CpuOriginalBlockInventory>,
        frame: &Rc<o::CpuSymbolicSourceFrame>,
        budget: &mut o::CursorBudget,
    ) -> Result<Self, o::CursorError> {
        if frame.source_program() != inventory.program()
            || frame.declaration() != inventory.interface.declaration()
        {
            return Err(cpu_source_sites_fault(
                "entry permit crosses its actual typed Job or source frame",
            ));
        }
        budget.charge_metadata(1, 1, std::mem::size_of::<Self>())?;
        Ok(Self {
            inventory: Rc::clone(inventory),
            frame: Rc::clone(frame),
        })
    }
    pub(crate) fn frame(&self) -> &o::CpuSymbolicSourceFrame {
        &self.frame
    }
    pub(crate) fn inventory(&self) -> &Rc<CpuOriginalBlockInventory> {
        &self.inventory
    }
    pub(crate) fn matches_data_input(
        &self,
        coordinate: &o::CpuSymbolicEntryCoordinate,
        frame: &o::CpuSymbolicSourceFrame,
        snapshot: &o::CpuStorageSnapshot,
        budget: &mut o::CursorBudget,
    ) -> Result<(), o::CursorError> {
        budget.charge_metadata(1, 0, 0)?;
        if !frame.same_original_invocation(&self.frame) {
            return Err(cpu_source_sites_fault(
                "data input crosses its actual entered source frame",
            ));
        }
        match coordinate {
            o::CpuSymbolicEntryCoordinate::Input { ordinal, .. } => {
                if self
                    .inventory
                    .interface
                    .input_imports()
                    .get(*ordinal)
                    .is_none()
                {
                    return Err(cpu_source_sites_fault(
                        "data input exceeds its exact original typed interface",
                    ));
                }
            }
            o::CpuSymbolicEntryCoordinate::Inherited(_) => {}
            o::CpuSymbolicEntryCoordinate::QueueMember { .. } => {
                return Err(cpu_source_sites_fault(
                    "queue membership cannot use original ABI entry authority",
                ));
            }
        }
        frame.validate_exact_input_snapshot(coordinate, snapshot, budget)
    }
}

impl o::CpuWholeCallAlpha for CpuOriginalChildRole {
    fn cpu_alpha(&mut self, io: &mut o::CpuWholeCallAlphaIo<'_>) -> Result<(), o::CursorError> {
        io.atom(self)
    }
}
impl o::CpuWholeCallAlpha for CpuOriginalLexicalBindingRole {
    fn cpu_alpha(&mut self, io: &mut o::CpuWholeCallAlphaIo<'_>) -> Result<(), o::CursorError> {
        io.atom(self)
    }
}
impl o::CpuWholeCallAlpha for CpuOriginalImplicitRole {
    fn cpu_alpha(&mut self, io: &mut o::CpuWholeCallAlphaIo<'_>) -> Result<(), o::CursorError> {
        io.atom(self)
    }
}
// Pure semantic visitors. Nominal open/completed/failure tokens stay only in
// live proof issuers; graphs receive the typed original identity.
impl o::CpuWholeCallAlpha for CpuOriginalNodeId {
    fn cpu_alpha(&mut self, io: &mut o::CpuWholeCallAlphaIo<'_>) -> Result<(), o::CursorError> {
        io.record("OriginalTypedNode", |io| {
            io.field("block", &mut self.block.0)?;
            io.field("ordinal", &mut self.ordinal)
        })
    }
}
impl o::CpuWholeCallAlpha for CpuOriginalBlockPath {
    fn cpu_alpha(&mut self, io: &mut o::CpuWholeCallAlphaIo<'_>) -> Result<(), o::CursorError> {
        io.record("OriginalTypedBlockPath", |io| {
            for edge in self.0.iter() {
                let mut parent = edge.parent_node;
                let mut role = edge.role;
                io.record("OriginalBlockEdge", |io| {
                    io.field("parent", &mut parent)?;
                    io.atom(&mut role)
                })?;
            }
            Ok(())
        })
    }
    fn cpu_alpha_copy_cost(&self) -> Result<(usize, usize), o::CursorError> {
        Ok((1, std::mem::size_of::<Self>()))
    }
}
impl o::CpuWholeCallAlpha for CpuSymbolicSourceEntrySite {
    fn cpu_alpha(&mut self, io: &mut o::CpuWholeCallAlphaIo<'_>) -> Result<(), o::CursorError> {
        io.record("OriginalLexicalBlockEntry", |io| {
            let mut declaration = self.open.context.inventory.interface.declaration();
            let mut path = self
                .open
                .context
                .inventory
                .block_path(self.open.block)?
                .clone();
            io.field("declaration", &mut declaration)?;
            io.field("path", &mut path)?;
            io.field("region", &mut self.region)
        })
    }
    fn cpu_alpha_copy_cost(&self) -> Result<(usize, usize), o::CursorError> {
        self.copy_cost()
    }
}
impl o::CpuWholeCallAlpha for CpuSymbolicSourceExitSite {
    fn cpu_alpha(&mut self, io: &mut o::CpuWholeCallAlphaIo<'_>) -> Result<(), o::CursorError> {
        io.record("OriginalImplicitBlockAction", |io| {
            let mut declaration = self
                .completed
                .open
                .context
                .inventory
                .interface
                .declaration();
            let mut path = self
                .completed
                .open
                .context
                .inventory
                .block_path(self.completed.open.block)?
                .clone();
            io.field("declaration", &mut declaration)?;
            io.field("path", &mut path)?;
            match &self.role {
                CpuOriginalImplicitRole::BlockLocalRetire { binding }
                | CpuOriginalImplicitRole::LexicalExit { binding } => {
                    let mut binding = binding.clone();
                    io.record("LexicalRole", |io| io.atom(&mut binding))?;
                }
                CpuOriginalImplicitRole::Export { ordinal } => {
                    let mut ordinal = *ordinal;
                    let mut role = self.role.clone();
                    io.record("InterfaceRole", |io| {
                        io.atom(&mut role)?;
                        io.field("ordinal", &mut ordinal)
                    })?;
                }
                CpuOriginalImplicitRole::BlockLocalExport {
                    bindings,
                    stack_ordinal,
                } => io.record("BlockLocalExport", |io| {
                    io.borrowed_field("bindings", bindings)?;
                    io.borrowed_field("stack-ordinal", stack_ordinal)
                })?,
                CpuOriginalImplicitRole::WholeBlockCleanup => {
                    io.record("WholeBlockCleanup", |_| Ok(()))?
                }
            }
            match &mut self.action {
                CpuOriginalImplicitAction::Retire { partial } => {
                    io.record("Retire", |io| io.field("partial", partial))
                }
                CpuOriginalImplicitAction::EndBorrow => io.record("EndBorrow", |_| Ok(())),
                CpuOriginalImplicitAction::Export(coordinate) => {
                    io.record("Export", |io| io.field("coordinate", coordinate))
                }
                CpuOriginalImplicitAction::ExitRegion(region) => {
                    io.record("ExitRegion", |io| io.field("region", region))
                }
                CpuOriginalImplicitAction::BlockLocalExport(grant) => grant.cpu_alpha_site(io),
                CpuOriginalImplicitAction::OrdinaryBlockCleanup => {
                    io.record("OrdinaryBlockCleanup", |_| Ok(()))
                }
            }
        })
    }
    fn cpu_alpha_copy_cost(&self) -> Result<(usize, usize), o::CursorError> {
        self.copy_cost()
    }
}

include!("cpu_source_block_rows.rs");
include!("cpu_source_finite.rs");
include!("cpu_source_dispatch.rs");
include!("cpu_source_lower.rs");
include!("cpu_source_stops.rs");
include!("cpu_source_descriptors.rs");
include!("cpu_source_cleanup.rs");
include!("cpu_source_cleanup_grants.rs");
include!("cpu_source_cleanup_grant_hooks.rs");
include!("cpu_source_control_registry.rs");

// ---- descriptor raw observations (dispatch/block/call/scope-exit) ----

// ---- descriptor function-exit raw observation ----

// ---- descriptor copy raw observations ----

// ---- header projection layout ----

pub(crate) struct CpuOriginalHeaderProjectionLeaf {
    binding: Rc<o::CpuSymbolicBottomTypeBinding>,
}
impl CpuOriginalHeaderProjectionLeaf {
    pub(crate) fn binding(&self) -> &Rc<o::CpuSymbolicBottomTypeBinding> {
        &self.binding
    }
}

pub(crate) struct CpuOriginalSharedValueLayoutNode {
    binding: Rc<o::CpuSymbolicBottomTypeBinding>,
}
impl CpuOriginalSharedValueLayoutNode {
    pub(crate) fn binding(&self) -> &Rc<o::CpuSymbolicBottomTypeBinding> {
        &self.binding
    }
}

pub(crate) struct CpuOriginalSharedValueLayout {
    root_binding: Rc<o::CpuSymbolicBottomTypeBinding>,
    leaves: Vec<CpuOriginalHeaderProjectionLeaf>,
    nodes: Vec<CpuOriginalSharedValueLayoutNode>,
    input_physical: Option<Vec<(Vec<usize>, o::CpuSymbolicBottomStorageSnapshot)>>,
    input_logical_snapshot: Option<o::CpuSymbolicBottomLogicalSnapshot>,
}
impl CpuOriginalSharedValueLayout {
    pub(crate) fn root_binding(&self) -> &Rc<o::CpuSymbolicBottomTypeBinding> {
        &self.root_binding
    }
    pub(crate) fn leaves(&self) -> &[CpuOriginalHeaderProjectionLeaf] {
        &self.leaves
    }
    pub(crate) fn nodes(&self) -> &[CpuOriginalSharedValueLayoutNode] {
        &self.nodes
    }
    pub(crate) fn input_physical(
        &self,
    ) -> Option<&[(Vec<usize>, o::CpuSymbolicBottomStorageSnapshot)]> {
        self.input_physical.as_deref()
    }
    pub(crate) fn input_logical_snapshot(&self) -> Option<&o::CpuSymbolicBottomLogicalSnapshot> {
        self.input_logical_snapshot.as_ref()
    }
}
