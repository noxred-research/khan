//! Logical shape/work admission of an immutable checked source and its metadata.
//! This does not recheck language semantics or measure physical LLVM allocations.
use crate::{CheckedProgram, Diagnostic, Span, ast::NodeKind};

const MAX_FUNCTIONS: usize = 128;
const MAX_SOURCE_NODES: usize = 32_768;
const MAX_NESTING: usize = 256;
const MAX_BYTES: usize = 1_048_576;
const MAX_WORK: usize = 262_144;

#[derive(Default)]
struct Budget {
    bytes: usize,
    work: usize,
    nodes: usize,
    call_sites: usize,
    routes: usize,
}
fn failure(message: &'static str, span: Span) -> Diagnostic {
    Diagnostic::new("J002", message, span)
}
fn bounded(count: usize, maximum: usize, span: Span) -> Result<(), Diagnostic> {
    if count > maximum {
        Err(failure(
            "checked JIT metadata collection allowance exhausted",
            span,
        ))
    } else {
        Ok(())
    }
}
impl Budget {
    fn charge(&mut self, bytes: usize, work: usize, span: Span) -> Result<(), Diagnostic> {
        if bytes > MAX_BYTES.saturating_sub(self.bytes) || work > MAX_WORK.saturating_sub(self.work)
        {
            return Err(failure(
                "checked JIT metadata byte/work allowance exhausted",
                span,
            ));
        }
        self.bytes += bytes;
        self.work += work;
        Ok(())
    }
    // Eight-byte logical record cells include empty records in the quota. These
    // are admission units, not estimates of allocator overhead or resident memory.
    fn records(&mut self, count: usize, span: Span) -> Result<(), Diagnostic> {
        let bytes = count
            .checked_mul(8)
            .ok_or_else(|| failure("checked JIT metadata record allowance exhausted", span))?;
        self.charge(bytes, count, span)
    }
    fn name(&mut self, name: &str, maximum: usize, span: Span) -> Result<(), Diagnostic> {
        bounded(name.len(), maximum, span)?;
        self.charge(name.len(), 1, span)
    }
    fn span(&mut self, span: Span) -> Result<(), Diagnostic> {
        if span.start > u32::MAX as usize || span.end > u32::MAX as usize {
            return Err(failure("checked JIT source span allowance exhausted", span));
        }
        self.records(1, span)
    }
    fn interface(
        &mut self,
        inputs: usize,
        outputs: usize,
        modes: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let count = inputs
            .checked_add(outputs)
            .ok_or_else(|| failure("checked JIT signature allowance exhausted", span))?;
        bounded(count, 32, span)?;
        bounded(modes, 32, span)?;
        self.records(count + modes, span)
    }
    fn source_block(&mut self, block: &[crate::ast::Node], span: Span) -> Result<(), Diagnostic> {
        if block.len() > MAX_SOURCE_NODES.saturating_sub(self.nodes) {
            return Err(failure("checked JIT source node allowance exhausted", span));
        }
        self.nodes += block.len();
        self.records(block.len(), span)
    }
}

fn source_child<'a>(
    budget: &mut Budget,
    pending: &mut Vec<(std::slice::Iter<'a, crate::ast::Node>, usize)>,
    child: &'a crate::ast::Block,
    depth: usize,
    span: Span,
) -> Result<(), Diagnostic> {
    if depth >= MAX_NESTING || pending.len() > 2 * MAX_NESTING {
        return Err(failure(
            "checked JIT source nesting/frontier allowance exhausted",
            span,
        ));
    }
    budget.source_block(child, span)?;
    pending.push((child.iter(), depth + 1));
    Ok(())
}

