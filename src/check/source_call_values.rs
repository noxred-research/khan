//! Whole source-call value observations: immutable capture capsules over the
//! actual selected Value, its logical shell and selected controls. These issue
//! no entered frame, source/native relation or ownership authority.
use super::*;

#[derive(Clone, Debug)]
pub(crate) struct CpuSymbolicNativeSourceCallValue {
    fact: std::rc::Rc<CpuSymbolicNativeSourceCallValueFact>,
}
#[derive(Debug)]
struct CpuSymbolicNativeSourceCallValueFact {
    metadata: std::rc::Rc<CpuOriginalSourceValueMetadata>,
    kind: CpuSymbolicNativeSourceCallValueKind,
}
#[derive(Debug)]
pub(crate) enum CpuSymbolicNativeSourceCallValueKind {
    Data(CpuSymbolicSourceValueRecipe),
    Control(std::rc::Rc<CpuSourceControlSelectedValue>),
    Record {
        logical: Option<o::CpuDetachedLogicalTree>,
        // None ONLY means Missing in the actual logical field mask.
        fields: Vec<Option<CpuSymbolicNativeSourceCallValueKind>>,
    },
}
impl CpuSymbolicNativeSourceCallValue {
    pub(crate) fn metadata(&self) -> &std::rc::Rc<CpuOriginalSourceValueMetadata> {
        &self.fact.metadata
    }
    pub(crate) fn kind(&self) -> &CpuSymbolicNativeSourceCallValueKind {
        &self.fact.kind
    }
}

