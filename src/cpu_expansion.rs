//! Canonical specialization lineage paired with emitted CPU AST nodes.
//! These immutable compiler facts grant no ownership or execution authority.
use super::*;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CpuAstChild {
    Scope,
    CpuArm(usize),
    SharedSuccess,
    SharedFailure,
    VariantArm(usize),
    Then,
    Else,
    Condition,
    LoopBody,
    OctetBody,
    FieldBody,
}
impl CpuAstChild {
    pub(crate) fn body(self, node: &ast::Node) -> Result<&ast::Block, Diagnostic> {
        use ast::{CpuOperation as C, NodeKind as N};
        let body = match (self, &node.kind) {
            (Self::Scope, N::Cpu(C::Scope { body, .. })) => Some(body),
            (Self::CpuArm(i), N::Cpu(C::Match { arms, .. })) => arms.get(i),
            (Self::SharedSuccess, N::SharedMatch { success_body, .. }) => Some(success_body),
            (Self::SharedFailure, N::SharedMatch { failure_body, .. }) => Some(failure_body),
            (
                Self::VariantArm(i),
                N::VariantMatch { arms, .. } | N::VariantMatchExpr { arms, .. },
            ) => arms.get(i).map(|(_, body)| body),
            (Self::Then, N::If { then_body, .. }) => Some(then_body),
            (Self::Else, N::If { else_body, .. }) => Some(else_body),
            (Self::Condition, N::While { condition, .. }) => Some(condition),
            (Self::LoopBody, N::While { body, .. }) => Some(body),
            (Self::OctetBody, N::OctetWith { body, .. }) => Some(body),
            (Self::FieldBody, N::FieldWith { body, .. } | N::FieldWithExpr { body, .. }) => {
                Some(body)
            }
            _ => None,
        };
        body.ok_or_else(|| fail("CPU001", "original AST child does not exist", node.span))
    }
}

