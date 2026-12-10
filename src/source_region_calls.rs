//! Source-only complete-case preparation and atomic call installation.
use super::*;

type SourceCallSnapshot = (Vec<(usize, OwnershipShape)>, BTreeMap<usize, Region>);

struct PreparedStorage {
    target: sr::Target,
    shape: OwnershipShape,
    root: Region,
    leaves: Vec<(Vec<usize>, Region)>,
}

impl State {
    pub(super) fn compatible_payload_selection(&self, selected: &View) -> Result<bool, Fault> {
        for other in self
            .views
            .values()
            .chain(self.source_returned_borrows.iter().map(|fact| &fact.origin))
        {
            let work = selected
                .path
                .len()
                .checked_add(other.path.len())
                .and_then(|n| n.checked_add(1))
                .and_then(|initial| {
                    selected
                        .payload
                        .iter()
                        .chain(&other.payload)
                        .try_fold(initial, |n, frame| {
                            n.checked_add(frame.path.len())?
                                .checked_add(frame.handle.selection_work())?
                                .checked_add(frame.shape.selection_work())
                        })
                })
                .ok_or_else(|| fault("O300", "source payload correlation work overflow"))?;
            self.path_work.charge(work)?;
            if selected.root != other.root || selected.path != other.path {
                continue;
            }
            for (a, b) in selected.payload.iter().zip(&other.payload) {
                if a.handle != b.handle || a.shape != b.shape {
                    return Ok(false);
                }
                if a.path != b.path {
                    break;
                }
            }
        }
        Ok(true)
    }

    fn source_view_matches_selection(
        &self,
        from: Place,
        view: &View,
        selection: &sr::BorrowedSelection,
    ) -> Result<bool, Fault> {
        let (work, _) = selection
            .copy_cost()
            .ok_or_else(|| fault("O300", "borrowed source selection work overflow"))?;
        self.path_work.charge(work)?;
        if view.root != self.live(from)? || view.shape != selection.shape {
            return Ok(false);
        }
        let base = self.views.get(&from);
        let base_path = base.map_or(&[][..], |view| view.path.as_slice());
        let base_payload = base.map_or(&[][..], |view| view.payload.as_slice());
        let suffix = if let Some((last, parents)) = base_payload.split_last() {
            if view.path != base_path || view.payload.len() < base_payload.len() {
                return Ok(false);
            }
            if view.payload.get(..parents.len()) != Some(parents) {
                return Ok(false);
            }
            let projected = &view.payload[parents.len()];
            if projected.handle != last.handle
                || projected.shape != last.shape
                || projected.path.strip_prefix(last.path.as_slice())
                    != Some(selection.path.as_slice())
            {
                return Ok(false);
            }
            &view.payload[base_payload.len()..]
        } else {
            if view.path.strip_prefix(base_path) != Some(selection.path.as_slice()) {
                return Ok(false);
            }
            view.payload.as_slice()
        };
        Ok(suffix.len() == selection.payload.len()
            && suffix
                .iter()
                .zip(&selection.payload)
                .all(|(actual, expected)| {
                    actual.handle == expected.handle
                        && actual.shape == expected.shape
                        && actual.path == expected.path
                }))
    }

    fn source_borrowed_case_compatible(
        &self,
        contract: &SourceAffineCall,
        case: &sr::Case,
        limits: &VerificationLimits,
    ) -> Result<bool, Fault> {
        if case.borrowed.len() != contract.source_results.len() {
            return Err(fault(
                "O107",
                "source joint case lacks complete borrowed selections",
            ));
        }
        let mut compatible = true;
        for (index, (selection, (input, _, projection, _, kind, _))) in case
            .borrowed
            .iter()
            .zip(&contract.source_results)
            .enumerate()
        {
            if contract.source_result_ordinals.get(index) != Some(&selection.result_ordinal)
                || selection.input_ordinal != *input
                || selection.kind != *kind
            {
                return Err(fault(
                    "O107",
                    "source joint borrowed selection differs from exact output mapping",
                ));
            }
            let (_, from, mode, _, _, _) = contract
                .arguments
                .iter()
                .find(|(ordinal, _, _, _, _, _)| ordinal == input)
                .ok_or_else(|| {
                    fault(
                        "O107",
                        "source joint borrowed selection lost its original input",
                    )
                })?;
            if *mode == InputKind::Owned {
                return Err(fault(
                    "O107",
                    "source joint borrowed selection uses a consuming input",
                ));
            }
            // Mutable selected shapes are resolved only after installing this
            // case's poststate. External descendant loans are excluded later
            // by ordinary call permission preflight, never by case filtering.
            if *mode == InputKind::Exclusive {
                continue;
            }
            let views = self.source_projection_views(
                SourceProjectionOrigin::LivePlace(*from),
                projection,
                limits,
            )?;
            let mut structural = false;
            let mut feasible = false;
            for view in views {
                if self.source_view_matches_selection(*from, &view, selection)? {
                    structural = true;
                    feasible |= self.compatible_payload_selection(&view)?;
                }
            }
            if !structural {
                return Err(fault(
                    "O107",
                    "source borrowed selection is foreign to its sealed projection",
                ));
            }
            compatible &= feasible;
        }
        Ok(compatible)
    }

