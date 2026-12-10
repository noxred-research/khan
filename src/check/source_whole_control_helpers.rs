//! Native source control helpers using canonical recorded operations.
use super::*;

impl Lower<'_> {
    pub(in crate::check::shared_templates) fn cpu_whole_move_control_value(
        &mut self,
        world: &mut World,
        mut value: Value,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        let Data::Control(control) = &value.data else {
            return Err(error("whole control move received a data Value", span));
        };
        let input = control
            .identity
            .ok_or_else(|| error("control has no bound affine identity", span))?;
        let (site, permit) = self.cpu_whole_control_source(world, span)?;
        let kind = o::CpuSymbolicSemanticEventKind::Move;
        let job = self.cpu_whole_authenticated_job(world, &site, permit.as_deref(), &kind, span)?;
        let operation = control::ControlTransition::Move { input };
        let before = self.cpu_begin_source_control_transition(
            world,
            job,
            &site,
            permit.as_deref(),
            &kind,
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
        let control::ControlTransitionResult::Identity(output) = receipt.result() else {
            return Err(error(
                "actual control move returned a nonidentity result",
                span,
            ));
        };
        world.cpu.control_roles.remove(&input);
        world.cpu.record_control_role(*output);
        let Data::Control(control) = &mut value.data else {
            return Err(error(
                "whole control move lost its original packet metadata",
                span,
            ));
        };
        control.identity = Some(*output);
        value.named = false;
        self.cpu_commit_source_control_transition(world, before, receipt, &[&value], span)?;
        Ok(value)
    }

    pub(in crate::check::shared_templates) fn cpu_whole_borrow_control_value(
        &mut self,
        world: &mut World,
        source: &Value,
        kind: LoanKind,
        region: Region,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        let Data::Control(control) = &source.data else {
            return Err(error("whole control borrow received a data Value", span));
        };
        let input = control
            .identity
            .ok_or_else(|| error("control has no bound affine identity", span))?;
        let mode = if kind == LoanKind::Exclusive {
            ParameterMode::InOut
        } else {
            ParameterMode::In
        };
        let (site, permit) = self.cpu_whole_control_source(world, span)?;
        let semantic = o::CpuSymbolicSemanticEventKind::Borrow {
            mode: if kind == LoanKind::Exclusive {
                InputKind::Exclusive
            } else {
                InputKind::Shared
            },
            region,
        };
        let job =
            self.cpu_whole_authenticated_job(world, &site, permit.as_deref(), &semantic, span)?;
        let operation = control::ControlTransition::Borrow { input, mode };
        let before = self.cpu_begin_source_control_transition(
            world,
            job,
            &site,
            permit.as_deref(),
            &semantic,
            &operation,
            &[source],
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
        let control::ControlTransitionResult::Identity(output) = receipt.result() else {
            return Err(error(
                "actual control borrow returned a nonidentity result",
                span,
            ));
        };
        world.cpu.record_control_role(*output);
        let mut control = control.clone();
        control.identity = Some(*output);
        let value = Value {
            ty: source.ty,
            original_type: source.original_type.clone(),
            data: Data::Control(control),
            aggregate_root: None,
            bottom_metadata: source.bottom_metadata.clone(),
            bottom_aggregate_root: source.bottom_aggregate_root,
            named: false,
            scalar: source.scalar,
            root: source.root,
            selection: source.selection.clone(),
        };
        self.cpu_commit_source_control_transition(world, before, receipt, &[source, &value], span)?;
        Ok(value)
    }

    pub(in crate::check::shared_templates) fn cpu_whole_read_control_value(
        &mut self,
        world: &mut World,
        value: &Value,
        kind: AccessKind,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let Data::Control(control) = &value.data else {
            return Err(error("whole control access received a data Value", span));
        };
        let input = control
            .identity
            .ok_or_else(|| error("control has no bound affine identity", span))?;
        let (site, permit) = self.cpu_whole_control_source(world, span)?;
        let semantic = o::CpuSymbolicSemanticEventKind::Access(kind);
        let job =
            self.cpu_whole_authenticated_job(world, &site, permit.as_deref(), &semantic, span)?;
        let operation = control::ControlTransition::Access {
            input,
            exclusive: kind == AccessKind::Write,
        };
        let before = self.cpu_begin_source_control_transition(
            world,
            job,
            &site,
            permit.as_deref(),
            &semantic,
            &operation,
            &[value],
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
        if !matches!(receipt.result(), control::ControlTransitionResult::Unit) {
            return Err(error("actual control access returned a resource", span));
        }
        self.cpu_commit_source_control_transition(world, before, receipt, &[value], span)?;
        Ok(())
    }

    pub(in crate::check::shared_templates) fn cpu_whole_retire_control_value(
        &mut self,
        world: &mut World,
        value: &Value,
        conditional: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let Data::Control(control) = &value.data else {
            return Err(error(
                "whole control retirement received a data Value",
                span,
            ));
        };
        let identity = control
            .identity
            .ok_or_else(|| error("CPU cleanup lacks its affine control identity", span))?;
        if conditional && !world.cpu.is_live(identity) {
            return Ok(());
        }
        let (site, permit) = self.cpu_whole_control_source(world, span)?;
        let semantic = self.cpu_whole_active_source(world, span)?.1.clone();
        let job =
            self.cpu_whole_authenticated_job(world, &site, permit.as_deref(), &semantic, span)?;
        let operation = control::ControlTransition::Discard { input: identity };
        // Capture the whole packet and pending-job roles BEFORE descendant cleanup.
        let before = self.cpu_begin_source_control_transition(
            world,
            job,
            &site,
            permit.as_deref(),
            &semantic,
            &operation,
            &[value],
            span,
        )?;
        let entry = world.cpu.entry(identity, span)?.clone();
        if entry.mode == ParameterMode::Take {
            let head = self
                .solver
                .control_parts(entry.sort, span)?
                .ok_or_else(|| error("CPU cleanup lost its normalized control constructor", span))?
                .0;
            match (&entry.packet, head) {
                (ControlPacket::Task(pack), SymbolicControlHead::TaskSpawn { .. })
                    if entry
                        .alternative
                        .is_some_and(|alternative| alternative != 0) =>
                {
                    self.cpu_retire_captures(world, pack, span)?;
                }
                (ControlPacket::Task(pack), SymbolicControlHead::TaskOutcome { .. }) => {
                    self.cpu_retire_captures(world, pack, span)?;
                    if let Some(pending) = control.pending {
                        world.cpu.remove_pending(&pending, span)?;
                    }
                }
                (ControlPacket::Send { .. }, SymbolicControlHead::ChannelSend)
                | (ControlPacket::Receive { .. }, SymbolicControlHead::ChannelReceive) => {
                    if let Some(message) = control
                        .pending
                        .and_then(|pending| world.cpu.messages.remove(&pending))
                    {
                        self.retire(world, &message, false, span)?;
                    }
                }
                (
                    ControlPacket::Task(_),
                    SymbolicControlHead::Task { .. } | SymbolicControlHead::TaskSpawn { .. },
                )
                | (
                    ControlPacket::Endpoint { .. },
                    SymbolicControlHead::Sender | SymbolicControlHead::Receiver,
                )
                | (ControlPacket::Error, SymbolicControlHead::TaskError) => {}
                _ => {
                    return Err(error(
                        "CPU cleanup packet differs from its exact control constructor",
                        span,
                    ));
                }
            }
            self.cpu_retire_inherited_data(world, &entry, span)?;
        }
        let receipt = world.cpu.execute_source_recorded(
            operation,
            &mut SourceControlSemantics {
                source: self.source,
                solver: &mut self.solver,
            },
            span,
        )?;
        if !matches!(receipt.result(), control::ControlTransitionResult::Unit) {
            return Err(error("actual control discard returned a resource", span));
        }
        self.cpu_commit_source_control_transition(world, before, receipt, &[], span)?;
        Ok(())
    }
}

impl Lower<'_> {
    pub(in crate::check::shared_templates) fn cpu_whole_enter_control_scope(
        &mut self,
        world: &mut World,
        entry: &CpuSymbolicSourceEntrySite,
        region: Region,
        parent: Region,
        span: Span,
    ) -> Result<ControlScope, Diagnostic> {
        let site = o::CpuSymbolicSourceSite::Entry(entry.clone());
        let kind = o::CpuSymbolicSemanticEventKind::EnterRegion { region };
        let job = self.cpu_whole_authenticated_job(world, &site, None, &kind, span)?;
        let operation = control::ControlTransition::ScopeEnter;
        let before = self.cpu_begin_source_control_transition(
            world,
            job,
            &site,
            None,
            &kind,
            &operation,
            &[],
            span,
        )?;
        let work = world
            .cpu
            .source_state_count()
            .checked_add(1)
            .ok_or_else(|| error("source ScopeEnter census overflow", span))?;
        self.budget
            .charge_metadata(
                work,
                1,
                std::mem::size_of::<(ControlScope, (Region, Region))>(),
            )
            .map_err(|cause| cursor_error(cause, span))?;
        let receipt = world.cpu.execute_source_scope_enter_recorded(
            &mut SourceControlSemantics {
                source: self.source,
                solver: &mut self.solver,
            },
            region,
            parent,
            span,
        )?;
        let control::ControlTransitionResult::Scope(scope) = *receipt.result() else {
            return Err(error(
                "source ScopeEnter returned no actual lexical scope",
                span,
            ));
        };
        let executed =
            self.cpu_commit_source_control_transition(world, before, receipt, &[], span)?;
        let mut bindings = std::mem::take(&mut world.cpu.scope_regions);
        let result =
            bindings.record_scope_entered(world, executed.source_shared(), &mut self.budget, span);
        world.cpu.scope_regions = bindings;
        result?;
        Ok(scope)
    }
}
