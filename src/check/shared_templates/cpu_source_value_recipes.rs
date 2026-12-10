//! Immutable selected source descriptors. No executable cursor or State is retained.
use super::*;
use std::rc::Rc;

#[derive(Clone, Debug)]
pub(crate) struct CpuSymbolicSourceValueRecipe {
    facts: Rc<RecipeFacts>,
    selected: usize,
}

#[derive(Debug)]
struct RecipeFacts {
    program: o::CpuSymbolicSourceProgram,
    metadata: Rc<Value>,
    semantic_metadata: Rc<regions::CpuOriginalSourceValueMetadata>,
    nodes: Vec<RecipeNode>,
    metadata_work: usize,
}

#[derive(Clone, Debug)]
enum Presence {
    Present,
    Missing {
        parent: o::CpuSymbolicLogicalBindingIdentity,
        parent_tree: o::CpuDetachedLogicalTree,
        field: usize,
    },
}

type RecipeHeaderPlace = (Place, u64, Vec<LoanPathStep>);

#[derive(Debug)]
struct RecipeNode {
    metadata_path: Vec<usize>,
    children: Vec<usize>,
    presence: Presence,
    logical: Option<o::CpuDetachedLogicalTree>,
    physical: Option<o::CpuStorageSnapshot>,
    lens: Option<o::CpuSymbolicSourceLensReceipt>,
    scalar: Option<o::CpuSymbolicScalar>,
    headers: Vec<o::CpuSymbolicSourceHeaderBinding>,
    header_bindings: Vec<(o::CpuSymbolicHeaderRef, RecipeHeaderPlace)>,
}

fn invalid(message: &'static str) -> o::CursorError {
    o::CursorError {
        code: "O107",
        message: message.into(),
    }
}
fn exhausted(message: &'static str) -> o::CursorError {
    o::CursorError {
        code: "O300",
        message: message.into(),
    }
}
fn add(a: usize, b: usize) -> Result<usize, o::CursorError> {
    a.checked_add(b)
        .ok_or_else(|| exhausted("source recipe metadata cost overflow"))
}
fn reserve<T>(
    values: &mut Vec<T>,
    count: usize,
    budget: &mut o::CursorBudget,
) -> Result<(), o::CursorError> {
    let bytes = count
        .checked_mul(std::mem::size_of::<T>())
        .ok_or_else(|| exhausted("source recipe allocation cost overflow"))?;
    budget.charge_metadata(count, count, bytes)?;
    values
        .try_reserve(count)
        .map_err(|_| exhausted("source recipe allocation failed"))
}
fn copy_path<T: Copy>(path: &[T], budget: &mut o::CursorBudget) -> Result<Vec<T>, o::CursorError> {
    let mut result = Vec::new();
    reserve(&mut result, path.len(), budget)?;
    result.extend_from_slice(path);
    Ok(result)
}
fn charge_shell<T>(budget: &mut o::CursorBudget) -> Result<(), o::CursorError> {
    budget.charge_metadata(1, 1, std::mem::size_of::<T>())
}