impl Lower<'_> {
    pub(in crate::check::shared_templates) fn cpu_capture_native_source_call_value(
        &mut self,
        world: &World,
        caller_job: usize,
        value: &Value,
        span: Span,
    ) -> Result<CpuSymbolicNativeSourceCallValue, Diagnostic> {
        let types =
            self.cpu_capture_original_joint_types_for_job(world, caller_job, &[value], &[], span)?;
        self.cpu_capture_native_source_call_value_with_types(world, caller_job, value, &types, span)
    }

    pub(in crate::check::shared_templates) fn cpu_capture_native_source_call_value_with_types(
        &mut self,
        world: &World,
        caller_job: usize,
        value: &Value,
        types: &std::rc::Rc<CpuOriginalJointTypes>,
        span: Span,
    ) -> Result<CpuSymbolicNativeSourceCallValue, Diagnostic> {
        let interface = self
            .jobs
            .get(caller_job)
            .and_then(|job| job.imports.as_ref())
            .ok_or_else(|| {
                error(
                    "source whole observation lacks its exact original registered Job",
                    span,
                )
            })?
            .original_interface();
        types
            .require_original_call_job(interface, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        let metadata = self.cpu_capture_original_source_value_metadata(
            world,
            value,
            std::rc::Rc::clone(types),
            span,
        )?;
        let logical = value
            .aggregate_root
            .as_ref()
            .map(|root| {
                world
                    .cursor
                    .actual(span)?
                    .symbolic_cpu_detached_logical_tree(root, &mut self.budget)
                    .map_err(|cause| cursor_error(cause, span))
            })
            .transpose()?;
        let kind = self.cpu_capture_native_source_call_value_kind(
            world, caller_job, value, types, logical, 0, span,
        )?;
        self.budget
            .charge_metadata(
                1,
                1,
                std::mem::size_of::<CpuSymbolicNativeSourceCallValueFact>()
                    + 2 * std::mem::size_of::<usize>(),
            )
            .map_err(|cause| cursor_error(cause, span))?;
        Ok(CpuSymbolicNativeSourceCallValue {
            fact: std::rc::Rc::new(CpuSymbolicNativeSourceCallValueFact { metadata, kind }),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn cpu_capture_native_source_call_value_kind(
        &mut self,
        world: &World,
        caller_job: usize,
        value: &Value,
        types: &std::rc::Rc<CpuOriginalJointTypes>,
        logical: Option<o::CpuDetachedLogicalTree>,
        depth: usize,
        span: Span,
    ) -> Result<CpuSymbolicNativeSourceCallValueKind, Diagnostic> {
        self.charge(1, span)?;
        if depth >= self.limits.max_depth.min(128) {
            return Err(error(
                "source call whole argument observation depth exhausted",
                span,
            ));
        }
        match &value.data {
            Data::Control(_) => {
                let actual = self.cpu_capture_selected_source_control_with_types(
                    world, caller_job, value, types, span,
                )?;
                self.budget
                    .charge_metadata(
                        1,
                        1,
                        std::mem::size_of::<CpuSourceControlSelectedValue>()
                            + 2 * std::mem::size_of::<usize>(),
                    )
                    .map_err(|cause| cursor_error(cause, span))?;
                Ok(CpuSymbolicNativeSourceCallValueKind::Control(
                    std::rc::Rc::new(actual),
                ))
            }
            Data::Record(values) => {
                if logical.is_none()
                    && !value
                        .original_type
                        .as_ref()
                        .is_some_and(|binding| binding.proves_copy())
                {
                    return Err(error(
                        "source call record observation lacks its genuine whole logical shell",
                        span,
                    ));
                }
                let mut fields = Vec::new();
                self.reserve_nodes(&mut fields, values.len(), values.len(), span)?;
                for (ordinal, field) in values.iter().enumerate() {
                    let child = match &logical {
                        Some(tree) if tree.fields().contains(&ordinal) => match tree
                            .field(ordinal, &mut self.budget)
                            .map_err(|cause| cursor_error(cause, span))?
                        {
                            o::CpuDetachedLogicalField::Missing { .. } => {
                                fields.push(None);
                                continue;
                            }
                            o::CpuDetachedLogicalField::Present(child) => Some(child),
                        },
                        _ => None,
                    };
                    fields.push(Some(self.cpu_capture_native_source_call_value_kind(
                        world,
                        caller_job,
                        field,
                        types,
                        child,
                        depth + 1,
                        span,
                    )?));
                }
                Ok(CpuSymbolicNativeSourceCallValueKind::Record { logical, fields })
            }
            Data::Copy | Data::Leaf(_) => Ok(CpuSymbolicNativeSourceCallValueKind::Data(
                self.cpu_capture_source_value_recipe_with_types(world, value, types, span)?,
            )),
        }
    }
}

impl CpuSymbolicNativeSourceCallValue {
    pub(crate) fn same_actual_current(
        &self,
        other: &Self,
        budget: &mut o::CursorBudget,
    ) -> Result<bool, o::CursorError> {
        fn same(
            left: &CpuSymbolicNativeSourceCallValueKind,
            right: &CpuSymbolicNativeSourceCallValueKind,
            depth: usize,
            budget: &mut o::CursorBudget,
        ) -> Result<bool, o::CursorError> {
            budget.charge_metadata(1, 0, 0)?;
            if depth >= 128 {
                return Err(o::CursorError {
                    code: "O300",
                    message: "source call current whole-value comparison depth exhausted".into(),
                });
            }
            match (left, right) {
                (
                    CpuSymbolicNativeSourceCallValueKind::Data(left),
                    CpuSymbolicNativeSourceCallValueKind::Data(right),
                ) => left.same_current(right, budget),
                (
                    CpuSymbolicNativeSourceCallValueKind::Control(left),
                    CpuSymbolicNativeSourceCallValueKind::Control(right),
                ) => left.same_current(right, budget),
                (
                    CpuSymbolicNativeSourceCallValueKind::Record {
                        logical: left,
                        fields: left_fields,
                    },
                    CpuSymbolicNativeSourceCallValueKind::Record {
                        logical: right,
                        fields: right_fields,
                    },
                ) => {
                    if left_fields.len() != right_fields.len() {
                        return Ok(false);
                    }
                    match (left, right) {
                        (Some(left), Some(right)) => {
                            if !left.same_current(right, budget)? {
                                return Ok(false);
                            }
                        }
                        (None, None) => {}
                        _ => return Ok(false),
                    }
                    for (left, right) in left_fields.iter().zip(right_fields) {
                        match (left, right) {
                            (None, None) => {}
                            (Some(left), Some(right)) => {
                                if !same(left, right, depth + 1, budget)? {
                                    return Ok(false);
                                }
                            }
                            _ => return Ok(false),
                        }
                    }
                    Ok(true)
                }
                _ => Ok(false),
            }
        }
        if !self
            .metadata()
            .same_call_sort_and_selection(other.metadata(), budget)?
        {
            return Ok(false);
        }
        // Records compare their genuine whole logical acquisition and complete
        // mask, then all actual data/scalar definitions and control acquisitions.
        // The coordinator independently authenticates exact original type/import
        // roles BEFORE calling. No graph, first leaf, or signature creates identity.
        same(self.kind(), other.kind(), 0, budget)
    }

    pub(crate) fn visit_observations<'a>(
        &'a self,
        budget: &mut o::CursorBudget,
        mut visitor: impl FnMut(
            &[usize],
            Option<&'a CpuSymbolicNativeSourceCallValueKind>,
            &mut o::CursorBudget,
        ) -> Result<(), o::CursorError>,
    ) -> Result<(), o::CursorError> {
        fn visit<'a>(
            kind: Option<&'a CpuSymbolicNativeSourceCallValueKind>,
            path: &mut Vec<usize>,
            budget: &mut o::CursorBudget,
            visitor: &mut impl FnMut(
                &[usize],
                Option<&'a CpuSymbolicNativeSourceCallValueKind>,
                &mut o::CursorBudget,
            ) -> Result<(), o::CursorError>,
        ) -> Result<(), o::CursorError> {
            budget.charge_metadata(1, 0, 0)?;
            if path.len() >= 128 {
                return Err(o::CursorError {
                    code: "O300",
                    message: "source whole observation traversal depth exhausted".into(),
                });
            }
            // None is an observed actual Missing field, not an absent proof.
            visitor(path, kind, budget)?;
            if let Some(CpuSymbolicNativeSourceCallValueKind::Record { fields, .. }) = kind {
                for (ordinal, field) in fields.iter().enumerate() {
                    budget.charge_metadata(1, 1, std::mem::size_of::<usize>())?;
                    path.try_reserve(1).map_err(|_| o::CursorError {
                        code: "O300",
                        message: "source whole observation path reservation failed".into(),
                    })?;
                    path.push(ordinal);
                    visit(field.as_ref(), path, budget, visitor)?;
                    path.pop();
                }
            }
            Ok(())
        }
        visit(Some(self.kind()), &mut Vec::new(), budget, &mut visitor)
    }
}

impl CpuSymbolicNativeSourceCallValue {
    pub(in crate::check::shared_templates) fn cpu_alpha_semantics(
        &self,
        types: &CpuOriginalJointTypes,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        self.metadata()
            .cpu_alpha_with_native_transport(self.kind(), types, io)
    }
}