    fn source_call_snapshot(
        &self,
        contract: &SourceAffineCall,
    ) -> Result<SourceCallSnapshot, Fault> {
        self.path_work.charge_copy(
            contract.arguments.len().saturating_mul(2),
            contract.arguments.len().saturating_mul(192),
        )?;
        let mut entries = Self::partial_vec(contract.arguments.len())?;
        let mut substitution = BTreeMap::new();
        for (ordinal, place, _, alternatives, _, _) in &contract.arguments {
            let (root, path, _) = self.place_footprint(*place)?;
            self.initialized_path(root, &path)?;
            let selected = self
                .views
                .get(place)
                .filter(|view| !view.payload.is_empty())
                .map(|view| view.shape.clone())
                .or_else(|| {
                    self.composites
                        .get(&root)
                        .and_then(|c| c.shape.project(&path))
                })
                .or_else(|| self.allocations.get(&root).and_then(|a| a.shape.clone()))
                .or_else(|| {
                    alternatives
                        .alternatives()
                        .iter()
                        .find(|shape| {
                            shape.ground_type() == crate::ast::Type::BufferI64
                                && path.is_empty()
                                && self.allocations.contains_key(&root)
                        })
                        .cloned()
                })
                .ok_or_else(|| fault("O107", "source argument lacks exact selected storage"))?;
            self.path_work.charge(
                selected
                    .selection_work()
                    .saturating_mul(alternatives.alternative_count().saturating_add(1)),
            )?;
            if !alternatives.alternatives().contains(&selected)
                || substitution
                    .insert(*ordinal, self.owner_region(root)?)
                    .is_some()
            {
                return Err(fault(
                    "O107",
                    "source argument entry selection or ordinal differs",
                ));
            }
            entries.push((*ordinal, selected));
        }
        entries.sort_by_key(|(ordinal, _)| *ordinal);
        Ok((entries, substitution))
    }

    fn source_substitute(
        substitution: &BTreeMap<usize, Region>,
        lifetime: Lifetime,
    ) -> Result<Region, Fault> {
        match lifetime {
            Lifetime::FunctionRoot => Ok(Region(0)),
            Lifetime::Input(ordinal) => substitution.get(&ordinal).copied().ok_or_else(|| {
                fault(
                    "O107",
                    "source summary uses a foreign input lifetime ordinal",
                )
            }),
            Lifetime::CpuCapture(_) => Err(fault(
                "O107",
                "CPU capture lifetime requires exact input-envelope origin substitution",
            )),
        }
    }

    fn source_prove_requirements(
        &self,
        substitution: &BTreeMap<usize, Region>,
        requirements: &[Requirement],
    ) -> Result<(), Fault> {
        self.path_work
            .charge(requirements.len().saturating_mul(4).saturating_add(1))?;
        for requirement in requirements {
            match *requirement {
                Requirement::Equal(a, b) => self.require_same_region(
                    Self::source_substitute(substitution, a)?,
                    Self::source_substitute(substitution, b)?,
                )?,
                Requirement::Outlives(a, b) => self.require_outlives(
                    Self::source_substitute(substitution, a)?,
                    Self::source_substitute(substitution, b)?,
                )?,
                Requirement::StrictOutlives(a, b) => self.require_strict_outlives(
                    Self::source_substitute(substitution, a)?,
                    Self::source_substitute(substitution, b)?,
                )?,
            }
        }
        Ok(())
    }