impl CpuSymbolicSourceValueRecipe {
    fn node(&self) -> &RecipeNode {
        &self.facts.nodes[self.selected]
    }
    pub(super) fn metadata(&self) -> &Value {
        let mut value = self.facts.metadata.as_ref();
        for field in &self.node().metadata_path {
            let Data::Record(fields) = &value.data else {
                unreachable!("recipe paths are issued only while traversing actual record metadata")
            };
            value = &fields[*field];
        }
        value
    }
    fn metadata_at<'a>(&'a self, node: &RecipeNode) -> &'a Value {
        let mut value = self.facts.metadata.as_ref();
        for field in &node.metadata_path {
            let Data::Record(fields) = &value.data else {
                unreachable!("private recipe metadata path is not a record")
            };
            value = &fields[*field];
        }
        value
    }
    pub(crate) fn matches_source(&self, program: &o::CpuSymbolicSourceProgram) -> bool {
        &self.facts.program == program
    }
    pub(crate) fn copy_cost(&self) -> Result<(usize, usize), o::CursorError> {
        // Facts, metadata and all selected graphs are immutable shared allocations.
        // Traversal/comparison methods charge their own work, never this shell copy.
        Ok((1, std::mem::size_of::<Self>()))
    }

    pub(crate) fn cpu_alpha(
        &self,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        fn selected(
            recipe: &CpuSymbolicSourceValueRecipe,
            index: usize,
            root_depth: usize,
            depth: usize,
            io: &mut o::CpuWholeCallAlphaIo<'_>,
        ) -> Result<(), o::CursorError> {
            if depth > 256 {
                return Err(exhausted("source recipe semantic key depth exceeded"));
            }
            let node = &recipe.facts.nodes[index];
            io.charge(node.metadata_path.len().saturating_add(1), 0, 0)?;
            io.record("SelectedSourceBinding", |io| {
                io.record("record-role", |io| {
                    for field in &node.metadata_path[root_depth..] {
                        io.borrowed_field("field", field)?;
                    }
                    Ok(())
                })?;
                match &node.presence {
                    Presence::Present => io.record("Present", |_| Ok(()))?,
                    Presence::Missing {
                        parent,
                        parent_tree,
                        field,
                    } => {
                        io.record("Missing", |io| {
                            io.borrowed_field("historical-parent-binding", parent)?;
                            io.borrowed_field("actual-parent-mask", parent_tree)?;
                            io.borrowed_field("field", field)
                        })?;
                    }
                }
                match &node.logical {
                    Some(tree) => io.borrowed_field("selected-logical-tree", tree)?,
                    None => io.record("NoLogicalAuthority", |_| Ok(()))?,
                }
                match &node.physical {
                    Some(snapshot) => io.borrowed_field("selected-physical-storage", snapshot)?,
                    None => io.record("NoPhysicalAuthority", |_| Ok(()))?,
                }
                match &node.lens {
                    Some(lens) => io.borrowed_field("actual-source-lens", lens)?,
                    None => io.record("NoCurrentLensAuthority", |_| Ok(()))?,
                }
                // Historical metadata never grants a current loan.
                if matches!(node.presence, Presence::Missing { .. })
                    && let Data::Leaf(leaf) = &recipe.metadata_at(node).data
                {
                    match &leaf.source_lens {
                        Some(lens) => io.borrowed_field("historical-metadata-lens", lens)?,
                        None => io.record("NoHistoricalLensDescriptor", |_| Ok(()))?,
                    }
                }
                match &node.scalar {
                    Some(scalar) => io.borrowed_field("actual-defining-scalar", scalar)?,
                    None => io.record("NoScalarValueAuthority", |_| Ok(()))?,
                }
                io.record("all-current-header-equations", |io| {
                    for header in &node.headers {
                        io.borrowed_field("header-equation", header)?;
                    }
                    Ok(())
                })?;
                io.record("ordered-current-fields", |io| {
                    for child in &node.children {
                        selected(recipe, *child, root_depth, depth + 1, io)?;
                    }
                    Ok(())
                })
            })
        }
        io.record("OriginalSourceValueRecipe", |io| {
            io.borrowed_field("original-program", &self.facts.program)?;
            self.facts.semantic_metadata.cpu_alpha(io)?;
            selected(self, self.selected, self.node().metadata_path.len(), 0, io)
        })
    }
    pub(crate) fn scalar_binding(&self) -> Option<u64> {
        if !matches!(self.node().presence, Presence::Present)
            || !matches!(self.metadata().data, Data::Copy)
            || self.node().scalar.is_none()
        {
            return None;
        }
        self.metadata().scalar
    }
    pub(crate) fn logical_root(&self) -> Option<&o::CpuSymbolicValueRoot> {
        if !matches!(self.node().presence, Presence::Present) {
            return None;
        }
        self.node()
            .logical
            .as_ref()
            .map(o::CpuDetachedLogicalTree::root)
    }

    fn select_index(
        &self,
        path: &[LoanPathStep],
        budget: &mut o::CursorBudget,
    ) -> Result<usize, o::CursorError> {
        if path.len() > 256 {
            return Err(exhausted("source record projection depth exceeded"));
        }
        let mut node = self.selected;
        for step in path {
            budget.charge_metadata(1, 0, 0)?;
            let LoanPathStep::RecordField(field) = step else {
                return Err(invalid(
                    "shared payload selection requires its actual lender helper",
                ));
            };
            node = *self.facts.nodes[node]
                .children
                .get(*field)
                .ok_or_else(|| invalid("source recipe record field is outside actual metadata"))?;
        }
        Ok(node)
    }
    fn index_unmetered(&self, path: &[LoanPathStep]) -> Option<usize> {
        if path.len() > 256 {
            return None;
        }
        let mut node = self.selected;
        for step in path {
            let LoanPathStep::RecordField(field) = step else {
                return None;
            };
            node = *self.facts.nodes[node].children.get(*field)?;
        }
        Some(node)
    }
    pub(crate) fn project_record_path(
        &self,
        path: &[LoanPathStep],
        budget: &mut o::CursorBudget,
    ) -> Result<Self, o::CursorError> {
        let selected = self.select_index(path, budget)?;
        charge_shell::<Self>(budget)?;
        Ok(Self {
            facts: self.facts.clone(),
            selected,
        })
    }
    pub(crate) fn scalar_definition(&self, path: &[LoanPathStep]) -> Option<&o::CpuSymbolicScalar> {
        let node = &self.facts.nodes[self.index_unmetered(path)?];
        if !matches!(node.presence, Presence::Present) {
            return None;
        }
        node.scalar.as_ref()
    }
    pub(crate) fn physical_binding_snapshot(
        &self,
        path: &[LoanPathStep],
    ) -> Option<&o::CpuStorageSnapshot> {
        let node = &self.facts.nodes[self.index_unmetered(path)?];
        if !matches!(node.presence, Presence::Present) {
            return None;
        }
        node.physical.as_ref()
    }
    pub(crate) fn logical_binding_tree(
        &self,
        path: &[LoanPathStep],
    ) -> Option<&o::CpuDetachedLogicalTree> {
        let node = &self.facts.nodes[self.index_unmetered(path)?];
        if !matches!(node.presence, Presence::Present) {
            return None;
        }
        node.logical.as_ref()
    }
    pub(crate) fn is_missing(&self) -> bool {
        matches!(self.node().presence, Presence::Missing { .. })
    }

    fn visit_nodes<F>(
        &self,
        budget: &mut o::CursorBudget,
        mut visitor: F,
    ) -> Result<(), o::CursorError>
    where
        F: FnMut(
            &RecipeNode,
            &Value,
            &[LoanPathStep],
            &mut o::CursorBudget,
        ) -> Result<(), o::CursorError>,
    {
        fn visit<F>(
            recipe: &CpuSymbolicSourceValueRecipe,
            index: usize,
            path: &mut Vec<LoanPathStep>,
            budget: &mut o::CursorBudget,
            visitor: &mut F,
        ) -> Result<(), o::CursorError>
        where
            F: FnMut(
                &RecipeNode,
                &Value,
                &[LoanPathStep],
                &mut o::CursorBudget,
            ) -> Result<(), o::CursorError>,
        {
            if path.len() > 256 {
                return Err(exhausted("source metadata visitor depth exceeded"));
            }
            let node = &recipe.facts.nodes[index];
            budget.charge_metadata(node.metadata_path.len().saturating_add(1), 0, 0)?;
            visitor(node, recipe.metadata_at(node), path, budget)?;
            for (field, child) in node.children.iter().enumerate() {
                reserve(path, 1, budget)?;
                path.push(LoanPathStep::RecordField(field));
                visit(recipe, *child, path, budget, visitor)?;
                path.pop();
            }
            Ok(())
        }
        visit(self, self.selected, &mut Vec::new(), budget, &mut visitor)
    }
    pub(crate) fn visit_physical_bindings<F>(
        &self,
        budget: &mut o::CursorBudget,
        mut visitor: F,
    ) -> Result<(), o::CursorError>
    where
        F: FnMut(
            &[LoanPathStep],
            Place,
            Option<LoanId>,
            &[LoanPathStep],
            &mut o::CursorBudget,
        ) -> Result<(), o::CursorError>,
    {
        self.visit_nodes(budget, |node, value, path, budget| {
            if let Data::Leaf(leaf) = &value.data {
                // Missing metadata is deliberately visible, but carries no snapshot.
                // Its historical lens receipt cannot grant current loan authority.
                let lens = node
                    .lens
                    .as_ref()
                    .or(leaf.source_lens.as_ref())
                    .ok_or_else(|| {
                        invalid("source leaf metadata lost its actual historical lens receipt")
                    })?;
                budget.charge_metadata(lens.projection().len().saturating_add(1), 0, 0)?;
                visitor(path, leaf.place, leaf.loan, lens.projection(), budget)?;
            }
            Ok(())
        })
    }
    pub(crate) fn visit_scalar_bindings<F>(
        &self,
        budget: &mut o::CursorBudget,
        mut visitor: F,
    ) -> Result<(), o::CursorError>
    where
        F: FnMut(&[LoanPathStep], u64, &mut o::CursorBudget) -> Result<(), o::CursorError>,
    {
        self.visit_nodes(budget, |_, value, path, budget| {
            if let Some(label) = value.scalar {
                visitor(path, label, budget)?;
            }
            Ok(())
        })
    }

    pub(super) fn visit_scalar_value_definitions<F>(
        &self,
        budget: &mut o::CursorBudget,
        mut visitor: F,
    ) -> Result<(), o::CursorError>
    where
        F: FnMut(
            &[LoanPathStep],
            u64,
            &o::CpuSymbolicScalar,
            &mut o::CursorBudget,
        ) -> Result<(), o::CursorError>,
    {
        self.visit_nodes(budget, |node, value, path, budget| {
            if matches!(node.presence, Presence::Present)
                && matches!(value.data, Data::Copy)
                && let (Some(label), Some(definition)) = (value.scalar, node.scalar.as_ref())
            {
                visitor(path, label, definition, budget)?;
            }
            Ok(())
        })
    }

    pub(crate) fn same_binding(
        &self,
        other: &Self,
        budget: &mut o::CursorBudget,
    ) -> Result<bool, o::CursorError> {
        budget.charge_metadata(1, 0, 0)?;
        if self.facts.program != other.facts.program {
            return Ok(false);
        }
        if Rc::ptr_eq(&self.facts, &other.facts) && self.selected == other.selected {
            return Ok(true);
        }
        fn same(
            a: &CpuSymbolicSourceValueRecipe,
            ai: usize,
            b: &CpuSymbolicSourceValueRecipe,
            bi: usize,
            depth: usize,
            budget: &mut o::CursorBudget,
        ) -> Result<bool, o::CursorError> {
            if depth > 256 {
                return Err(exhausted("source binding comparison depth exceeded"));
            }
            let x = &a.facts.nodes[ai];
            let y = &b.facts.nodes[bi];
            budget.charge_metadata(
                x.metadata_path
                    .len()
                    .saturating_add(y.metadata_path.len())
                    .saturating_add(1),
                0,
                0,
            )?;
            if std::mem::discriminant(&a.metadata_at(x).data)
                != std::mem::discriminant(&b.metadata_at(y).data)
                || x.children.len() != y.children.len()
            {
                return Ok(false);
            }
            match (&x.presence, &y.presence) {
                (Presence::Present, Presence::Present) => {}
                (
                    Presence::Missing {
                        parent: a,
                        field: i,
                        ..
                    },
                    Presence::Missing {
                        parent: b,
                        field: j,
                        ..
                    },
                ) => {
                    if i != j || !a.same_binding(b, budget)? {
                        return Ok(false);
                    }
                }
                _ => return Ok(false),
            }
            if matches!(a.metadata_at(x).data, Data::Record(_)) {
                // A whole record keeps its binding while its fields are taken,
                // installed or replaced. Child contents/masks are current facts,
                // not the parent's historical binding identity.
                return match (&x.logical, &y.logical) {
                    (Some(a), Some(b)) => a.identity().same_binding(b.identity(), budget),
                    (None, None) if matches!(x.presence, Presence::Missing { .. }) => Ok(true),
                    _ => Ok(false),
                };
            }
            match (&x.logical, &y.logical) {
                (Some(a), Some(b)) => {
                    if !a.identity().same_binding(b.identity(), budget)? {
                        return Ok(false);
                    }
                }
                (None, None) => {}
                _ => return Ok(false),
            }
            match (&x.physical, &y.physical) {
                (Some(a), Some(b)) => {
                    if !a.same_binding(b, budget)? {
                        return Ok(false);
                    }
                }
                (None, None) => {}
                _ => return Ok(false),
            }
            // A Copy storage cell's current scalar is mutable content. Only a
            // scalar VALUE's defining receipt is its immutable binding identity.
            if x.physical.is_none() && y.physical.is_none() {
                match (&x.scalar, &y.scalar) {
                    (Some(a), Some(b)) => {
                        if !a.same_definition(b, budget)? {
                            return Ok(false);
                        }
                    }
                    (None, None) => {}
                    _ => return Ok(false),
                }
            }
            match (&x.lens, &y.lens) {
                (Some(a), Some(b)) => {
                    if !a.same_binding(b, budget)? {
                        return Ok(false);
                    }
                }
                (None, None) => {}
                _ => return Ok(false),
            }
            let pinned_acquisition = x
                .lens
                .as_ref()
                .is_some_and(|lens| !lens.projection().is_empty())
                || matches!(&a.metadata_at(x).data, Data::Leaf(leaf) if leaf.loan.is_some());
            if pinned_acquisition {
                if x.headers.len() != y.headers.len() {
                    return Ok(false);
                }
                for (a, b) in x.headers.iter().zip(&y.headers) {
                    if !a.same_binding(b, budget)? {
                        return Ok(false);
                    }
                }
            }
            for (a_child, b_child) in x.children.iter().zip(&y.children) {
                if !same(a, *a_child, b, *b_child, depth + 1, budget)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        same(self, self.selected, other, other.selected, 0, budget)
    }

    pub(crate) fn same_current(
        &self,
        other: &Self,
        budget: &mut o::CursorBudget,
    ) -> Result<bool, o::CursorError> {
        if !self.same_binding(other, budget)? {
            return Ok(false);
        }
        budget.charge_metadata(
            add(self.facts.metadata_work, other.facts.metadata_work)?,
            0,
            0,
        )?;
        if self.metadata() != other.metadata() {
            return Ok(false);
        }
        fn same(
            a: &CpuSymbolicSourceValueRecipe,
            ai: usize,
            b: &CpuSymbolicSourceValueRecipe,
            bi: usize,
            depth: usize,
            budget: &mut o::CursorBudget,
        ) -> Result<bool, o::CursorError> {
            if depth > 256 {
                return Err(exhausted("source current-value comparison depth exceeded"));
            }
            budget.charge_metadata(1, 0, 0)?;
            let x = &a.facts.nodes[ai];
            let y = &b.facts.nodes[bi];
            if x.children.len() != y.children.len() {
                return Ok(false);
            }
            match (&x.presence, &y.presence) {
                (Presence::Present, Presence::Present) => {}
                (
                    Presence::Missing {
                        parent_tree: a,
                        field: i,
                        ..
                    },
                    Presence::Missing {
                        parent_tree: b,
                        field: j,
                        ..
                    },
                ) => {
                    if i != j || !a.same_current(b, budget)? {
                        return Ok(false);
                    }
                }
                _ => return Ok(false),
            }
            match (&x.logical, &y.logical) {
                (Some(a), Some(b)) => {
                    if !a.same_current(b, budget)? {
                        return Ok(false);
                    }
                }
                (None, None) => {}
                _ => return Ok(false),
            }
            match (&x.physical, &y.physical) {
                (Some(a), Some(b)) => {
                    if !a.same_current(b, budget)? {
                        return Ok(false);
                    }
                }
                (None, None) => {}
                _ => return Ok(false),
            }
            match (&x.scalar, &y.scalar) {
                (Some(a), Some(b)) => {
                    if !a.same_definition(b, budget)? {
                        return Ok(false);
                    }
                }
                (None, None) => {}
                _ => return Ok(false),
            }
            if x.headers.len() != y.headers.len() {
                return Ok(false);
            }
            for (a, b) in x.headers.iter().zip(&y.headers) {
                if !a.same_binding(b, budget)? {
                    return Ok(false);
                }
            }
            for (a_child, b_child) in x.children.iter().zip(&y.children) {
                if !same(a, *a_child, b, *b_child, depth + 1, budget)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        same(self, self.selected, other, other.selected, 0, budget)
    }

    pub(crate) fn validate_current(
        &self,
        cursor: &o::ResourceCursor,
        budget: &mut o::CursorBudget,
    ) -> Result<(), o::CursorError> {
        // Recollect only the selected detached binding and selected leaf snapshots.
        // No State/graph clone or ambient caller transport is involved.
        self.visit_nodes(budget, |node, value, _, budget| {
            match &node.presence {
                Presence::Missing { parent, parent_tree, field } => {
                    if node.logical.is_some() || node.physical.is_some() || node.scalar.is_some()
                        || !node.headers.is_empty()
                    { return Err(invalid("missing source child retained current authority")); }
                    let current = cursor.symbolic_cpu_detached_logical_tree(parent_tree.root(), budget)?;
                    if !parent.same_binding(current.identity(), budget)?
                        || !current.missing_fields().contains(field)
                        || !parent_tree.same_current(&current, budget)?
                    { return Err(invalid("source missing child no longer has its actual parent mask and lender equations")); }
                    return Ok(());
                }
                Presence::Present => {}
            }
            if let Some(tree) = &node.logical {
                let current = cursor.symbolic_cpu_detached_logical_tree(tree.root(), budget)?;
                if !tree.identity().same_binding(current.identity(), budget)?
                    || !tree.same_current(&current, budget)?
                { return Err(invalid("source recipe logical slots, masks or acquisitions changed")); }
            }
            if let Some(snapshot) = &node.physical {
                let Data::Leaf(leaf) = &value.data else { return Err(invalid("non-leaf retained physical authority")); };
                let lens = cursor.symbolic_cpu_source_lens(leaf.place, leaf.loan, budget)?;
                let stored = node.lens.as_ref().ok_or_else(|| invalid("physical recipe has no authentic semantic lens"))?;
                if !stored.same_binding(&lens, budget)? {
                    return Err(invalid("source recipe selected semantic lens changed"));
                }
                let current = cursor.symbolic_cpu_storage_snapshot(leaf.place, leaf.loan, lens.projection(), budget)?;
                if !snapshot.same_binding(&current, budget)? || !snapshot.same_current(&current, budget)? {
                    return Err(invalid("source recipe selected current storage or parent headers changed"));
                }
                if let Some(tree) = &node.logical {
                    cursor.check_symbolic_cpu_logical_storage_binding(tree.root(), &current, budget)?;
                }
                let bindings = cursor.symbolic_cpu_source_header_bindings(&current, budget)?;
                if bindings.len() != node.headers.len() {
                    return Err(invalid("source recipe omitted a current header ancestor"));
                }
                for (captured, actual) in node.headers.iter().zip(&bindings) {
                    captured.validate_snapshot(&current, budget)?;
                    if !captured.same_binding(actual, budget)? {
                        return Err(invalid("source recipe current header/lender equation changed"));
                    }
                }
            }
            if let Some(definition) = &node.scalar {
                let current = match &value.data {
                    Data::Leaf(leaf) if leaf.copy && leaf.slot =>
                        cursor.cpu_copy_slot_scalar(leaf.place, budget)?,
                    Data::Copy => {
                        let label = value.scalar.ok_or_else(||
                            invalid("source scalar value lost its immutable defining label"))?;
                        cursor.check_symbolic_cpu_scalar_binding(label, budget)?
                    }
                    Data::Leaf(_) | Data::Record(_) | Data::Control(_) =>
                        return Err(invalid("non-scalar source descriptor retained scalar value authority")),
                };
                if !definition.same_definition(&current, budget)? {
                    return Err(invalid("source recipe current Copy value changed defining receipt"));
                }
            }
            Ok(())
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn capture_node(
    cursor: &o::ResourceCursor,
    value: &Value,
    logical: Option<o::CpuDetachedLogicalTree>,
    presence: Presence,
    path: &mut Vec<usize>,
    nodes: &mut Vec<RecipeNode>,
    header_roles: &[bool],
    budget: &mut o::CursorBudget,
) -> Result<usize, o::CursorError> {
    if path.len() > 256 {
        return Err(exhausted("source recipe capture depth exceeded"));
    }
    if matches!(value.data, Data::Control(_)) {
        return Err(invalid(
            "control Value reached data-only source recipe adapter",
        ));
    }
    if logical.as_ref().is_some_and(|tree| {
        matches!(
            tree.disposition(),
            o::CpuLogicalRootDisposition::Moved { .. } | o::CpuLogicalRootDisposition::Retired
        )
    }) {
        return Err(invalid(
            "inactive logical token requires its explicit conditional-retirement witness",
        ));
    }
    let mut node = RecipeNode {
        metadata_path: copy_path(path, budget)?,
        children: Vec::new(),
        presence,
        logical,
        physical: None,
        lens: None,
        scalar: None,
        headers: Vec::new(),
        header_bindings: Vec::new(),
    };
    let present = matches!(node.presence, Presence::Present);
    if !present && matches!(&value.data, Data::Leaf(leaf) if leaf.source_lens.is_none()) {
        return Err(invalid(
            "missing leaf metadata lost its genuine historical source lens descriptor",
        ));
    }
    if present {
        match &value.data {
            Data::Leaf(leaf) => {
                let known_header = *header_roles.get(nodes.len()).ok_or_else(|| {
                    invalid("source recipe omitted its actual typed leaf classification")
                })?;
                let lens = cursor.symbolic_cpu_source_lens(leaf.place, leaf.loan, budget)?;
                let snapshot = cursor.symbolic_cpu_storage_snapshot(
                    leaf.place,
                    leaf.loan,
                    lens.projection(),
                    budget,
                )?;
                let binding_cost = snapshot.source_copy_cost()?.0;
                budget.charge_metadata(add(binding_cost, binding_cost)?, 0, 0)?;
                if !snapshot.source_binding_present() {
                    return Err(invalid(
                        "present source leaf has no captured genuine storage binding",
                    ));
                }
                if let Some(tree) = &node.logical {
                    cursor.check_symbolic_cpu_logical_storage_binding(
                        tree.root(),
                        &snapshot,
                        budget,
                    )?;
                }
                node.headers = cursor.symbolic_cpu_source_header_bindings(&snapshot, budget)?;
                for binding in &node.headers {
                    binding.validate_snapshot(&snapshot, budget)?;
                    let (place, birth, path) = binding.key();
                    reserve(&mut node.header_bindings, 1, budget)?;
                    charge_shell::<o::CpuSymbolicHeaderRef>(budget)?;
                    node.header_bindings.push((
                        binding.header().clone(),
                        (place, birth, copy_path(path, budget)?),
                    ));
                }
                // A raw layout pin can denote ordinary opaque storage, not a
                // shared header. Original typed shared roles and actual payload
                // helper lenses require genuine current header birth receipts.
                let mut check_key = |key: &regions::PayloadKey| -> Result<(), o::CursorError> {
                    budget.charge_metadata(
                        node.headers
                            .len()
                            .saturating_add(key.path.len())
                            .saturating_add(1),
                        0,
                        0,
                    )?;
                    if !node.headers.iter().any(|binding| {
                        let (place, birth, path) = binding.key();
                        place == key.root && birth == key.birth && path == key.path
                    }) {
                        return Err(invalid(
                            "source leaf pin lacks its genuine current header ancestry receipt",
                        ));
                    }
                    Ok(())
                };
                let projected_payload = lens
                    .projection()
                    .iter()
                    .any(|step| matches!(step, LoanPathStep::SharedPayload { .. }));
                if known_header || projected_payload || !leaf.payload_chain.is_empty() {
                    let pin = leaf.pin.as_ref().ok_or_else(|| {
                        invalid("typed shared/payload leaf lost its actual header provenance key")
                    })?;
                    check_key(pin)?;
                }
                for link in &leaf.payload_chain {
                    check_key(&link.key)?;
                }
                if snapshot.initialized() && leaf.copy && leaf.slot {
                    // Value.scalar can be stale through a storage alias. The
                    // canonical current cell receipt, not that label, defines
                    // the selected initialized Copy storage contents.
                    node.scalar = Some(cursor.cpu_copy_slot_scalar(leaf.place, budget)?);
                }
                node.lens = Some(lens);
                node.physical = Some(snapshot);
            }
            Data::Copy => {
                if let Some(label) = value.scalar {
                    node.scalar = Some(cursor.check_symbolic_cpu_scalar_binding(label, budget)?);
                }
            }
            Data::Control(_) => {
                return Err(invalid(
                    "control Value reached data-only source recipe adapter",
                ));
            }
            Data::Record(_) => {}
        }
    }
    let index = nodes.len();
    reserve(nodes, 1, budget)?;
    nodes.push(node);
    if let Data::Record(fields) = &value.data {
        let mut children = Vec::new();
        reserve(&mut children, fields.len(), budget)?;
        for (field, child) in fields.iter().enumerate() {
            let (presence, logical) = match &nodes[index].presence {
                Presence::Missing {
                    parent,
                    parent_tree,
                    field,
                } => {
                    let cost = parent.source_copy_cost();
                    budget.charge_metadata(cost.0, cost.0, cost.1)?;
                    let cost = parent_tree.copy_cost()?;
                    budget.charge_metadata(cost.0, cost.0, cost.1)?;
                    (
                        Presence::Missing {
                            parent: parent.clone(),
                            parent_tree: parent_tree.clone(),
                            field: *field,
                        },
                        None,
                    )
                }
                Presence::Present => {
                    if let Some(parent) = &nodes[index].logical {
                        budget.charge_metadata(parent.fields().len().saturating_add(1), 0, 0)?;
                        if parent.fields().contains(&field) {
                            match parent.field(field, budget)? {
                                o::CpuDetachedLogicalField::Missing {
                                    parent: identity,
                                    field,
                                } => {
                                    let cost = parent.copy_cost()?;
                                    budget.charge_metadata(cost.0, cost.0, cost.1)?;
                                    (
                                        Presence::Missing {
                                            parent: identity,
                                            parent_tree: parent.clone(),
                                            field,
                                        },
                                        None,
                                    )
                                }
                                o::CpuDetachedLogicalField::Present(tree) => {
                                    // A child view still names its parent's whole fact
                                    // graph; validation re-detaches from the child's own
                                    // root, so retain exactly that self-rooted tree.
                                    let detached = cursor
                                        .symbolic_cpu_detached_logical_tree(tree.root(), budget)?;
                                    (Presence::Present, Some(detached))
                                }
                            }
                        } else if Lower::source_affine(child) {
                            return Err(invalid(
                                "source affine child is outside genuine logical slot schema",
                            ));
                        } else {
                            (Presence::Present, None)
                        }
                    } else if let Some(root) = &child.aggregate_root {
                        (
                            Presence::Present,
                            Some(cursor.symbolic_cpu_detached_logical_tree(root, budget)?),
                        )
                    } else {
                        (Presence::Present, None)
                    }
                }
            };
            reserve(path, 1, budget)?;
            path.push(field);
            let child = capture_node(
                cursor,
                child,
                logical,
                presence,
                path,
                nodes,
                header_roles,
                budget,
            )?;
            path.pop();
            children.push(child);
        }
        nodes[index].children = children;
        // Public census at a record includes every selected descendant header.
        // The backing receipt remains on its actual physical leaf only.
        let descendants = copy_path(&nodes[index].children, budget)?;
        for child in descendants {
            let count = nodes[child].header_bindings.len();
            for entry in 0..count {
                let (header, (place, birth, path)) = &nodes[child].header_bindings[entry];
                let copied_path = copy_path(path, budget)?;
                charge_shell::<o::CpuSymbolicHeaderRef>(budget)?;
                let copied = (header.clone(), (*place, *birth, copied_path));
                reserve(&mut nodes[index].header_bindings, 1, budget)?;
                nodes[index].header_bindings.push(copied);
            }
        }
    }
    Ok(index)
}

impl Lower<'_> {
    pub(super) fn cpu_capture_source_value_recipe(
        &mut self,
        world: &World,
        value: &Value,
        span: Span,
    ) -> Result<CpuSymbolicSourceValueRecipe, Diagnostic> {
        let types = self.cpu_capture_original_joint_types(world, &[value], span)?;
        self.cpu_capture_source_value_recipe_with_types(world, value, &types, span)
    }

    pub(super) fn cpu_capture_source_value_recipe_for_job(
        &mut self,
        world: &World,
        actual_job: usize,
        value: &Value,
        span: Span,
    ) -> Result<CpuSymbolicSourceValueRecipe, Diagnostic> {
        let types =
            self.cpu_capture_original_joint_types_for_job(world, actual_job, &[value], &[], span)?;
        self.cpu_capture_source_value_recipe_with_types(world, value, &types, span)
    }

    pub(super) fn cpu_capture_source_value_recipe_with_types(
        &mut self,
        world: &World,
        value: &Value,
        types: &Rc<regions::CpuOriginalJointTypes>,
        span: Span,
    ) -> Result<CpuSymbolicSourceValueRecipe, Diagnostic> {
        let cursor = world.cursor.actual(span)?;
        let program = self
            .source_root_frame(world, span)?
            .source_program()
            .clone();
        let cost = types
            .copy_cost()
            .map_err(|cause| cursor_error(cause, span))?;
        self.budget
            .charge_metadata(cost.0, cost.0, cost.1)
            .map_err(|cause| cursor_error(cause, span))?;
        let semantic_metadata =
            self.cpu_capture_original_source_value_metadata(world, value, Rc::clone(types), span)?;
        self.charge(value.count(), span)?;
        self.budget
            .charge_metadata(1, 1, std::mem::size_of::<Value>())
            .map_err(|cause| cursor_error(cause, span))?;
        let metadata = Rc::new(self.clone_value(value, span)?);
        let logical = value
            .aggregate_root
            .as_ref()
            .map(|root| cursor.symbolic_cpu_detached_logical_tree(root, &mut self.budget))
            .transpose()
            .map_err(|cause| cursor_error(cause, span))?;
        if matches!(value.data, Data::Record(_)) && logical.is_none() {
            return Err(error(
                "source record recipe lost its genuine whole logical root",
                span,
            ));
        }
        let mut nodes = Vec::new();
        let mut header_roles = Vec::new();
        self.cpu_source_recipe_header_roles(value, 0, &mut header_roles, span)?;
        let selected = capture_node(
            cursor,
            value,
            logical,
            Presence::Present,
            &mut Vec::new(),
            &mut nodes,
            &header_roles,
            &mut self.budget,
        )
        .map_err(|cause| cursor_error(cause, span))?;
        let metadata_work = nodes
            .iter()
            .try_fold(value.count(), |work, node| {
                add(work, add(node.metadata_path.len(), 1)?)
            })
            .map_err(|cause| cursor_error(cause, span))?;
        charge_shell::<RecipeFacts>(&mut self.budget).map_err(|cause| cursor_error(cause, span))?;
        charge_shell::<CpuSymbolicSourceValueRecipe>(&mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        Ok(CpuSymbolicSourceValueRecipe {
            facts: Rc::new(RecipeFacts {
                program,
                metadata,
                semantic_metadata,
                nodes,
                metadata_work,
            }),
            selected,
        })
    }

    fn cpu_source_recipe_header_roles(
        &mut self,
        value: &Value,
        depth: usize,
        roles: &mut Vec<bool>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if depth > 256 {
            return Err(error("source recipe typed metadata depth exceeded", span));
        }
        if matches!(value.data, Data::Control(_)) {
            return Err(error(
                "control Value reached data-only source recipe adapter",
                span,
            ));
        }
        let header = if matches!(value.data, Data::Leaf(_)) {
            if let Some(ty) = value.ty {
                matches!(
                    self.solver.intrinsic_parts(ty, span)?,
                    Some((
                        Intrinsic::LocalShared
                            | Intrinsic::LocalWeak
                            | Intrinsic::AtomicShared
                            | Intrinsic::AtomicWeak,
                        _
                    ))
                )
            } else {
                false
            }
        } else {
            false
        };
        cpu_source_sites_reserve(roles, 1, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        roles.push(header);
        if let Data::Record(fields) = &value.data {
            for child in fields {
                self.cpu_source_recipe_header_roles(child, depth + 1, roles, span)?;
            }
        }
        Ok(())
    }
}