// Persistent paths share parent prefixes. No per-descendant path-vector copies.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct CpuOriginalBodyPath {
    declaration: usize,
    parent: Option<(Arc<CpuOriginalNodePath>, CpuAstChild)>,
}
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct CpuOriginalNodePath {
    body: Arc<CpuOriginalBodyPath>,
    index: usize,
}
impl CpuOriginalBodyPath {
    pub(crate) fn resolve<'a>(
        &self,
        source: &'a ast::SourceProgram,
    ) -> Result<&'a ast::Block, Diagnostic> {
        match &self.parent {
            Some((node, child)) => child.body(node.resolve(source)?),
            None => match source.declarations.get(self.declaration) {
                Some(ast::Declaration::Function(function)) => Ok(&function.body),
                Some(ast::Declaration::GenericWord(word)) => Ok(&word.body),
                None => Err(fail(
                    "CPU001",
                    "original declaration is outside source",
                    Span::default(),
                )),
            },
        }
    }
    pub(crate) fn enclosing_span(&self, source: &ast::SourceProgram) -> Result<Span, Diagnostic> {
        match &self.parent {
            Some((node, _)) => node.resolve(source).map(|node| node.span),
            None => match source.declarations.get(self.declaration) {
                Some(ast::Declaration::Function(function)) => Ok(function.span),
                Some(ast::Declaration::GenericWord(word)) => Ok(word.span),
                None => Err(fail(
                    "CPU001",
                    "original body declaration is absent",
                    Span::default(),
                )),
            },
        }
    }
}
impl CpuOriginalNodePath {
    pub(crate) fn declaration(&self) -> usize {
        self.body.declaration
    }
    pub(crate) fn resolve<'a>(
        &self,
        source: &'a ast::SourceProgram,
    ) -> Result<&'a ast::Node, Diagnostic> {
        self.body.resolve(source)?.get(self.index).ok_or_else(|| {
            fail(
                "CPU001",
                "original node is outside its emitted source body",
                Span::default(),
            )
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CpuGeneratedNodeRole {
    Direct,
    OwningVariantMatch,
    CopyVariantBinding,
    CopyVariantTestRead { arm: usize, tag: usize },
    CopyVariantTest { arm: usize, tag: usize },
    CopyVariantBranch { arm: usize, tag: usize },
    CopyVariantPayloadRead { arm: usize, tag: usize },
    CopyVariantPayload { arm: usize, tag: usize },
    CopyVariantExhausted,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CpuGeneratedBodyRole {
    CopyVariantTail { next_arm: usize },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CpuBodyOrigin {
    Original(Arc<CpuOriginalBodyPath>),
    Generated {
        node: Arc<CpuOriginalNodePath>,
        role: CpuGeneratedBodyRole,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CpuNodeOrigin {
    original: Arc<CpuOriginalNodePath>,
    role: CpuGeneratedNodeRole,
}
impl CpuNodeOrigin {
    pub(crate) fn original(&self) -> &CpuOriginalNodePath {
        &self.original
    }
}

#[derive(Debug)]
pub(super) struct CpuLineageNode {
    origin: Arc<CpuNodeOrigin>,
    children: Vec<(CpuAstChild, CpuLineageBlock)>,
    emitted_node: Option<usize>,
}
#[derive(Debug)]
pub(super) struct CpuLineageBlock {
    origin: Arc<CpuBodyOrigin>,
    nodes: Vec<CpuLineageNode>,
}
pub(super) struct CpuBuiltBlock {
    pub(super) body: ast::Block,
    pub(super) lineage: Option<CpuLineageBlock>,
}
pub(super) struct CpuBuiltKind {
    pub(super) kind: ast::NodeKind,
    pub(super) lineage: Option<CpuLineageNode>,
}
impl CpuBuiltBlock {
    fn new(origin: Option<CpuBodyOrigin>) -> Self {
        Self {
            body: Vec::new(),
            lineage: origin.map(|origin| CpuLineageBlock {
                origin: Arc::new(origin),
                nodes: Vec::new(),
            }),
        }
    }
    fn push(
        &mut self,
        kind: ast::NodeKind,
        span: Span,
        lineage: Option<CpuLineageNode>,
    ) -> Result<(), Diagnostic> {
        match (&mut self.lineage, lineage) {
            (Some(block), Some(lineage)) => block.nodes.push(lineage),
            (None, None) => {}
            _ => {
                return Err(fail(
                    "CPU001",
                    "canonical expansion lost its paired node lineage",
                    span,
                ));
            }
        }
        self.body.push(ast::Node { kind, span });
        Ok(())
    }
    fn append(&mut self, mut tail: Self, span: Span) -> Result<(), Diagnostic> {
        match (&mut self.lineage, tail.lineage.take()) {
            (Some(block), Some(tail)) => block.nodes.extend(tail.nodes),
            (None, None) => {}
            _ => {
                return Err(fail(
                    "CPU001",
                    "canonical expansion lost its paired body lineage",
                    span,
                ));
            }
        }
        self.body.extend(tail.body);
        Ok(())
    }
}

#[derive(Debug)]
pub(super) struct CpuFunctionLineage {
    declaration: usize,
    template: Option<u32>,
    arguments: Arc<[ast::Type]>,
    body: CpuLineageBlock,
}
#[derive(Debug)]
pub(crate) struct CpuExpansion {
    source: Arc<ast::SourceProgram>,
    functions: Vec<CpuFunctionLineage>,
    emitted_functions: usize,
}
// The bound maps contain pointers into the exact retained Program. Paths are
// locators carried from emission, not evidence inferred from concrete AST shape.
#[derive(Debug)]
pub(crate) struct CpuBoundExpansion {
    expansion: Arc<CpuExpansion>,
    program: Arc<ast::Program>,
    nodes: BTreeMap<(usize, usize), Arc<CpuNodeOrigin>>,
    bodies: BTreeMap<(usize, Option<usize>, Option<CpuAstChild>), Arc<CpuBodyOrigin>>,
}
impl CpuExpansion {
    pub(crate) fn source(&self) -> &Arc<ast::SourceProgram> {
        &self.source
    }
    pub(crate) fn bind(
        self: &Arc<Self>,
        program: &Arc<ast::Program>,
        limits: &crate::Limits,
    ) -> Result<Arc<CpuBoundExpansion>, Diagnostic> {
        if self.functions.len() != program.functions.len()
            || self.emitted_functions != program.functions.as_ptr() as usize
        {
            return Err(fail(
                "CPU001",
                "canonical expansion function inventory changed",
                Span::default(),
            ));
        }
        let mut bound = CpuBoundExpansion {
            expansion: Arc::clone(self),
            program: Arc::clone(program),
            nodes: BTreeMap::new(),
            bodies: BTreeMap::new(),
        };
        let mut remaining = limits.max_steps.min(8_000_000);
        for (function, (actual, emitted)) in
            program.functions.iter().zip(&self.functions).enumerate()
        {
            bound.bind_body(
                function,
                None,
                None,
                &actual.body,
                &emitted.body,
                &mut remaining,
                0,
                limits,
            )?;
        }
        Ok(Arc::new(bound))
    }
}
impl CpuBoundExpansion {
    pub(crate) fn source(&self) -> &ast::SourceProgram {
        &self.expansion.source
    }
    pub(crate) fn program(&self) -> &ast::Program {
        &self.program
    }
    pub(crate) fn function(
        &self,
        function: usize,
    ) -> Result<(usize, Option<u32>, &[ast::Type]), Diagnostic> {
        self.expansion
            .functions
            .get(function)
            .map(|entry| (entry.declaration, entry.template, entry.arguments.as_ref()))
            .ok_or_else(|| {
                fail(
                    "CPU001",
                    "function lacks its canonical emitted lineage",
                    Span::default(),
                )
            })
    }
    pub(crate) fn node(
        &self,
        function: usize,
        node: &ast::Node,
    ) -> Result<&Arc<CpuNodeOrigin>, Diagnostic> {
        self.nodes
            .get(&(function, node as *const ast::Node as usize))
            .ok_or_else(|| {
                fail(
                    "CPU001",
                    "node lacks its exact canonical emitted lineage",
                    node.span,
                )
            })
    }
    pub(crate) fn body(
        &self,
        function: usize,
        parent: Option<&ast::Node>,
        edge: Option<CpuAstChild>,
    ) -> Result<&Arc<CpuBodyOrigin>, Diagnostic> {
        self.bodies
            .get(&(
                function,
                parent.map(|node| node as *const ast::Node as usize),
                edge,
            ))
            .ok_or_else(|| {
                fail(
                    "CPU001",
                    "body lacks its exact canonical emitted lineage",
                    Span::default(),
                )
            })
    }
    pub(crate) fn node_key(
        &self,
        function: usize,
        pointer: usize,
    ) -> Result<&Arc<CpuNodeOrigin>, Diagnostic> {
        self.nodes.get(&(function, pointer)).ok_or_else(|| {
            fail(
                "CPU001",
                "concrete node key has no genuine emitted lineage",
                Span::default(),
            )
        })
    }
    pub(crate) fn body_key(
        &self,
        function: usize,
        parent: Option<usize>,
        edge: Option<CpuAstChild>,
    ) -> Result<&Arc<CpuBodyOrigin>, Diagnostic> {
        self.bodies.get(&(function, parent, edge)).ok_or_else(|| {
            fail(
                "CPU001",
                "concrete body key has no genuine emitted lineage",
                Span::default(),
            )
        })
    }
    #[allow(clippy::too_many_arguments)]
    fn bind_body(
        &mut self,
        function: usize,
        parent: Option<&ast::Node>,
        edge: Option<CpuAstChild>,
        actual: &ast::Block,
        lineage: &CpuLineageBlock,
        remaining: &mut usize,
        depth: usize,
        limits: &crate::Limits,
    ) -> Result<(), Diagnostic> {
        if depth > limits.max_depth.min(256) || actual.len() != lineage.nodes.len() {
            return Err(fail(
                "CPU001",
                "canonical emitted body shape changed",
                Span::default(),
            ));
        }
        *remaining = remaining
            .checked_sub(actual.len().saturating_add(1))
            .ok_or_else(|| {
                fail(
                    "G900",
                    "canonical lineage binding work exhausted",
                    Span::default(),
                )
            })?;
        let key = (
            function,
            parent.map(|node| node as *const ast::Node as usize),
            edge,
        );
        if self
            .bodies
            .insert(key, Arc::clone(&lineage.origin))
            .is_some()
        {
            return Err(fail(
                "CPU001",
                "duplicate canonical emitted body",
                Span::default(),
            ));
        }
        for (node, lineage) in actual.iter().zip(&lineage.nodes) {
            if lineage.emitted_node != Some(node as *const ast::Node as usize) {
                return Err(fail(
                    "CPU001",
                    "canonical lineage was paired with another concrete AST allocation",
                    node.span,
                ));
            }
            if self
                .nodes
                .insert(
                    (function, node as *const _ as usize),
                    Arc::clone(&lineage.origin),
                )
                .is_some()
            {
                return Err(fail(
                    "CPU001",
                    "duplicate canonical emitted node",
                    node.span,
                ));
            }
            let mut expected = 0usize;
            cpu_for_each_child(&node.kind, |_, _| {
                expected += 1;
                Ok(())
            })?;
            if expected != lineage.children.len() {
                return Err(fail(
                    "CPU001",
                    "canonical emitted child inventory changed",
                    node.span,
                ));
            }
            for (child, body) in &lineage.children {
                self.bind_body(
                    function,
                    Some(node),
                    Some(*child),
                    child.body(node)?,
                    body,
                    remaining,
                    depth + 1,
                    limits,
                )?;
            }
        }
        Ok(())
    }
}

// This exhaustive child enumeration is used only to bind already emitted paired
// lineage, not to specialize, reconstruct lineage, or compare unrelated ASTs.
pub(crate) fn cpu_for_each_child(
    kind: &ast::NodeKind,
    mut f: impl FnMut(CpuAstChild, &ast::Block) -> Result<(), Diagnostic>,
) -> Result<(), Diagnostic> {
    use ast::{CpuOperation as C, NodeKind as N};
    match kind {
        N::Cpu(C::Scope { body, .. }) => f(CpuAstChild::Scope, body)?,
        N::Cpu(C::Match { arms, .. }) => {
            for (index, body) in arms.iter().enumerate() {
                f(CpuAstChild::CpuArm(index), body)?;
            }
        }
        N::SharedMatch {
            success_body,
            failure_body,
            ..
        } => {
            f(CpuAstChild::SharedSuccess, success_body)?;
            f(CpuAstChild::SharedFailure, failure_body)?;
        }
        N::VariantMatch { arms, .. } | N::VariantMatchExpr { arms, .. } => {
            for (index, (_, body)) in arms.iter().enumerate() {
                f(CpuAstChild::VariantArm(index), body)?;
            }
        }
        N::If {
            then_body,
            else_body,
        } => {
            f(CpuAstChild::Then, then_body)?;
            f(CpuAstChild::Else, else_body)?;
        }
        N::While { condition, body } => {
            f(CpuAstChild::Condition, condition)?;
            f(CpuAstChild::LoopBody, body)?;
        }
        N::OctetWith { body, .. } => f(CpuAstChild::OctetBody, body)?,
        N::FieldWith { body, .. } | N::FieldWithExpr { body, .. } => {
            f(CpuAstChild::FieldBody, body)?
        }
        N::Cpu(
            C::Spawn { .. }
            | C::ChannelNew { .. }
            | C::Channel { .. }
            | C::Atomic { .. }
            | C::Join
            | C::Cancel { .. }
            | C::CancelCurrent
            | C::Cancelled
            | C::WaitCancelled
            | C::ErrorPropagate,
        )
        | N::SharedOperation { .. }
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

impl Engine<'_> {
    pub(super) fn cpu_root(
        &mut self,
        enabled: bool,
        declaration: usize,
        span: Span,
    ) -> Result<Option<Arc<CpuOriginalBodyPath>>, Diagnostic> {
        if !enabled {
            return Ok(None);
        }
        self.budget
            .bytes(std::mem::size_of::<CpuOriginalBodyPath>() + 32, span)?;
        Ok(Some(Arc::new(CpuOriginalBodyPath {
            declaration,
            parent: None,
        })))
    }
    fn cpu_node(
        &mut self,
        body: &Option<Arc<CpuOriginalBodyPath>>,
        index: usize,
        span: Span,
    ) -> Result<Option<Arc<CpuOriginalNodePath>>, Diagnostic> {
        let Some(body) = body else {
            return Ok(None);
        };
        self.budget
            .bytes(std::mem::size_of::<CpuOriginalNodePath>() + 32, span)?;
        Ok(Some(Arc::new(CpuOriginalNodePath {
            body: Arc::clone(body),
            index,
        })))
    }
    fn cpu_child(
        &mut self,
        node: &Option<Arc<CpuOriginalNodePath>>,
        edge: CpuAstChild,
        span: Span,
    ) -> Result<Option<Arc<CpuOriginalBodyPath>>, Diagnostic> {
        let Some(node) = node else {
            return Ok(None);
        };
        self.budget
            .bytes(std::mem::size_of::<CpuOriginalBodyPath>() + 32, span)?;
        Ok(Some(Arc::new(CpuOriginalBodyPath {
            declaration: node.declaration(),
            parent: Some((Arc::clone(node), edge)),
        })))
    }
    pub(super) fn cpu_lineage(
        &mut self,
        original: &Option<Arc<CpuOriginalNodePath>>,
        role: CpuGeneratedNodeRole,
        children: Vec<(CpuAstChild, CpuLineageBlock)>,
        span: Span,
    ) -> Result<Option<CpuLineageNode>, Diagnostic> {
        let Some(original) = original else {
            if !children.is_empty() {
                return Err(fail(
                    "CPU001",
                    "non-CPU expansion retained CPU child lineage",
                    span,
                ));
            }
            return Ok(None);
        };
        self.budget.bytes(
            std::mem::size_of::<CpuLineageNode>() + std::mem::size_of::<CpuNodeOrigin>() + 32,
            span,
        )?;
        Ok(Some(CpuLineageNode {
            origin: Arc::new(CpuNodeOrigin {
                original: Arc::clone(original),
                role,
            }),
            children,
            emitted_node: None,
        }))
    }
    fn cpu_take_child(
        &mut self,
        children: &mut Vec<(CpuAstChild, CpuLineageBlock)>,
        edge: CpuAstChild,
        body: CpuBuiltBlock,
        span: Span,
    ) -> Result<ast::Block, Diagnostic> {
        if let Some(lineage) = body.lineage {
            self.budget
                .bytes(std::mem::size_of::<(CpuAstChild, CpuLineageBlock)>(), span)?;
            children.push((edge, lineage));
        }
        Ok(body.body)
    }
    pub(super) fn cpu_record_function(
        &mut self,
        functions: &mut Vec<CpuFunctionLineage>,
        declaration: usize,
        template: Option<u32>,
        arguments: &[ast::Type],
        body: CpuBuiltBlock,
        span: Span,
    ) -> Result<ast::Block, Diagnostic> {
        if let Some(lineage) = body.lineage {
            let bytes = arguments
                .len()
                .checked_mul(std::mem::size_of::<ast::Type>())
                .and_then(|n| n.checked_add(std::mem::size_of::<CpuFunctionLineage>() + 32))
                .ok_or_else(|| fail("G900", "CPU function lineage size overflow", span))?;
            self.budget.bytes(bytes, span)?;
            functions.push(CpuFunctionLineage {
                declaration,
                template,
                arguments: Arc::from(arguments),
                body: lineage,
            });
        }
        Ok(body.body)
    }
}

// This private owner is the ONLY input to the CPU checker. Arbitrary Program
// plus a same-shaped sidecar is not an admissible pair.
pub(crate) struct CpuExpandedProgram {
    program: ast::Program,
    expansion: Arc<CpuExpansion>,
}
impl CpuExpandedProgram {
    pub(crate) fn into_parts(self) -> (ast::Program, Arc<CpuExpansion>) {
        (self.program, self.expansion)
    }
}
pub(super) fn cpu_seal_expanded_program(
    source: Arc<ast::SourceProgram>,
    mut functions: Vec<CpuFunctionLineage>,
    program: ast::Program,
    budget: &mut Budget,
    limits: &crate::Limits,
) -> Result<CpuExpandedProgram, Diagnostic> {
    fn seal_body(
        actual: &ast::Block,
        emitted: &mut CpuLineageBlock,
        budget: &mut Budget,
        limits: &crate::Limits,
        depth: usize,
    ) -> Result<(), Diagnostic> {
        if depth > limits.max_depth.min(256) || actual.len() != emitted.nodes.len() {
            return Err(fail(
                "CPU001",
                "canonical emitter lost its paired body",
                Span::default(),
            ));
        }
        budget.work(actual.len().saturating_add(1), Span::default())?;
        for (node, emitted) in actual.iter().zip(&mut emitted.nodes) {
            if emitted
                .emitted_node
                .replace(node as *const ast::Node as usize)
                .is_some()
            {
                return Err(fail(
                    "CPU001",
                    "canonical node lineage was sealed twice",
                    node.span,
                ));
            }
            for (child, body) in &mut emitted.children {
                seal_body(child.body(node)?, body, budget, limits, depth + 1)?;
            }
        }
        Ok(())
    }
    if program.functions.len() != functions.len() {
        return Err(fail(
            "CPU001",
            "canonical function emitter lost its paired lineage",
            Span::default(),
        ));
    }
    for (actual, emitted) in program.functions.iter().zip(&mut functions) {
        seal_body(&actual.body, &mut emitted.body, budget, limits, 0)?;
    }
    let emitted_functions = program.functions.as_ptr() as usize;
    budget.bytes(
        std::mem::size_of::<CpuExpansion>() + 2 * std::mem::size_of::<usize>(),
        Span::default(),
    )?;
    Ok(CpuExpandedProgram {
        program,
        expansion: Arc::new(CpuExpansion {
            source,
            functions,
            emitted_functions,
        }),
    })
}

impl Engine<'_> {
    #[inline(never)]
    fn specialize_variant_arms(
        &mut self,
        arms: &[(usize, Block)],
        arguments: Option<&[Type]>,
        caller: CallerOrigin,
        depth: usize,
        specialized: bool,
        original: &Option<Arc<CpuOriginalNodePath>>,
    ) -> Result<Vec<(usize, CpuBuiltBlock)>, Diagnostic> {
        let mut result = Vec::new();
        for (index, (tag, body)) in arms.iter().enumerate() {
            let origin = self.cpu_child(
                original,
                CpuAstChild::VariantArm(index),
                body.first().map_or(Span::default(), |n| n.span),
            )?;
            let body = self.block(body, arguments, caller, depth + 1, specialized, origin)?;
            result.push((*tag, body));
        }
        Ok(result)
    }

    #[inline(never)]
    fn generic_variant_match(
        &mut self,
        node: &Node,
        arguments: Option<&[Type]>,
        caller: CallerOrigin,
        depth: usize,
        specialized: bool,
        original: &Option<Arc<CpuOriginalNodePath>>,
    ) -> Result<CpuBuiltBlock, Diagnostic> {
        let NodeKind::VariantMatchExpr { union_type, arms } = &node.kind else {
            unreachable!()
        };
        let union = self.substituted(*union_type, arguments, node.span)?;
        let arms =
            self.specialize_variant_arms(arms, arguments, caller, depth, specialized, original)?;
        let mut result =
            CpuBuiltBlock::new(original.as_ref().map(|path| CpuBodyOrigin::Generated {
                node: Arc::clone(path),
                role: CpuGeneratedBodyRole::CopyVariantTail { next_arm: 0 },
            }));
        if self.capabilities_of(union, node.span)?.copy {
            let binding = format!("_khan_variant_match_{}", node.span.start);
            self.budget.bytes(binding.len(), node.span)?;
            let mut tail =
                CpuBuiltBlock::new(original.as_ref().map(|path| CpuBodyOrigin::Generated {
                    node: Arc::clone(path),
                    role: CpuGeneratedBodyRole::CopyVariantTail {
                        next_arm: arms.len(),
                    },
                }));
            let lineage = self.cpu_lineage(
                original,
                CpuGeneratedNodeRole::CopyVariantExhausted,
                Vec::new(),
                node.span,
            )?;
            tail.push(NodeKind::Trap, node.span, lineage)?;
            self.budget.node(specialized, node.span)?;
            for (index, (tag, body)) in arms.into_iter().enumerate().rev() {
                for _ in 0..5 {
                    self.budget.node(specialized, node.span)?;
                }
                // Moving the original arm lineage keeps even an empty arm body.
                let mut then_body = CpuBuiltBlock::new(None);
                if let Some(lineage) = &body.lineage {
                    then_body.lineage = Some(CpuLineageBlock {
                        origin: Arc::clone(&lineage.origin),
                        nodes: Vec::new(),
                    });
                }
                let lineage = self.cpu_lineage(
                    original,
                    CpuGeneratedNodeRole::CopyVariantPayloadRead { arm: index, tag },
                    Vec::new(),
                    node.span,
                )?;
                then_body.push(NodeKind::Word(binding.clone()), node.span, lineage)?;
                let lineage = self.cpu_lineage(
                    original,
                    CpuGeneratedNodeRole::CopyVariantPayload { arm: index, tag },
                    Vec::new(),
                    node.span,
                )?;
                then_body.push(
                    NodeKind::VariantPayload {
                        union_type: union,
                        variant: tag,
                    },
                    node.span,
                    lineage,
                )?;
                then_body.append(body, node.span)?;
                let mut children = Vec::new();
                let then_body =
                    self.cpu_take_child(&mut children, CpuAstChild::Then, then_body, node.span)?;
                let else_body =
                    self.cpu_take_child(&mut children, CpuAstChild::Else, tail, node.span)?;
                let mut next =
                    CpuBuiltBlock::new(original.as_ref().map(|path| CpuBodyOrigin::Generated {
                        node: Arc::clone(path),
                        role: CpuGeneratedBodyRole::CopyVariantTail { next_arm: index },
                    }));
                let lineage = self.cpu_lineage(
                    original,
                    CpuGeneratedNodeRole::CopyVariantTestRead { arm: index, tag },
                    Vec::new(),
                    node.span,
                )?;
                next.push(NodeKind::Word(binding.clone()), node.span, lineage)?;
                let lineage = self.cpu_lineage(
                    original,
                    CpuGeneratedNodeRole::CopyVariantTest { arm: index, tag },
                    Vec::new(),
                    node.span,
                )?;
                next.push(
                    NodeKind::VariantTest {
                        union_type: union,
                        variant: tag,
                    },
                    node.span,
                    lineage,
                )?;
                let lineage = self.cpu_lineage(
                    original,
                    CpuGeneratedNodeRole::CopyVariantBranch { arm: index, tag },
                    children,
                    node.span,
                )?;
                next.push(
                    NodeKind::If {
                        then_body,
                        else_body,
                    },
                    node.span,
                    lineage,
                )?;
                tail = next;
            }
            self.budget.node(specialized, node.span)?;
            let lineage = self.cpu_lineage(
                original,
                CpuGeneratedNodeRole::CopyVariantBinding,
                Vec::new(),
                node.span,
            )?;
            result.push(NodeKind::Let(binding), node.span, lineage)?;
            result.append(tail, node.span)?;
        } else {
            let mut children = Vec::new();
            let mut concrete_arms = Vec::with_capacity(arms.len());
            for (index, (tag, body)) in arms.into_iter().enumerate() {
                let body = self.cpu_take_child(
                    &mut children,
                    CpuAstChild::VariantArm(index),
                    body,
                    node.span,
                )?;
                concrete_arms.push((tag, body));
            }
            let lineage = self.cpu_lineage(
                original,
                CpuGeneratedNodeRole::OwningVariantMatch,
                children,
                node.span,
            )?;
            result.push(
                NodeKind::VariantMatch {
                    union_type: union,
                    arms: concrete_arms,
                },
                node.span,
                lineage,
            )?;
        }
        Ok(result)
    }

    pub(super) fn block(
        &mut self,
        body: &Block,
        arguments: Option<&[Type]>,
        caller: CallerOrigin,
        depth: usize,
        specialized: bool,
        origin: Option<Arc<CpuOriginalBodyPath>>,
    ) -> Result<CpuBuiltBlock, Diagnostic> {
        if depth > self.source_limits.max_depth.min(256) {
            return Err(fail(
                "G900",
                "generic AST traversal depth exhausted",
                body.first().map_or(Span::default(), |n| n.span),
            ));
        }
        let mut output = CpuBuiltBlock::new(
            origin
                .as_ref()
                .map(|path| CpuBodyOrigin::Original(Arc::clone(path))),
        );
        for (index, node) in body.iter().enumerate() {
            self.budget.node(specialized, node.span)?;
            let original = self.cpu_node(&origin, index, node.span)?;
            if matches!(node.kind, NodeKind::VariantMatchExpr { .. }) {
                let expanded = self.generic_variant_match(
                    node,
                    arguments,
                    caller,
                    depth,
                    specialized,
                    &original,
                )?;
                output.append(expanded, node.span)?;
                continue;
            }
            let built = self.block_node(node, arguments, caller, depth, specialized, &original)?;
            output.push(built.kind, node.span, built.lineage)?;
        }
        Ok(output)
    }

    /// Build one body and move its lineage into `children`. Recursion passes through
    /// this small frame so nested source depth never pays for the node dispatch's locals.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn child_block(
        &mut self,
        original: &Option<Arc<CpuOriginalNodePath>>,
        edge: CpuAstChild,
        body: &Block,
        arguments: Option<&[Type]>,
        caller: CallerOrigin,
        depth: usize,
        specialized: bool,
        span: Span,
        children: &mut Vec<(CpuAstChild, CpuLineageBlock)>,
    ) -> Result<ast::Block, Diagnostic> {
        let path = self.cpu_child(original, edge, span)?;
        let built = self.block(body, arguments, caller, depth + 1, specialized, path)?;
        self.cpu_take_child(children, edge, built, span)
    }

    /// Pure dispatch with tail-forwarded results: this frame stays tiny because it
    /// sits in the recursion cycle of every nested source body.
    #[inline(never)]
    fn block_node(
        &mut self,
        node: &Node,
        arguments: Option<&[Type]>,
        caller: CallerOrigin,
        depth: usize,
        specialized: bool,
        original: &Option<Arc<CpuOriginalNodePath>>,
    ) -> Result<CpuBuiltKind, Diagnostic> {
        match &node.kind {
            NodeKind::Cpu(ast::CpuOperation::Scope { .. } | ast::CpuOperation::Match { .. })
            | NodeKind::SharedMatch { .. } => {
                self.expand_cpu_control(node, arguments, caller, depth, specialized, original)
            }
            NodeKind::VariantMatch { .. } => {
                self.expand_variant_match(node, arguments, caller, depth, specialized, original)
            }
            NodeKind::If { .. } | NodeKind::While { .. } => {
                self.expand_branch(node, arguments, caller, depth, specialized, original)
            }
            NodeKind::OctetWith { .. }
            | NodeKind::FieldWith { .. }
            | NodeKind::FieldWithExpr { .. } => {
                self.expand_projection(node, arguments, caller, depth, specialized, original)
            }
            _ => self.leaf_kind(node, arguments, caller, original),
        }
    }

    #[inline(never)]
    fn built_kind(
        &mut self,
        original: &Option<Arc<CpuOriginalNodePath>>,
        kind: NodeKind,
        children: &mut Vec<(CpuAstChild, CpuLineageBlock)>,
        span: Span,
    ) -> Result<CpuBuiltKind, Diagnostic> {
        let lineage = self.cpu_lineage(
            original,
            CpuGeneratedNodeRole::Direct,
            std::mem::take(children),
            span,
        )?;
        Ok(CpuBuiltKind { kind, lineage })
    }

    #[inline(never)]
    fn expand_cpu_control(
        &mut self,
        node: &Node,
        arguments: Option<&[Type]>,
        caller: CallerOrigin,
        depth: usize,
        specialized: bool,
        original: &Option<Arc<CpuOriginalNodePath>>,
    ) -> Result<CpuBuiltKind, Diagnostic> {
        let mut children = Vec::new();
        let children = &mut children;
        let span = node.span;
        let kind = match &node.kind {
            NodeKind::Cpu(ast::CpuOperation::Scope { name, body }) => {
                self.budget.bytes(name.len(), span)?;
                let body = self.child_block(
                    original,
                    CpuAstChild::Scope,
                    body,
                    arguments,
                    caller,
                    depth,
                    specialized,
                    span,
                    children,
                )?;
                NodeKind::Cpu(ast::CpuOperation::Scope {
                    name: name.clone(),
                    body,
                })
            }
            NodeKind::Cpu(ast::CpuOperation::Match { kind, arms }) => {
                self.budget.bytes(
                    arms.len().saturating_mul(std::mem::size_of::<Block>()),
                    span,
                )?;
                let mut specialized_arms = Vec::with_capacity(arms.len());
                for (index, arm) in arms.iter().enumerate() {
                    specialized_arms.push(self.child_block(
                        original,
                        CpuAstChild::CpuArm(index),
                        arm,
                        arguments,
                        caller,
                        depth,
                        specialized,
                        span,
                        children,
                    )?);
                }
                NodeKind::Cpu(ast::CpuOperation::Match {
                    kind: *kind,
                    arms: specialized_arms,
                })
            }
            NodeKind::SharedMatch {
                operation,
                family,
                payload,
                success_body,
                failure_body,
            } => {
                let payload = self.shared_payload(*family, *payload, arguments, span)?;
                let success_body = self.child_block(
                    original,
                    CpuAstChild::SharedSuccess,
                    success_body,
                    arguments,
                    caller,
                    depth,
                    specialized,
                    span,
                    children,
                )?;
                let failure_body = self.child_block(
                    original,
                    CpuAstChild::SharedFailure,
                    failure_body,
                    arguments,
                    caller,
                    depth,
                    specialized,
                    span,
                    children,
                )?;
                NodeKind::SharedMatch {
                    operation: *operation,
                    family: *family,
                    payload: TypeExpr::Ground(payload),
                    success_body,
                    failure_body,
                }
            }
            _ => unreachable!("CPU control dispatch"),
        };
        self.built_kind(original, kind, children, span)
    }

    #[inline(never)]
    fn expand_variant_match(
        &mut self,
        node: &Node,
        arguments: Option<&[Type]>,
        caller: CallerOrigin,
        depth: usize,
        specialized: bool,
        original: &Option<Arc<CpuOriginalNodePath>>,
    ) -> Result<CpuBuiltKind, Diagnostic> {
        let mut children = Vec::new();
        let children = &mut children;
        let NodeKind::VariantMatch { union_type, arms } = &node.kind else {
            unreachable!("variant dispatch")
        };
        let arms =
            self.specialize_variant_arms(arms, arguments, caller, depth, specialized, original)?;
        let mut concrete_arms = Vec::with_capacity(arms.len());
        for (index, (tag, body)) in arms.into_iter().enumerate() {
            let body =
                self.cpu_take_child(children, CpuAstChild::VariantArm(index), body, node.span)?;
            concrete_arms.push((tag, body));
        }
        let kind = NodeKind::VariantMatch {
            union_type: *union_type,
            arms: concrete_arms,
        };
        self.built_kind(original, kind, children, node.span)
    }

    #[inline(never)]
    fn expand_branch(
        &mut self,
        node: &Node,
        arguments: Option<&[Type]>,
        caller: CallerOrigin,
        depth: usize,
        specialized: bool,
        original: &Option<Arc<CpuOriginalNodePath>>,
    ) -> Result<CpuBuiltKind, Diagnostic> {
        let mut children = Vec::new();
        let children = &mut children;
        let span = node.span;
        let kind = match &node.kind {
            NodeKind::If {
                then_body,
                else_body,
            } => {
                let then_body = self.child_block(
                    original,
                    CpuAstChild::Then,
                    then_body,
                    arguments,
                    caller,
                    depth,
                    specialized,
                    span,
                    children,
                )?;
                let else_body = self.child_block(
                    original,
                    CpuAstChild::Else,
                    else_body,
                    arguments,
                    caller,
                    depth,
                    specialized,
                    span,
                    children,
                )?;
                NodeKind::If {
                    then_body,
                    else_body,
                }
            }
            NodeKind::While { condition, body } => {
                let condition = self.child_block(
                    original,
                    CpuAstChild::Condition,
                    condition,
                    arguments,
                    caller,
                    depth,
                    specialized,
                    span,
                    children,
                )?;
                let body = self.child_block(
                    original,
                    CpuAstChild::LoopBody,
                    body,
                    arguments,
                    caller,
                    depth,
                    specialized,
                    span,
                    children,
                )?;
                NodeKind::While { condition, body }
            }
            _ => unreachable!("branch dispatch"),
        };
        self.built_kind(original, kind, children, span)
    }

    #[inline(never)]
    fn expand_projection(
        &mut self,
        node: &Node,
        arguments: Option<&[Type]>,
        caller: CallerOrigin,
        depth: usize,
        specialized: bool,
        original: &Option<Arc<CpuOriginalNodePath>>,
    ) -> Result<CpuBuiltKind, Diagnostic> {
        let mut children = Vec::new();
        let children = &mut children;
        let span = node.span;
        let kind = match &node.kind {
            NodeKind::OctetWith { text, body } => {
                let body = self.child_block(
                    original,
                    CpuAstChild::OctetBody,
                    body,
                    arguments,
                    caller,
                    depth,
                    specialized,
                    span,
                    children,
                )?;
                NodeKind::OctetWith { text: *text, body }
            }
            NodeKind::FieldWith {
                record_type,
                field,
                mode,
                body,
            } => {
                let body = self.child_block(
                    original,
                    CpuAstChild::FieldBody,
                    body,
                    arguments,
                    caller,
                    depth,
                    specialized,
                    span,
                    children,
                )?;
                NodeKind::FieldWith {
                    record_type: *record_type,
                    field: *field,
                    mode: *mode,
                    body,
                }
            }
            NodeKind::FieldWithExpr {
                record_type,
                field,
                mode,
                body,
            } => {
                let record_type = self.substituted(*record_type, arguments, span)?;
                let body = self.child_block(
                    original,
                    CpuAstChild::FieldBody,
                    body,
                    arguments,
                    caller,
                    depth,
                    specialized,
                    span,
                    children,
                )?;
                NodeKind::FieldWith {
                    record_type,
                    field: *field,
                    mode: *mode,
                    body,
                }
            }
            _ => unreachable!("projection dispatch"),
        };
        self.built_kind(original, kind, children, span)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn emitted_fixture(text: &str) -> (Arc<ast::Program>, Arc<CpuExpansion>) {
        let limits = crate::Limits::default();
        let tokens = crate::lexer::lex(text, &limits).expect("valid fixture tokens");
        let source = Arc::new(
            crate::parser::parse_source_with_identity(
                &tokens,
                &limits,
                LanguageProfile::CpuConcurrencyExperiment0,
                [1; 32],
            )
            .expect("valid fixture source"),
        );
        let ast::Declaration::Function(function) = &source.declarations[0] else {
            panic!("fixture must contain one ordinary function");
        };
        let path = Arc::new(CpuOriginalBodyPath {
            declaration: 0,
            parent: None,
        });
        let nodes = function
            .body
            .iter()
            .enumerate()
            .map(|(index, _)| CpuLineageNode {
                origin: Arc::new(CpuNodeOrigin {
                    original: Arc::new(CpuOriginalNodePath {
                        body: Arc::clone(&path),
                        index,
                    }),
                    role: CpuGeneratedNodeRole::Direct,
                }),
                children: Vec::new(),
                emitted_node: None,
            })
            .collect();
        let functions = vec![CpuFunctionLineage {
            declaration: 0,
            template: None,
            arguments: Arc::from([]),
            body: CpuLineageBlock {
                origin: Arc::new(CpuBodyOrigin::Original(path)),
                nodes,
            },
        }];
        let program = ast::Program {
            functions: vec![function.clone()],
            types: source.types.clone(),
            controls: source.controls.clone(),
            type_origins: source.type_origins.clone(),
        };
        let mut budget = Budget::new(&GenericLimits::default()).expect("fixture budget");
        let sealed = cpu_seal_expanded_program(source, functions, program, &mut budget, &limits)
            .expect("paired fixture emission");
        let (program, expansion) = sealed.into_parts();
        (Arc::new(program), expansion)
    }

    #[test]
    fn identical_ast_clone_cannot_reuse_original_expansion() {
        let (program, expansion) = emitted_fixture("fn main() -> i64 effects [] { 7 }");
        let bound = expansion
            .bind(&program, &crate::Limits::default())
            .expect("original allocation");
        let actual = &program.functions[0].body[0];
        let proof = bound.node(0, actual).expect("actual emitted node");
        let ast::Declaration::Function(original) = &bound.source().declarations[0] else {
            panic!("fixture declaration changed");
        };
        assert!(std::ptr::eq(
            proof.original().resolve(bound.source()).unwrap(),
            &original.body[0]
        ));
        let copied = Arc::new((*program).clone());
        assert_eq!(
            expansion
                .bind(&copied, &crate::Limits::default())
                .unwrap_err()
                .code,
            "CPU001"
        );
        assert_eq!(
            bound
                .node(0, &copied.functions[0].body[0])
                .unwrap_err()
                .code,
            "CPU001"
        );
    }

    #[test]
    fn empty_function_keeps_original_body_without_node_or_slice_pointer() {
        let (program, expansion) = emitted_fixture("fn main() effects [] {}");
        let bound = expansion
            .bind(&program, &crate::Limits::default())
            .expect("original empty body");
        let origin = bound
            .body(0, None, None)
            .expect("retained original root body");
        let CpuBodyOrigin::Original(path) = origin.as_ref() else {
            panic!("empty root was replaced by a generated body");
        };
        let ast::Declaration::Function(original) = &bound.source().declarations[0] else {
            panic!("fixture declaration changed");
        };
        assert!(std::ptr::eq(
            path.resolve(bound.source()).unwrap(),
            &original.body
        ));
        assert_eq!(
            bound
                .node_key(0, program.functions[0].body.as_ptr() as usize)
                .unwrap_err()
                .code,
            "CPU001"
        );
    }
}