    fn source_prepare_storage(
        &self,
        contract: &SourceAffineCall,
        storage: &sr::Storage,
        substitution: &BTreeMap<usize, Region>,
    ) -> Result<PreparedStorage, Fault> {
        let alternatives = match storage.target {
            sr::Target::OwnedResult(ordinal) => contract
                .owned_results
                .iter()
                .find(|(result, _, _)| *result == ordinal)
                .map(|(_, _, shape)| shape),
            sr::Target::MutablePoststate(ordinal) => contract
                .arguments
                .iter()
                .find(|(input, _, kind, _, _, _)| {
                    *input == ordinal && *kind == InputKind::Exclusive
                })
                .map(|(_, _, _, shape, _, _)| shape),
        }
        .ok_or_else(|| {
            fault(
                "O107",
                "source summary target differs from exact call inventory",
            )
        })?;
        let (entries, bytes) = storage
            .copy_cost()
            .ok_or_else(|| fault("O300", "source lifetime substitution metadata overflow"))?;
        self.path_work.charge_copy(entries, bytes)?;
        self.path_work
            .charge(entries.saturating_mul(alternatives.alternative_count().saturating_add(1)))?;
        if !alternatives.alternatives().contains(&storage.shape) {
            return Err(fault(
                "O107",
                "source summary selected target differs from authenticated alternatives",
            ));
        }
        let root = Self::source_substitute(substitution, storage.root)?;
        self.region_position(root)?;
        if let sr::Target::MutablePoststate(ordinal) = storage.target {
            let retained = substitution
                .get(&ordinal)
                .copied()
                .ok_or_else(|| fault("O107", "source mutable destination lifetime was lost"))?;
            self.require_same_region(root, retained)?;
        }
        let mut expected = Self::partial_vec(storage.shape.leaf_count())?;
        self.source_poststate_leaf_paths(&storage.shape, &mut Vec::new(), &mut expected)?;
        if expected.len() != storage.leaves.len() {
            return Err(fault(
                "O107",
                "source summary has incomplete active lifetime rows",
            ));
        }
        let mut leaves = Self::partial_vec(expected.len())?;
        for ((expected_path, _), (path, lifetime)) in expected.iter().zip(&storage.leaves) {
            if path != expected_path {
                return Err(fault(
                    "O107",
                    "source summary has duplicate, foreign, or unordered lifetime rows",
                ));
            }
            let region = Self::source_substitute(substitution, *lifetime)?;
            self.region_position(region)?;
            self.require_same_region(root, region)?;
            self.path_work.charge_copy(
                path.len(),
                path.len().saturating_mul(std::mem::size_of::<usize>()),
            )?;
            leaves.push((path.clone(), region));
        }
        Ok(PreparedStorage {
            target: storage.target,
            shape: storage.shape.clone(),
            root,
            leaves,
        })
    }

    fn source_prepare_case(
        &self,
        contract: &SourceAffineCall,
        case: &sr::Case,
        substitution: &BTreeMap<usize, Region>,
    ) -> Result<Vec<PreparedStorage>, Fault> {
        let expected = contract
            .owned_results
            .len()
            .checked_add(
                contract
                    .arguments
                    .iter()
                    .filter(|(_, _, kind, _, _, _)| *kind == InputKind::Exclusive)
                    .count(),
            )
            .ok_or_else(|| fault("O300", "source joint target inventory overflow"))?;
        if case.targets.len() != expected
            || case
                .targets
                .windows(2)
                .any(|pair| pair[0].target >= pair[1].target)
        {
            return Err(fault(
                "O107",
                "source summary joint target inventory is incomplete or duplicated",
            ));
        }
        self.source_prove_requirements(substitution, &case.requirements)?;
        let mut targets = Self::partial_vec(expected)?;
        for target in &case.targets {
            targets.push(self.source_prepare_storage(contract, target, substitution)?);
        }
        Ok(targets)
    }

