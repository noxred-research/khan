//! Transient native completion arguments, never a frozen packet or execution proof.
use super::*;

pub(super) enum CpuSourceTaskCompletion {
    Completed {
        results: Vec<Value>,
        controls: Vec<(usize, ControlIdentity)>,
    },
    Retired,
    Existing,
}

pub(super) struct CpuSourceInheritedCaptureFrame {
    pub(super) worker: UniversalWorker,
    pub(super) values: Vec<Value>,
}

impl Lower<'_> {
    pub(super) fn cpu_install_task_completion(
        &mut self,
        world: &mut World,
        owner: control::InputCaptureOwner,
        completion: CpuSourceTaskCompletion,
        operands: &[&Value],
        span: Span,
    ) -> Result<(), Diagnostic> {
        let (results, controls, retire) = match completion {
            CpuSourceTaskCompletion::Completed { results, controls } => (results, controls, false),
            CpuSourceTaskCompletion::Retired => (Vec::new(), Vec::new(), true),
            CpuSourceTaskCompletion::Existing => return Ok(()),
        };
        let mut expected_results = Vec::new();
        self.reserve_nodes(&mut expected_results, results.len(), results.len(), span)?;
        for result in &results {
            expected_results.push(self.clone_value(result, span)?);
        }
        self.budget
            .charge_metadata(
                controls.len(),
                controls.len(),
                controls
                    .len()
                    .checked_mul(std::mem::size_of::<(usize, ControlIdentity)>())
                    .ok_or_else(|| error("task completion argument metadata overflow", span))?,
            )
            .map_err(|cause| cursor_error(cause, span))?;
        let operation = control::ControlTransition::PrepareTaskPacket {
            owner,
            results: expected_results,
            controls: controls.clone(),
            retire,
        };
        let mut selected = Vec::new();
        self.reserve_nodes(
            &mut selected,
            operands.len().saturating_add(results.len()),
            operands.len().saturating_add(results.len()),
            span,
        )?;
        selected.extend_from_slice(operands);
        selected.extend(results.iter());
        let (site, permit) = self.cpu_whole_control_source(world, span)?;
        let job = self.cpu_whole_locate_job(world, &site, permit.as_deref(), span)?;
        let before = self.cpu_begin_deferred_source_control_transition(
            world,
            job,
            &site,
            permit.as_deref(),
            &operation,
            &selected,
            span,
        )?;
        let prepared = if retire {
            world.cpu.source_prepare_task_retirement(
                &mut SourceControlSemantics {
                    source: self.source,
                    solver: &mut self.solver,
                },
                owner,
                &mut self.budget,
                span,
            )?
        } else {
            world.cpu.source_prepare_task_completion(
                &mut SourceControlSemantics {
                    source: self.source,
                    solver: &mut self.solver,
                },
                owner,
                results,
                controls,
                &mut self.budget,
                span,
            )?
        };
        let (prepared, _) =
            self.cpu_commit_prepared_source_control_transition(world, before, prepared, &[], span)?;
        let operation = control::ControlTransition::InstallTaskPacket { owner };
        let before = self.cpu_begin_deferred_source_control_transition(
            world,
            job,
            &site,
            permit.as_deref(),
            &operation,
            operands,
            span,
        )?;
        let installed = world
            .cpu
            .source_install_task_packet(prepared, &mut self.budget, span)?;
        self.cpu_commit_deferred_source_control_transition(world, before, installed, &[], span)?;
        Ok(())
    }

    pub(super) fn cpu_join_task_recorded(
        &mut self,
        world: &mut World,
        identity: ControlIdentity,
        operand: &Value,
        span: Span,
    ) -> Result<ControlIdentity, Diagnostic> {
        let operation = control::ControlTransition::Join { input: identity };
        let (site, permit) = self.cpu_whole_control_source(world, span)?;
        let job = self.cpu_whole_locate_job(world, &site, permit.as_deref(), span)?;
        let before = self.cpu_begin_deferred_source_control_transition(
            world,
            job,
            &site,
            permit.as_deref(),
            &operation,
            &[operand],
            span,
        )?;
        let receipt = world.cpu.execute_source_recorded(
            operation,
            &mut SourceControlSemantics {
                source: self.source,
                solver: &mut self.solver,
            },
            span,
        )?;
        let control::ControlTransitionResult::Identity(output) = *receipt.result() else {
            return Err(error(
                "task Join did not issue its actual outcome identity",
                span,
            ));
        };
        world.cpu.control_roles.remove(&identity);
        world.cpu.record_control_role(output);
        let result = self.cpu_value(world, output, None, span)?;
        self.cpu_commit_deferred_source_control_transition(
            world,
            before,
            receipt,
            &[&result],
            span,
        )?;
        Ok(output)
    }

    pub(super) fn cpu_retain_joined_task_recorded(
        &mut self,
        world: &mut World,
        job: ControlIdentity,
        scope: ControlScope,
        output: ControlIdentity,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let operation = control::ControlTransition::RetainJoinedTaskPacket {
            job,
            scope,
            joined_output: output,
        };
        let value = self.cpu_value(world, output, Some(job), span)?;
        let (site, permit) = self.cpu_whole_control_source(world, span)?;
        let actual_job = self.cpu_whole_locate_job(world, &site, permit.as_deref(), span)?;
        let before = self.cpu_begin_deferred_source_control_transition(
            world,
            actual_job,
            &site,
            permit.as_deref(),
            &operation,
            &[&value],
            span,
        )?;
        let receipt = world.cpu.source_retain_joined_task_packet(
            job,
            scope,
            output,
            &mut self.budget,
            span,
        )?;
        self.cpu_commit_deferred_source_control_transition(
            world,
            before,
            receipt,
            &[&value],
            span,
        )?;
        Ok(())
    }
}