pub(crate) fn admit(program: &CheckedProgram) -> Result<(), Diagnostic> {
    crate::native::reject_cpu_checked(program)?;
    let shared = program.profile().is_shared();
    if shared && program.source_witness().is_none() {
        return Err(failure(
            "checked sharing requires exact original source provenance",
            Span::default(),
        ));
    }
    if shared
        && program
            .source_witness()
            .is_some_and(|w| w.source_bytes() > MAX_BYTES)
    {
        return Err(failure(
            "checked sharing source witness allowance exhausted",
            Span::default(),
        ));
    }
    if !shared
        && (program.profile().is_data()
            || program
                .program()
                .types
                .types
                .iter()
                .any(|ty| !matches!(ty, crate::type_context::TypeDefinition::Primitive(_))))
    {
        return Err(failure(
            "checked JIT does not yet admit nominal data descriptors",
            Span::default(),
        ));
    }
    let mut budget = Budget::default();
    let functions = &program.program().functions;
    bounded(functions.len(), MAX_FUNCTIONS, Span::default())?;
    budget.records(functions.len(), Span::default())?;
    // Only borrowed slices are queued. Reserve the bounded DFS frontier before
    // visiting source: two branch children can leave at most one pending sibling
    // per nesting level. No source node, name, or checked certificate is cloned.
    let mut pending = Vec::new();
    budget.records(2 * MAX_NESTING + 1, Span::default())?;
    pending
        .try_reserve_exact(2 * MAX_NESTING + 1)
        .map_err(|_| {
            failure(
                "checked JIT metadata traversal allocation failed",
                Span::default(),
            )
        })?;
    for function in functions {
        budget.name(&function.name, 128, function.span)?;
        budget.span(function.span)?;
        budget.interface(
            function.inputs.len(),
            function.outputs.len(),
            function.params.len(),
            function.span,
        )?;
        budget.records(function.input_modes.len(), function.span)?;
        budget.records(function.result_loans.len(), function.span)?;
        for loan in function.result_loans.iter().flatten() {
            budget.records(2, function.span)?;
            let bytes = loan
                .path
                .len()
                .checked_mul(std::mem::size_of::<crate::ast::LoanPathStep>())
                .ok_or_else(|| {
                    failure("checked JIT loan path allowance exhausted", function.span)
                })?;
            budget.charge(bytes, loan.path.len(), function.span)?;
            for step in &loan.path {
                if !shared && !matches!(step, crate::ast::LoanPathStep::RecordField(_)) {
                    return Err(failure(
                        "shared payload returned loan steps are unsupported",
                        function.span,
                    ));
                }
            }
        }
        budget.records(function.params.len(), function.span)?;
        for parameter in &function.params {
            budget.name(&parameter.name, 128, parameter.span)?;
            budget.span(parameter.span)?;
        }
        budget.records(1, function.span)?; // signature origin / optional effect set
        budget.source_block(&function.body, function.span)?;
        pending.push((function.body.iter(), 1usize));
        while let Some((nodes, depth)) = pending.last_mut() {
            let depth = *depth;
            let Some(node) = nodes.next() else {
                pending.pop();
                continue;
            };
            {
                budget.span(node.span)?;
                match &node.kind {
                    NodeKind::Cpu(_) => {
                        return Err(failure(
                            "CPU operations have no admitted checked JIT contract",
                            node.span,
                        ));
                    }
                    NodeKind::SharedOperation { .. } | NodeKind::SharedMatch { .. } if !shared => {
                        return Err(failure(
                            "source sharing requires the checked sharing profile",
                            node.span,
                        ));
                    }
                    NodeKind::VariantMatch { .. }
                    | NodeKind::VariantNew { .. }
                    | NodeKind::VariantTest { .. }
                    | NodeKind::VariantPayload { .. }
                    | NodeKind::FieldAction { .. }
                    | NodeKind::FieldActionExpr { .. }
                    | NodeKind::FieldBorrow { .. }
                    | NodeKind::FieldBorrowExpr { .. }
                    | NodeKind::FieldWith { .. }
                    | NodeKind::FieldWithExpr { .. }
                    | NodeKind::RecordNew(_)
                    | NodeKind::RecordGet { .. }
                    | NodeKind::RecordNewExpr(_)
                    | NodeKind::VariantNewExpr { .. }
                    | NodeKind::VariantMatchExpr { .. }
                    | NodeKind::RecordGetExpr { .. }
                        if !shared =>
                    {
                        return Err(failure(
                            "checked JIT nominal operations require the checked sharing profile",
                            node.span,
                        ));
                    }
                    NodeKind::Word(name) | NodeKind::Let(name) => {
                        budget.name(name, 128, node.span)?;
                    }
                    NodeKind::ForeignCall(_) => {
                        return Err(failure(
                            "checked JIT foreign calls are unsupported",
                            node.span,
                        ));
                    }
                    NodeKind::GenericCall {
                        callee,
                        type_arguments,
                    } => {
                        budget.name(callee, 128, node.span)?;
                        bounded(type_arguments.len(), 8, node.span)?;
                        budget.records(type_arguments.len(), node.span)?;
                    }
                    NodeKind::If {
                        then_body,
                        else_body,
                    }
                    | NodeKind::While {
                        condition: then_body,
                        body: else_body,
                    }
                    | NodeKind::SharedMatch {
                        success_body: then_body,
                        failure_body: else_body,
                        ..
                    } => {
                        for child in [then_body, else_body] {
                            source_child(&mut budget, &mut pending, child, depth, node.span)?;
                        }
                    }
                    NodeKind::VariantMatch { arms, .. }
                    | NodeKind::VariantMatchExpr { arms, .. } => {
                        budget.records(arms.len(), node.span)?;
                        for (_, child) in arms {
                            source_child(&mut budget, &mut pending, child, depth, node.span)?;
                        }
                    }
                    NodeKind::FieldWith { body, .. }
                    | NodeKind::FieldWithExpr { body, .. }
                    | NodeKind::OctetWith { body, .. } => {
                        source_child(&mut budget, &mut pending, body, depth, node.span)?;
                    }
                    NodeKind::OctetLiteral { data, .. } => {
                        budget.charge(data.bytes().len(), 1, node.span)?;
                    }
                    _ => {}
                }
            }
        }
    }
    bounded(program.signatures().len(), MAX_FUNCTIONS, Span::default())?;
    budget.records(program.signatures().len(), Span::default())?;
    for (name, signature) in program.signatures() {
        budget.name(name, 128, Span::default())?;
        budget.interface(
            signature.inputs.len(),
            signature.outputs.len(),
            signature.modes.len(),
            Span::default(),
        )?;
    }
    let kir = program.typed_ir.program();
    bounded(kir.source_interfaces.len(), MAX_FUNCTIONS, Span::default())?;
    budget.records(kir.source_interfaces.len(), Span::default())?;
    for name in kir.source_interfaces.keys() {
        budget.name(name, 128, Span::default())?;
        budget.records(1, Span::default())?;
    }
    for function in &kir.functions {
        bounded(function.source_names.len(), 256, Span::default())?;
        budget.records(function.source_names.len(), Span::default())?;
        for names in function.source_names.values() {
            bounded(names.len(), 32, Span::default())?;
            budget.records(names.len(), Span::default())?;
            for name in names {
                budget.name(name, 128, Span::default())?;
            }
        }
    }
    let resources = program.resource_ir().functions();
    bounded(resources.len(), MAX_FUNCTIONS, Span::default())?;
    budget.records(resources.len(), Span::default())?;
    for (name, function) in resources {
        budget.name(name, 128, Span::default())?;
        budget.records(function.places().len(), Span::default())?;
        budget.records(function.locations().len(), Span::default())?;
        for span in function.locations().values() {
            budget.span(*span)?;
        }
        let certificate = function.certificate();
        if !shared && !certificate.source_inputs().is_empty() {
            return Err(failure(
                "source-bound affine inputs have no admitted checked JIT metadata contract",
                Span::default(),
            ));
        }
        if !shared && !certificate.product_inputs().is_empty() {
            return Err(failure(
                "guarded product inputs have no admitted checked JIT metadata contract",
                Span::default(),
            ));
        }
        budget.records(certificate.source_inputs().len(), Span::default())?;
        budget.records(certificate.product_inputs().len(), Span::default())?;
        budget.records(certificate.inputs().len(), Span::default())?;
        budget.records(certificate.exit_summaries().len(), Span::default())?;
        budget.records(certificate.program().blocks.len(), Span::default())?;
        for block in &certificate.program().blocks {
            budget.records(block.operations.len() + 1, Span::default())?;
            for operation in &block.operations {
                match operation {
                    crate::ownership::Op::SourceCpu { .. } => {
                        return Err(failure(
                            "CPU source markers have no admitted checked JIT contract",
                            Span::default(),
                        ));
                    }
                    crate::ownership::Op::SourceBindErrorEdges { .. } => {
                        return Err(failure(
                            "CPU source error-edge bindings have no admitted checked JIT contract",
                            Span::default(),
                        ));
                    }
                    crate::ownership::Op::SourceOctetConvert { .. }
                    | crate::ownership::Op::ReturnSourceOwnedResults { .. }
                    | crate::ownership::Op::ReturnSourceBorrowedResults { .. }
                    | crate::ownership::Op::SharedPayloadBorrow { .. }
                    | crate::ownership::Op::SourceAffineCall { .. }
                    | crate::ownership::Op::PackProducts { .. }
                    | crate::ownership::Op::SharedNew { .. }
                    | crate::ownership::Op::SharedUpgrade { .. }
                    | crate::ownership::Op::SharedUnwrap { .. }
                        if !shared =>
                    {
                        return Err(failure(
                            "source-bound affine ownership requires the checked sharing profile",
                            Span::default(),
                        ));
                    }
                    crate::ownership::Op::CallBoundary {
                        callee,
                        takes,
                        results,
                    } => {
                        budget.name(callee, 128, Span::default())?;
                        budget.records(takes.len(), Span::default())?;
                        budget.records(results.len(), Span::default())?;
                    }
                    crate::ownership::Op::Submit { reads, writes, .. }
                    | crate::ownership::Op::Spawn { reads, writes, .. } => {
                        budget.records(reads.len(), Span::default())?;
                        budget.records(writes.len(), Span::default())?;
                    }
                    _ => {} // remaining ownership records contain no dynamic fields
                }
            }
        }
    }
    if let Some(effects) = program.effects() {
        bounded(effects.functions.len(), MAX_FUNCTIONS, Span::default())?;
        budget.records(effects.functions.len(), Span::default())?;
        budget.records(1, Span::default())?; // retained analysis-step counter
        for name in effects.functions.keys() {
            budget.name(name, 128, Span::default())?;
            budget.records(3, Span::default())?; // body, interface, optional declaration
        }
    }
    if let Some(provenance) = program.generics() {
        budget.name(provenance.source_sha256(), 128, Span::default())?;
        budget.records(5, Span::default())?; // profile and four retained usage counters
        bounded(provenance.templates().len(), 128, Span::default())?;
        budget.records(provenance.templates().len(), Span::default())?;
        for template in provenance.templates() {
            budget.name(template.name(), 128, template.span())?;
            budget.span(template.span())?;
            bounded(template.parameters().len(), 8, template.span())?;
            budget.records(template.parameters().len() + 1, template.span())?;
            for (name, _) in template.parameters() {
                budget.name(name, 128, template.span())?;
                budget.records(1, template.span())?;
            }
        }
        bounded(provenance.instances().len(), 128, Span::default())?;
        budget.records(provenance.instances().len(), Span::default())?;
        for instance in provenance.instances() {
            budget.name(instance.symbol(), 128, instance.template_span())?;
            budget.span(instance.template_span())?;
            bounded(instance.type_arguments().len(), 8, instance.template_span())?;
            budget.records(
                instance.type_arguments().len() + 1,
                instance.template_span(),
            )?;
            if instance.call_sites().len() > 32_768usize.saturating_sub(budget.call_sites) {
                return Err(failure(
                    "checked JIT generic call-site allowance exhausted",
                    instance.template_span(),
                ));
            }
            budget.call_sites += instance.call_sites().len();
            budget.records(instance.call_sites().len(), instance.template_span())?;
            for site in instance.call_sites() {
                budget.span(site.span())?;
                budget.records(1, site.span())?; // caller discriminant / declaration or instance index
            }
        }
        let identity = provenance.source_identity();
        budget.name(identity.semantic_sha256(), 128, Span::default())?;
        budget.records(1, Span::default())?;
        if let Some(root) = identity.root_id() {
            budget.name(root, 512, Span::default())?;
        }
        bounded(identity.units().len(), 64, Span::default())?;
        budget.records(identity.units().len(), Span::default())?;
        for unit in identity.units() {
            let span = unit.virtual_span();
            budget.span(span)?;
            budget.name(unit.id(), 512, span)?;
            budget.name(unit.name(), 512, span)?;
            budget.name(unit.source_sha256(), 128, span)?;
            if unit.routes().len() > 4096usize.saturating_sub(budget.routes) {
                return Err(failure(
                    "checked JIT module route allowance exhausted",
                    span,
                ));
            }
            budget.routes += unit.routes().len();
            budget.records(unit.routes().len(), span)?;
            for (route, target) in unit.routes() {
                budget.name(route, 512, span)?;
                budget.name(target, 512, span)?;
            }
        }
        bounded(identity.declarations().len(), 4096, Span::default())?;
        budget.records(identity.declarations().len(), Span::default())?;
        for declaration in identity.declarations() {
            budget.span(declaration.local_span())?;
            budget.span(declaration.virtual_span())?;
            budget.name(declaration.resolved_name(), 128, declaration.virtual_span())?;
            budget.name(declaration.original_name(), 128, declaration.virtual_span())?;
            budget.name(declaration.source_id(), 512, declaration.virtual_span())?;
            budget.records(1, declaration.virtual_span())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Limits, check::LanguageProfile};

    #[test]
    fn original_flat_source_is_bounded_even_when_dup_drop_adds_no_kir() {
        let limits = Limits {
            max_steps: 4_000_000,
            max_tokens: 200_000,
            ..Limits::default()
        };
        let source = format!("fn main()->i64{{1 {}}}", "dup drop ".repeat(16_384));
        let checked = crate::compile_with_limits(&source, &limits).unwrap();
        assert!(
            checked.typed_ir.program().functions[0].blocks[0]
                .instructions
                .len()
                < 10
        );
        let diagnostic = admit(&checked).unwrap_err();
        assert_eq!(diagnostic.code, "J002");
        assert!(diagnostic.message.contains("source node"));
        let smaller = crate::compile("fn main()->i64{1 dup drop}").unwrap();
        admit(&smaller).unwrap();
    }

    #[test]
    fn unused_template_metadata_is_admitted_without_becoming_a_physical_function() {
        let long_name = "x".repeat(129);
        let source = format!(
            "word {long_name} generic [T] where [T Copy] [T -- T] effects []{{}} fn main() effects []{{}}"
        );
        let checked = crate::compile_with_profile(
            &source,
            &Limits::default(),
            LanguageProfile::AnnotatedGenericsExperiment0,
        )
        .unwrap();
        assert_eq!(checked.program().functions.len(), 1);
        assert_eq!(checked.generics().unwrap().templates().len(), 1);
        assert_eq!(admit(&checked).unwrap_err().code, "J002");
        let smaller = source.replace(&long_name, "identity");
        let checked = crate::compile_with_profile(
            &smaller,
            &Limits::default(),
            LanguageProfile::AnnotatedGenericsExperiment0,
        )
        .unwrap();
        admit(&checked).unwrap();
    }

    #[test]
    fn unused_template_count_is_bounded_separately_from_physical_functions() {
        let mut source = String::new();
        for index in 0..129 {
            source.push_str(&format!(
                "word identity{index} generic [T] where [T Copy] [T -- T] effects []{{}} "
            ));
        }
        source.push_str("fn main() effects []{}");
        let checked = crate::compile_with_profile(
            &source,
            &Limits::default(),
            LanguageProfile::AnnotatedGenericsExperiment0,
        )
        .unwrap();
        assert_eq!(checked.program().functions.len(), 1);
        assert_eq!(admit(&checked).unwrap_err().code, "J002");
    }

    #[test]
    fn source_name_bytes_are_bounded_before_cloning_despite_tiny_physical_ir() {
        let name = "argument".repeat(16);
        let limits = Limits {
            max_source_bytes: 4_000_000,
            max_tokens: 200_000,
            max_steps: 4_000_000,
            ..Limits::default()
        };
        let source = format!(
            "fn main({name} i64)->i64{{{}42}}",
            format!("{name} drop ").repeat(10_000)
        );
        let checked = crate::compile_with_limits(&source, &limits).unwrap();
        assert!(checked.program().functions[0].body.len() < MAX_SOURCE_NODES);
        assert!(
            checked.typed_ir.program().functions[0].blocks[0]
                .instructions
                .len()
                < 10
        );
        let diagnostic = admit(&checked).unwrap_err();
        assert!(diagnostic.message.contains("byte/work"));
        let smaller = crate::compile(&format!("fn main({name} i64)->i64{{{name}}}")).unwrap();
        admit(&smaller).unwrap();
    }

    #[test]
    fn many_sibling_control_blocks_do_not_consume_nesting_frontier() {
        let source = format!("fn main(){{{}}}", "true if{}else{} ".repeat(600));
        let checked = crate::compile(&source).unwrap();
        admit(&checked).unwrap();
    }

    #[test]
    fn actual_combined_signature_boundary_is_checked() {
        for (inputs, accepted) in [(31, true), (32, false)] {
            let params = (0..inputs)
                .map(|index| format!("p{index} i64"))
                .collect::<Vec<_>>()
                .join(",");
            let checked = crate::compile(&format!("fn main({params})->i64{{42}}")).unwrap();
            assert_eq!(admit(&checked).is_ok(), accepted);
        }
    }

    #[test]
    fn actual_generic_instances_call_sites_and_effects_are_admitted() {
        let source = format!(
            "word id generic [T] where [T Copy] [T -- T] effects []{{}} fn main() effects []{{{}}}",
            "1 generic.call id [i64] drop ".repeat(100)
        );
        let checked = crate::compile_with_profile(
            &source,
            &Limits::default(),
            LanguageProfile::AnnotatedGenericsExperiment0,
        )
        .unwrap();
        let provenance = checked.generics().unwrap();
        assert_eq!(provenance.instances().len(), 1);
        assert_eq!(provenance.instances()[0].call_sites().len(), 100);
        assert!(!checked.effects().unwrap().functions.is_empty());
        admit(&checked).unwrap();
    }

    #[test]
    fn certified_resource_calls_and_original_trap_metadata_remain_admitted() {
        let checked = crate::compile_with_profile(
            "fn read(in b Buffer<i64>)->i64 effects [trap]{b 0 buffer.get} fn main() effects [allocation trap host-io]{1 buffer.new let b b read println b buffer.drop trap}",
            &Limits::default(),
            LanguageProfile::RowEffectsExperiment0,
        ).unwrap();
        assert!(
            !checked.resource_ir().functions()["main"]
                .locations()
                .is_empty()
        );
        admit(&checked).unwrap();
    }
}