    fn source_install_lifetimes(
        &mut self,
        place: Place,
        storage: &PreparedStorage,
    ) -> Result<(), Fault> {
        let (root, prefix, _) = self.place_footprint(place)?;
        let composite = self.composites.get(&root).ok_or_else(|| {
            fault(
                "O107",
                "prepared source result lacks selected owning storage",
            )
        })?;
        let selected = composite
            .shape
            .project(&prefix)
            .ok_or_else(|| fault("O107", "prepared source result path is invalid"))?;
        if selected != storage.shape {
            return Err(fault(
                "O107",
                "prepared source result selected storage differs",
            ));
        }
        if !prefix.is_empty() {
            self.require_same_region(composite.region, storage.root)?;
        }
        let count = composite
            .leaves
            .iter()
            .filter(|(path, _)| path.starts_with(&prefix))
            .count();
        if count != storage.leaves.len() {
            return Err(fault(
                "O107",
                "prepared source result leaf inventory differs",
            ));
        }
        self.path_work.charge(
            count
                .saturating_mul(2)
                .saturating_add(prefix.len())
                .saturating_add(1),
        )?;
        for ((path, leaf), (relative, region)) in composite
            .leaves
            .iter()
            .filter(|(path, _)| path.starts_with(&prefix))
            .zip(&storage.leaves)
        {
            if path[prefix.len()..] != relative[..] {
                return Err(fault("O107", "prepared source result leaf path differs"));
            }
            self.allocations
                .get_mut(leaf)
                .ok_or_else(|| fault("O107", "prepared source result leaf is absent"))?
                .region = *region;
        }
        // An InOut projection never replaces the enclosing aggregate root.
        if prefix.is_empty() && matches!(storage.target, sr::Target::OwnedResult(_)) {
            self.composites
                .get_mut(&root)
                .expect("checked result composite")
                .region = storage.root;
        }
        Ok(())
    }

    fn source_set_subtree_dependencies(
        &mut self,
        place: Place,
        dependencies: &InputDependencies,
    ) -> Result<(), Fault> {
        let (root, prefix, _) = self.place_footprint(place)?;
        let bound = self
            .root_dependencies(root)
            .union(dependencies, &self.path_work)?;
        let composite = self
            .composites
            .get_mut(&root)
            .ok_or_else(|| fault("O107", "source mutable dependency root is absent"))?;
        composite.input_dependencies = bound;
        for (path, leaf) in &composite.leaves {
            if path.starts_with(&prefix) {
                let allocation = self
                    .allocations
                    .get_mut(leaf)
                    .ok_or_else(|| fault("O107", "source mutable dependency leaf is absent"))?;
                allocation.input_dependencies = allocation
                    .input_dependencies
                    .union(dependencies, &self.path_work)?;
            }
        }
        Ok(())
    }

    fn source_havoc_targets(
        &self,
        contract: &SourceAffineCall,
    ) -> Result<Vec<Vec<PreparedStorage>>, Fault> {
        let mut inventory = Self::partial_vec(
            contract
                .owned_results
                .len()
                .saturating_add(contract.arguments.len()),
        )?;
        for (ordinal, _, shape) in &contract.owned_results {
            inventory.push((sr::Target::OwnedResult(*ordinal), shape, Region::UNRESOLVED));
        }
        for (ordinal, place, kind, shape, _, _) in &contract.arguments {
            if *kind == InputKind::Exclusive {
                let (owner, _, _) = self.place_footprint(*place)?;
                inventory.push((
                    sr::Target::MutablePoststate(*ordinal),
                    shape,
                    self.owner_region(owner)?,
                ));
            }
        }
        let mut products = vec![Vec::new()];
        for (target, alternatives, root) in inventory {
            let count = products
                .len()
                .checked_mul(alternatives.alternative_count())
                .ok_or_else(|| fault("O300", "source equation havoc product overflow"))?;
            let mut next = Self::partial_vec(count)?;
            for product in products {
                let mut original = Some(product);
                let mut shapes = alternatives.alternatives().iter().peekable();
                while let Some(shape) = shapes.next() {
                    let mut paths = Self::partial_vec(shape.leaf_count())?;
                    self.source_poststate_leaf_paths(shape, &mut Vec::new(), &mut paths)?;
                    let mut candidate = if shapes.peek().is_none() {
                        original
                            .take()
                            .expect("final provisional target alternative")
                    } else {
                        let product = original.as_ref().expect("provisional target alternative");
                        let copy_entries = product
                            .iter()
                            .try_fold(1usize, |n, storage: &PreparedStorage| {
                                storage.leaves.iter().try_fold(n, |n, (path, _)| {
                                    n.checked_add(path.len().checked_add(1)?)
                                })
                            })
                            .ok_or_else(|| fault("O300", "source equation target copy overflow"))?;
                        self.path_work
                            .charge_copy(copy_entries, copy_entries.saturating_mul(128))?;
                        let mut copy = Self::partial_vec(product.len().saturating_add(1))?;
                        for storage in product {
                            copy.push(PreparedStorage {
                                target: storage.target,
                                shape: storage.shape.clone(),
                                root: storage.root,
                                leaves: storage.leaves.clone(),
                            });
                        }
                        copy
                    };
                    if candidate.len() == candidate.capacity() {
                        self.path_work.charge_copy(
                            candidate.len().saturating_add(1),
                            candidate
                                .len()
                                .saturating_add(1)
                                .saturating_mul(std::mem::size_of::<PreparedStorage>()),
                        )?;
                        candidate.try_reserve_exact(1).map_err(|_| {
                            fault("O300", "source equation target reservation failed")
                        })?;
                    }
                    self.path_work.charge_copy(
                        paths.len(),
                        paths
                            .len()
                            .saturating_mul(std::mem::size_of::<(Vec<usize>, Region)>()),
                    )?;
                    let mut leaves = Self::partial_vec(paths.len())?;
                    for (path, _) in paths {
                        leaves.push((path, Region::UNRESOLVED));
                    }
                    candidate.push(PreparedStorage {
                        target,
                        shape: shape.clone(),
                        root,
                        leaves,
                    });
                    next.push(candidate);
                }
            }
            products = next;
        }
        Ok(products)
    }