impl Lower<'_> {
    pub(super) fn cpu_refine_task_recorded(
        &mut self,
        world: &mut World,
        identity: ControlIdentity,
        alternative: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let value = self.cpu_value(world, identity, None, span)?;
        let operation = control::ControlTransition::Refine {
            input: identity,
            alternative: Some(alternative),
        };
        let (site, permit) = self.cpu_whole_control_source(world, span)?;
        let job = self.cpu_whole_locate_job(world, &site, permit.as_deref(), span)?;
        let before = self.cpu_begin_deferred_source_control_transition(
            world,
            job,
            &site,
            permit.as_deref(),
            &operation,
            &[&value],
            span,
        )?;
        let receipt = world.cpu.execute_source_recorded(
            operation,
            &mut SourceControlSemantics {
                source: self.source,
                solver: &mut self.solver,
            },
            span,
        )?;
        let result = self.cpu_value(world, identity, None, span)?;
        self.cpu_commit_deferred_source_control_transition(
            world,
            before,
            receipt,
            &[&result],
            span,
        )?;
        Ok(())
    }
}

impl Lower<'_> {
    pub(super) fn cpu_import_original_task_captures_recorded(
        &mut self,
        world: &mut World,
        owner: control::InputCaptureOwner,
        operands: &[&Value],
        span: Span,
    ) -> Result<Vec<JointControlResult>, Diagnostic> {
        let (site, permit) = self.cpu_whole_control_source(world, span)?;
        let job = self.cpu_whole_locate_job(world, &site, permit.as_deref(), span)?;
        let before = self.cpu_begin_source_capture_import(
            world,
            job,
            &site,
            permit.as_deref(),
            owner,
            operands,
            span,
        )?;
        let receipt = world.cpu.source_take_original_captures_recorded(
            &mut SourceControlSemantics {
                source: self.source,
                solver: &mut self.solver,
            },
            owner,
            &mut self.budget,
            span,
        )?;
        // The canonical custody facade prepaid the entire returned result/path inventory.
        // This clones semantic results only; the actual causal receipt is consumed below.
        let results = receipt.results().to_vec();
        self.cpu_commit_source_capture_import(world, before, receipt, &[], span)?;
        Ok(results)
    }
}