    fn source_install_borrowed_cases(
        initial: State,
        contract: &SourceAffineCall,
        count: usize,
        limits: &VerificationLimits,
        expected: Option<&[sr::BorrowedSelection]>,
    ) -> Result<Vec<State>, Fault> {
        let mut cases = Self::partial_vec(1)?;
        cases.push(initial);
        for (index, (ordinal, to, projection, loan, kind, region)) in
            contract.source_results.iter().enumerate()
        {
            let (_, from, _, _, _, _) = contract
                .arguments
                .iter()
                .find(|(input, _, _, _, _, _)| input == ordinal)
                .ok_or_else(|| fault("O107", "source result input was lost"))?;
            let selection = expected.and_then(|selections| selections.get(index));
            let mut next = Self::partial_vec(count)?;
            for candidate in cases {
                let mut views = candidate.source_projection_views(
                    SourceProjectionOrigin::LivePlace(*from),
                    projection,
                    limits,
                )?;
                let mut failure = None;
                views.retain(|view| {
                    if failure.is_some() {
                        return false;
                    }
                    let matched = selection
                        .map_or(Ok(true), |selection| {
                            candidate.source_view_matches_selection(*from, view, selection)
                        })
                        .and_then(|matched| {
                            if matched {
                                candidate.compatible_payload_selection(view)
                            } else {
                                Ok(false)
                            }
                        });
                    match matched {
                        Ok(matched) => matched,
                        Err(error) => {
                            failure = Some(error);
                            false
                        }
                    }
                });
                if let Some(error) = failure {
                    return Err(error);
                }
                if selection.is_some() && views.is_empty() {
                    return Err(fault(
                        "O107",
                        "source joint borrowed selections conflict with the selected poststate",
                    ));
                }
                let mut views = views.into_iter().peekable();
                let mut original = Some(candidate);
                while let Some(mut view) = views.next() {
                    let mut result = if views.peek().is_none() {
                        original.take().expect("final checked borrowed result case")
                    } else {
                        original
                            .as_ref()
                            .expect("checked borrowed result case")
                            .clone_source_case()?
                    };
                    if expected.is_none() {
                        view.grounded = false;
                    }
                    result.install_source_result(
                        *from,
                        *to,
                        view,
                        (*loan, *kind),
                        *region,
                        limits,
                    )?;
                    next.push(result);
                }
            }
            cases = next;
        }
        Ok(cases)
    }

    pub(super) fn call_source_region_relation(
        &mut self,
        contract: &SourceAffineCall,
        location: AllocationId,
        limits: &VerificationLimits,
    ) -> Result<(), Fault> {
        if !self.source_authorized {
            return Err(fault(
                "O107",
                "source region calls require invocation-bound source authority",
            ));
        }
        let table = self
            .symbolic_regions
            .table
            .as_ref()
            .ok_or_else(|| fault("O107", "source region call lacks its invocation arena"))?
            .clone();
        match location {
            AllocationId::Source { .. } => {
                if table.phase != sr::Phase::Sealed
                    || contract.site.is_some()
                    || contract
                        .cursor_arena
                        .as_ref()
                        .is_none_or(|arena| !Rc::ptr_eq(&arena.0, &table))
                {
                    return Err(fault(
                        "O107",
                        "source cursor cannot replay an equation, foreign arena, or source callsite descriptor",
                    ));
                }
            }
            AllocationId::Operation { .. } => {
                if contract.site.is_none() || contract.cursor_arena.is_some() {
                    return Err(fault(
                        "O107",
                        "source body cannot replay a cursor call descriptor",
                    ));
                }
            }
            _ => {
                return Err(fault(
                    "O107",
                    "source call lacks an authenticated execution site",
                ));
            }
        }
        let summary = table
            .functions
            .get(contract.callee)
            .ok_or_else(|| fault("O107", "source call references a foreign callee summary"))?;
        if table.phase == sr::Phase::Sealed && summary.status == sr::Status::Unresolved {
            return Err(fault("O107", "source call summary is unresolved"));
        }
        if contract.arguments.len() > limits.max_live_resources.min(4096)
            || contract.owned_results.len() > limits.max_live_resources.min(4096)
            || contract.source_results.len() > limits.max_active_loans.min(4096)
        {
            return Err(fault(
                "O300",
                "source region call interface budget exceeded",
            ));
        }
        if contract.source_result_ordinals.len() != contract.source_results.len()
            || contract
                .source_result_ordinals
                .windows(2)
                .any(|pair| pair[0] >= pair[1])
        {
            return Err(fault(
                "O107",
                "source call lacks its complete original borrowed-result ordinal map",
            ));
        }
        let borrowed = contract
            .source_results
            .iter()
            .flat_map(|(_, _, projection, _, _, _)| projection.steps())
            .filter_map(|step| match step {
                SourceLoanProjectionStep::SharedPayload { projection } => {
                    Some(projection.payload().alternative_count())
                }
                SourceLoanProjectionStep::RecordField { .. } => None,
            })
            .try_fold(1usize, |n, count| n.checked_mul(count))
            .ok_or_else(|| fault("O300", "source borrowed call product overflow"))?;
        let known = summary.cases.len().max(1);
        let product =
            if table.phase == sr::Phase::Equations {
                known.max(contract.product_count().ok_or_else(|| {
                    fault("O300", "source region equation shape product overflow")
                })?)
            } else {
                known
            };
        let relational = product
            .checked_mul(self.alternatives.len().saturating_add(1))
            .ok_or_else(|| fault("O300", "source region joint case product overflow"))?;
        let added = contract
            .owned_results
            .iter()
            .map(|(_, _, shape)| shape.max_leaf_count().max(1))
            .chain(
                contract
                    .arguments
                    .iter()
                    .filter(|(_, _, kind, _, _, _)| *kind == InputKind::Exclusive)
                    .map(|(_, _, _, shape, _, _)| shape.max_leaf_count().max(1)),
            )
            .try_fold(0usize, |n, count| n.checked_add(count))
            .ok_or_else(|| fault("O300", "source region call staging leaf overflow"))?;
        self.source_sum_staging(relational, added, limits)?;
        let mut installed = Self::partial_vec(relational)?;
        let mut nonreturn = None;
        for state in self.cases() {
            let base = state.clone_source_case()?;
            let (entries, substitution) = base.source_call_snapshot(contract)?;
            let mut covered = false;
            for (entry, requirements) in &summary.safety {
                let work = entries
                    .iter()
                    .try_fold(1usize, |n, (_, shape)| {
                        n.checked_add(shape.selection_work())?.checked_add(1)
                    })
                    .ok_or_else(|| fault("O300", "source safety matching work overflow"))?;
                base.path_work.charge(work)?;
                if *entry == entries {
                    covered = true;
                    base.source_prove_requirements(&substitution, requirements)?;
                }
            }
            if table.phase == sr::Phase::Sealed && !covered {
                return Err(fault(
                    "O107",
                    "source region summary lacks the actual entry safety envelope",
                ));
            }
            if covered && summary.status == sr::Status::NoNormalReturn {
                let mut candidate = base;
                candidate.source_call_preflight(contract, location, limits)?;
                candidate.record_cpu_no_normal_call(contract, &table, summary)?;
                candidate.symbolic_regions.nonreturn = true;
                nonreturn = Some(candidate);
                continue;
            }
            let mut prepared = Self::partial_vec(product)?;
            for case in &summary.cases {
                let (work, _) = case
                    .copy_cost()
                    .ok_or_else(|| fault("O300", "source joint tuple matching work overflow"))?;
                base.path_work.charge(work)?;
                if case.entries == entries {
                    if !base.source_borrowed_case_compatible(contract, case, limits)? {
                        continue;
                    }
                    let candidate = base.clone_source_case()?;
                    let targets = candidate.source_prepare_case(contract, case, &substitution)?;
                    prepared.push((candidate, targets, Some(case.borrowed.as_slice())));
                }
            }
            if prepared.is_empty() && table.phase == sr::Phase::Sealed {
                let mut candidate = base;
                candidate.source_call_preflight(contract, location, limits)?;
                candidate.symbolic_regions.nonreturn = true;
                nonreturn = Some(candidate);
                continue;
            }
            if prepared.is_empty() {
                for targets in base.source_havoc_targets(contract)? {
                    prepared.push((base.clone_source_case()?, targets, None));
                }
            }
            // Every matching joint case passes lifetime/destination preparation
            // before any candidate acquires a lock or retires a Take owner.
            base.path_work.charge(
                prepared
                    .len()
                    .saturating_mul(2)
                    .saturating_add(contract.arguments.len())
                    .saturating_add(1),
            )?;
            if table.phase == sr::Phase::Equations
                && prepared
                    .iter()
                    .any(|(_, _, selections)| selections.is_none())
                && contract
                    .arguments
                    .iter()
                    .any(|(_, _, kind, _, _, _)| *kind == InputKind::Exclusive)
            {
                // A retained destination lifetime does not ground a guessed
                // mutable selection, especially a selected zero-leaf owner.
                // Base-path tuples may seed the next equation pass, but this
                // provisional mutation cannot certify an exit or body safety.
                for (candidate, _, selections) in &mut prepared {
                    if selections.is_none() {
                        candidate.symbolic_regions.unresolved.set(true);
                        candidate.symbolic_regions.safety.borrow_mut()?.unresolved = true;
                    }
                }
            }
            for (mut candidate, targets, selections) in prepared {
                let mut dependencies = InputDependencies::Empty;
                for (_, place, _, _, _, _) in &contract.arguments {
                    dependencies = dependencies
                        .union(&candidate.dependencies(*place)?, &candidate.path_work)?;
                }
                candidate.source_call_preflight(contract, location, limits)?;
                let mut slot = 1usize;
                for target in targets {
                    let identity = location.result_slot(slot);
                    slot = slot
                        .checked_add(target.shape.leaf_count().max(1))
                        .ok_or_else(|| fault("O300", "source region call identity overflow"))?;
                    let place = match target.target {
                        sr::Target::OwnedResult(ordinal) => {
                            let (_, place, _) = contract
                                .owned_results
                                .iter()
                                .find(|(result, _, _)| *result == ordinal)
                                .ok_or_else(|| {
                                    fault("O107", "prepared owning result ordinal was lost")
                                })?;
                            candidate.allocate_primitive(
                                *place,
                                target.root,
                                &target.shape,
                                identity,
                                limits,
                            )?;
                            candidate.set_dependencies(*place, dependencies.clone())?;
                            *place
                        }
                        sr::Target::MutablePoststate(ordinal) => {
                            let (_, place, _, _, _, _) = contract
                                .arguments
                                .iter()
                                .find(|(input, _, _, _, _, _)| *input == ordinal)
                                .ok_or_else(|| {
                                    fault("O107", "prepared mutable result ordinal was lost")
                                })?;
                            candidate.source_replace(*place, &target.shape, identity, limits)?;
                            candidate.source_set_subtree_dependencies(*place, &dependencies)?;
                            *place
                        }
                    };
                    candidate.source_install_lifetimes(place, &target)?;
                }
                for (_, _, kind, _, loan, _) in &contract.arguments {
                    if *kind != InputKind::Owned {
                        candidate.end_loan(*loan)?;
                    }
                }
                let bound = if selections.is_some() { 1 } else { borrowed };
                installed.extend(Self::source_install_borrowed_cases(
                    candidate, contract, bound, limits, selections,
                )?);
            }
        }
        if installed.is_empty() {
            *self = nonreturn.ok_or_else(|| {
                fault(
                    "O107",
                    "source call has neither checked normal cases nor proved nonreturn",
                )
            })?;
        } else {
            *self = Self::from_cases(installed, limits)?;
        }
        Ok(())
    }
}