impl Lower<'_> {
    pub(super) fn cpu_complete_retained_inherited_frame(
        &mut self,
        mut world: World,
        scope: ControlScope,
        frame: CpuSourceInheritedCaptureFrame,
        span: Span,
    ) -> Result<Vec<(World, CpuSourceTaskCompletion)>, Diagnostic> {
        let CpuSourceInheritedCaptureFrame { worker, values } = frame;
        if values.len() != worker.inputs.len() {
            return Err(error(
                "retained inherited frame omits an ordered actual capture",
                span,
            ));
        }
        let prefix = world.stack.len();
        world.stack.extend(values);
        let source = self.source;
        let name = match &source.declarations[worker.declaration] {
            Declaration::Function(function) => &function.name,
            Declaration::GenericWord(word) => &word.name,
        };
        let signature = CallSignature {
            declaration: worker.declaration,
            parameters: worker.parameters.clone(),
            inputs: worker.inputs.clone(),
            outputs: worker.outputs.clone(),
            modes: worker.modes.clone(),
            relations: worker.relations.clone(),
        };
        let destination = world
            .cpu
            .regions
            .get(&scope)
            .map(|(_, parent)| *parent)
            .ok_or_else(|| {
                error(
                    "retained inherited worker lost its exact enclosing source Region",
                    span,
                )
            })?;
        let previous_region = self.region;
        let previous_boundary = self.cpu_worker_boundary;
        self.region = destination;
        self.cpu_worker_boundary = true;
        world.cpu_call_exit = None;
        let completed = self.call_resolved(world, name, signature, span);
        self.cpu_worker_boundary = previous_boundary;
        self.region = previous_region;
        let mut results = Vec::new();
        for mut world in completed? {
            let child = world.cpu_call_exit.as_ref().ok_or_else(|| {
                error(
                    "retained inherited completion lacks its selected whole source row receipt",
                    span,
                )
            })?;
            if child.kind.is_some() {
                results.push((world, CpuSourceTaskCompletion::Retired));
                continue;
            }
            if world.stack.len()
                != prefix
                    .checked_add(worker.outputs.len())
                    .ok_or_else(|| error("retained inherited worker result count overflow", span))?
            {
                return Err(error(
                    "retained inherited completion omits its complete actual result row",
                    span,
                ));
            }
            let values = world.stack.split_off(prefix);
            for value in &values {
                self.cpu_record_value_retirements(&mut world, value, span)?;
            }
            let controls = self.cpu_store_completed_controls(&mut world, &values, span)?;
            results.push((
                world,
                CpuSourceTaskCompletion::Completed {
                    results: values,
                    controls,
                },
            ));
        }
        Ok(results)
    }
}

impl Lower<'_> {
    pub(super) fn cpu_unpack_task_recorded(
        &mut self,
        world: &mut World,
        identity: ControlIdentity,
        alternative: usize,
        operand: &Value,
        pending: Option<ControlIdentity>,
        span: Span,
    ) -> Result<SourceRecordedControlReceipt, Diagnostic> {
        let operation = control::ControlTransition::Unpack {
            input: identity,
            alternative,
        };
        let (site, permit) = self.cpu_whole_control_source(world, span)?;
        let job = self.cpu_whole_locate_job(world, &site, permit.as_deref(), span)?;
        let before = self.cpu_begin_deferred_source_control_transition(
            world,
            job,
            &site,
            permit.as_deref(),
            &operation,
            &[operand],
            span,
        )?;
        let receipt = world.cpu.execute_source_recorded(
            operation,
            &mut SourceControlSemantics {
                source: self.source,
                solver: &mut self.solver,
            },
            span,
        )?;
        let control::ControlTransitionResult::Unpacked(outputs) = receipt.result() else {
            return Err(error(
                "actual Unpack lost its ordered whole-packet results",
                span,
            ));
        };
        world.cpu.control_roles.remove(&identity);
        let mut controls = Vec::new();
        self.reserve_nodes(&mut controls, outputs.len(), outputs.len(), span)?;
        for output in outputs {
            if let JointControlResult::Control { identity, .. } = output {
                world.cpu.record_control_role(*identity);
                controls.push(self.cpu_value(world, *identity, pending, span)?);
            }
        }
        let mut results = Vec::new();
        self.reserve_nodes(&mut results, controls.len(), controls.len(), span)?;
        results.extend(controls.iter());
        self.cpu_commit_deferred_source_control_transition(
            world,
            before,
            receipt.clone(),
            &results,
            span,
        )?;
        Ok(receipt)
    }
}
