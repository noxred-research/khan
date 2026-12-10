//! Authenticated immutable code for fresh, output-only reference ROOT invocations.
//!
//! This image does not transport evaluator values or ownership certificates. It is
//! not source CPU-profile admission, a task packet, or a native source data heap.
use crate::check::{CheckedProgram, LanguageProfile, Signature};
use crate::cpu_domain::SourceSite;
use crate::eval::{self, ReferenceFacts, ReferenceOutput, RunLimits};
use crate::source::{Diagnostic, Span};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Cheaply cloned, immutable checked execution facts with one bound entry.
///
/// Only original-source compilation can mint an image. The consumed checked
/// program's confined resource certificates retire on the exporting thread;
/// execution borrows its original AST, typed KIR and type arena without forging
/// another checked program. Each invocation owns fresh local runtime state and
/// disposes all entry results on that invocation's thread.
#[derive(Clone, Debug)]
pub struct ReferenceImage {
    code: Arc<ReferenceCode>,
}

#[derive(Debug)]
struct ReferenceCode {
    program: Arc<crate::ast::Program>,
    signatures: BTreeMap<String, Signature>,
    typed_program: crate::kir::Program,
    context: crate::type_context::TypeContext,
    join_transfers: crate::kir::JoinTransferMasks,
    field_actions: crate::kir::FieldActionAuthorities,
    profile: LanguageProfile,
    source: Arc<crate::source_witness::SourceWitness>,
    // Retain complete checked provenance, including generic templates, routes,
    // constructor identities and source/module/export facts not used per step.
    _effects: Option<crate::effects::EffectReport>,
    _generic_provenance: Option<crate::generics::GenericProvenance>,
    _module_origin: bool,
    shared_schemas: eval::shared::SharedSchemaCache,
    entry: String,
    entry_span: Span,
    units: Vec<UnitSite>,
}

#[derive(Debug)]
struct UnitSite {
    extent: Span,
    name: Arc<str>,
    digest: [u8; 32],
}

impl ReferenceCode {
    fn facts(&self) -> ReferenceFacts<'_> {
        ReferenceFacts {
            program: &self.program,
            signatures: &self.signatures,
            typed_program: &self.typed_program,
            context: &self.context,
            join_transfers: &self.join_transfers,
            field_actions: &self.field_actions,
            profile: self.profile,
            source: Some(&self.source),
            reference_shared_schemas: &self.shared_schemas,
        }
    }
}

impl ReferenceImage {
    /// Consume authenticated original-source code and bind a zero-argument entry.
    ///
    /// This is a reference invocation boundary, not a foreign ABI export. Like
    /// existing reference execution, standalone inferred signatures are allowed.
    /// Package entries must belong to the root and retain its checked export
    /// permission; Legacy packages expose only their existing `main` launch.
    /// Foreign calls, extern declarations, returned loans and unsupported owning
    /// host interfaces reject before effects. Results are discarded locally, not
    /// returned as a general source-worker result packet.
    ///
    /// # Errors
    /// Returns a diagnostic for missing source authority, an unsupported entry or
    /// host boundary, or failed shared-schema/metadata admission under `limits`.
    pub fn from_checked(
        program: CheckedProgram,
        entry: &str,
        limits: &RunLimits,
    ) -> Result<Self, Diagnostic> {
        if program.profile().is_cpu() || !program.program().controls.is_empty() {
            return Err(invalid(
                "CPU source cannot use the legacy reference image contract",
                Span::default(),
            ));
        }
        let source = program.source_witness().ok_or_else(|| {
            invalid(
                "reference image requires original checked source authority",
                Span::default(),
            )
        })?;
        eval::reference_preflight((&program).into(), entry)?;
        let function = program
            .program()
            .functions
            .iter()
            .find(|function| function.name == entry)
            .ok_or_else(|| invalid("reference image entry does not exist", Span::default()))?;
        let entry_span = function.span;
        let signature = program
            .signatures()
            .get(entry)
            .ok_or_else(|| invalid("reference image entry has no checked signature", entry_span))?;
        if !signature.inputs.is_empty() {
            return Err(invalid(
                "reference image entry must accept zero host arguments",
                entry_span,
            ));
        }
        let declaration = source.declaration(entry).ok_or_else(|| {
            invalid(
                "reference image entry has no original source declaration",
                entry_span,
            )
        })?;
        if declaration.virtual_span() != entry_span {
            return Err(invalid(
                "reference image entry source identity mismatch",
                entry_span,
            ));
        }
        if let Some(root) = source.root_id() {
            let permitted = declaration.source_id() == Some(root)
                && if source.is_legacy_root() || !program.profile().is_experimental() {
                    declaration.original_name() == "main"
                } else {
                    program
                        .typed_ir
                        .program()
                        .source_interfaces
                        .get(entry)
                        .is_some_and(|interface| interface.export_allowed)
                };
            if !permitted {
                return Err(invalid(
                    "reference image entry is not a root package export",
                    entry_span,
                ));
            }
        }
        if program.profile().is_shared() {
            program
                .reference_shared_schemas
                .prepare((&program).into(), limits)?;
        }
        let mut units = Vec::new();
        units
            .try_reserve_exact(source.raw_sources().count())
            .map_err(|_| invalid("reference image source-site allocation failed", entry_span))?;
        for unit in source.raw_sources() {
            units.push(UnitSite {
                extent: unit.virtual_span(),
                // Standalone source has no supplied filename. This label names
                // that retained unit; its digest still covers the exact bytes.
                name: Arc::from(
                    unit.source_id()
                        .or(unit.source_name())
                        .unwrap_or("<source>"),
                ),
                digest: crate::digest::sha256_bytes(unit.text().as_bytes()),
            });
        }
        if !units.iter().any(|unit| contains(unit.extent, entry_span)) {
            return Err(invalid(
                "reference image entry has no retained source unit",
                entry_span,
            ));
        }
        let CheckedProgram {
            program,
            signatures,
            typed_ir,
            join_transfers,
            field_actions,
            profile,
            effects,
            generic_provenance,
            source_witness,
            reference_shared_schemas,
            jit_leaf_module_origin,
        } = program;
        let (typed_program, context) = typed_ir.into_reference_parts();
        Ok(Self {
            code: Arc::new(ReferenceCode {
                program,
                signatures,
                typed_program,
                context,
                join_transfers,
                field_actions,
                profile,
                source: source_witness.expect("admitted original source witness"),
                _effects: effects,
                _generic_provenance: generic_provenance,
                _module_origin: jit_leaf_module_origin,
                shared_schemas: reference_shared_schemas,
                entry: entry.to_owned(),
                entry_span,
                units,
            }),
        })
    }

    /// The authenticated zero-argument entry bound at image export.
    pub fn entry(&self) -> &str {
        &self.code.entry
    }

    pub(crate) fn entry_span(&self) -> Span {
        self.code.entry_span
    }

    pub(crate) fn source_site(&self, span: Span) -> Result<SourceSite, Diagnostic> {
        let unit = self
            .code
            .units
            .iter()
            .find(|unit| contains(unit.extent, span))
            .ok_or_else(|| invalid("reference image span has no retained source unit", span))?;
        Ok(SourceSite {
            unit: Arc::clone(&unit.name),
            digest: unit.digest,
            span,
        })
    }

    pub(crate) fn execute(
        &self,
        limits: &RunLimits,
        output: &mut dyn ReferenceOutput,
    ) -> Result<(), Diagnostic> {
        eval::execute_reference_root(self.code.facts(), self.entry(), limits, output)
    }
}

fn contains(extent: Span, span: Span) -> bool {
    extent.start <= span.start && span.start <= span.end && span.end <= extent.end
}

fn invalid(message: &str, span: Span) -> Diagnostic {
    Diagnostic::new("R010", message, span)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_profile_cannot_export_an_old_reference_image_even_for_scalar_source() {
        let checked = crate::compile_with_profile(
            "fn main() effects [] {}",
            &Default::default(),
            LanguageProfile::CpuConcurrencyExperiment0,
        )
        .unwrap();
        let error =
            ReferenceImage::from_checked(checked, "main", &RunLimits::default()).unwrap_err();
        assert_eq!(error.code, "R010");
    }

    #[derive(Default)]
    struct Output {
        text: String,
        spans: Vec<Span>,
    }
    impl ReferenceOutput for Output {
        fn emit(&mut self, text: &str, span: Span) -> Result<(), Diagnostic> {
            self.text.push_str(text);
            self.spans.push(span);
            Ok(())
        }
    }

    #[test]
    fn clones_share_code_and_run_fresh_buffer_state_on_each_thread() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<ReferenceImage>();
        let source = "fn main()->Buffer<i64>{1 buffer.new let b b 0 buffer.get println b 0 42 buffer.set b 0 buffer.get println b}";
        let limits = RunLimits {
            max_heap_bytes: 8,
            ..RunLimits::default()
        };
        let image =
            ReferenceImage::from_checked(crate::compile(source).unwrap(), "main", &limits).unwrap();
        let clone = image.clone();
        assert!(Arc::ptr_eq(&image.code, &clone.code));
        let workers: Vec<_> = (0..4)
            .map(|_| {
                let image = clone.clone();
                let limits = limits.clone();
                std::thread::spawn(move || {
                    let mut output = Output::default();
                    for _ in 0..3 {
                        image.execute(&limits, &mut output).unwrap();
                    }
                    output.text
                })
            })
            .collect();
        for worker in workers {
            assert_eq!(worker.join().unwrap(), "0\n42\n0\n42\n0\n42\n");
        }
    }

    #[test]
    fn original_type_identity_and_source_sites_survive_export() {
        let source = "record Pair {x i64} fn main() effects [trap host-io] {9 record.new Pair field.get Pair x println}";
        let checked = crate::compile_with_profile(
            source,
            &Default::default(),
            LanguageProfile::DataTypesExperiment0,
        )
        .unwrap();
        let ty = checked.program().type_origins[0].ty;
        let id = checked.type_context().type_id_of(ty).unwrap();
        let image = ReferenceImage::from_checked(checked, "main", &RunLimits::default()).unwrap();
        assert_eq!(image.code.context.type_id_of(ty).unwrap(), id);
        let mut output = Output::default();
        image.execute(&RunLimits::default(), &mut output).unwrap();
        assert_eq!(output.text, "9\n");
        let span = output.spans[0];
        assert_eq!(&source[span.start..span.end], "println");
        let site = image.source_site(span).unwrap();
        assert_eq!(site.digest, crate::digest::sha256_bytes(source.as_bytes()));
        assert_eq!(site.span, span);
        assert!(
            image
                .source_site(Span::new(source.len() + 1, source.len() + 2))
                .is_err()
        );
    }

    #[test]
    fn raw_rechecking_does_not_recreate_original_source_authority() {
        let original = crate::compile("fn main(){7 println}").unwrap();
        let raw = crate::check::check(original.into_program(), &Default::default()).unwrap();
        let error = ReferenceImage::from_checked(raw, "main", &RunLimits::default()).unwrap_err();
        assert_eq!(error.code, "R010");
        assert!(error.message.contains("original checked source authority"));
    }

    #[test]
    fn arguments_and_owning_host_interfaces_reject_at_export() {
        let checked = crate::compile("fn main(x i64){x println}").unwrap();
        assert!(
            ReferenceImage::from_checked(checked, "main", &RunLimits::default())
                .unwrap_err()
                .message
                .contains("zero host arguments")
        );
        let checked = crate::compile_with_profile(
            "record R {b Buffer<i64>} fn main()->R effects [allocation trap]{1 buffer.new record.new R}",
            &Default::default(),
            LanguageProfile::DataTypesExperiment0,
        ).unwrap();
        let error =
            ReferenceImage::from_checked(checked, "main", &RunLimits::default()).unwrap_err();
        assert_eq!(error.code, "R010");
        assert_eq!(error.message, "owned record host boundary is unsupported");
    }

    #[test]
    fn foreign_calls_and_returned_loans_preserve_preflight_boundaries() {
        for entry in ["main", "foreign_value"] {
            let checked = crate::compile(
                "extern c fn foreign_value() -> i64; fn main(){1 println unsafe.call foreign_value drop}",
            )
            .unwrap();
            let error =
                ReferenceImage::from_checked(checked, entry, &RunLimits::default()).unwrap_err();
            assert_eq!(error.code, "F004");
        }
        let checked = crate::compile_with_profile(
            "fn loan(in b Buffer<i64>)->in b Buffer<i64> effects []{b} fn main() effects []{}",
            &Default::default(),
            LanguageProfile::ReturnedLoansExperiment0,
        )
        .unwrap();
        let error =
            ReferenceImage::from_checked(checked, "loan", &RunLimits::default()).unwrap_err();
        assert_eq!(error.code, "R106");
        assert_eq!(
            error.message,
            "returned loans cannot cross the host boundary"
        );
    }

    #[test]
    fn legacy_package_launch_does_not_export_helpers() {
        let source = crate::modules::ModuleSource {
            id: "root".into(),
            name: "app".into(),
            text: "module app; pub fn helper(){9 println} fn main(){helper}".into(),
            imports: Default::default(),
        };
        let package =
            crate::modules::compile_package("root", &[source], &Default::default()).unwrap();
        let helper = package.exported_symbol("root", "helper").unwrap();
        let error =
            ReferenceImage::from_checked(package.program().clone(), helper, &RunLimits::default())
                .unwrap_err();
        assert_eq!(
            error.message,
            "reference image entry is not a root package export"
        );
        let image = ReferenceImage::from_checked(
            package.program().clone(),
            package.entry(),
            &RunLimits::default(),
        )
        .unwrap();
        let mut output = Output::default();
        image.execute(&RunLimits::default(), &mut output).unwrap();
        assert_eq!(output.text, "9\n");
        assert_eq!(
            image.source_site(output.spans[0]).unwrap().unit.as_ref(),
            "root"
        );
    }

    #[test]
    fn source_failure_keeps_prefix_and_each_execution_has_fresh_fuel() {
        let source = "fn main(){7 println 1 0 / drop}";
        let checked = crate::compile(source).unwrap();
        let expected =
            eval::execute(&checked, "main", Vec::new(), &RunLimits::default()).unwrap_err();
        let image = ReferenceImage::from_checked(checked, "main", &RunLimits::default()).unwrap();
        let mut output = Output::default();
        let exhausted = RunLimits {
            max_steps: 0,
            ..RunLimits::default()
        };
        assert_eq!(
            image.execute(&exhausted, &mut output).unwrap_err().code,
            "R100"
        );
        assert!(output.text.is_empty());
        for _ in 0..2 {
            assert_eq!(
                image
                    .execute(&RunLimits::default(), &mut output)
                    .unwrap_err(),
                expected
            );
        }
        assert_eq!(output.text, "7\n7\n");
        assert_eq!(
            image.source_site(expected.span).unwrap().span,
            expected.span
        );
    }

    #[test]
    fn legacy_root_fallback_does_not_promote_private_helpers_to_package_exports() {
        let text = "fn helper() effects [trap host-io]{9 println} fn main() effects []{}";
        for profile in [
            LanguageProfile::RowEffectsExperiment0,
            LanguageProfile::AnnotatedGenericsExperiment0,
        ] {
            let limits = crate::modules::ModuleLimits {
                allow_legacy_root: true,
                language_profile: profile,
                ..Default::default()
            };
            let package = crate::modules::compile_package(
                "root",
                &[crate::modules::ModuleSource {
                    id: "root".into(),
                    name: "app".into(),
                    text: text.into(),
                    imports: Default::default(),
                }],
                &limits,
            )
            .unwrap();
            assert!(
                ReferenceImage::from_checked(
                    package.program().clone(),
                    "helper",
                    &RunLimits::default(),
                )
                .is_err()
            );
            let image = ReferenceImage::from_checked(
                package.program().clone(),
                package.entry(),
                &RunLimits::default(),
            )
            .unwrap();
            let mut output = Output::default();
            image.execute(&RunLimits::default(), &mut output).unwrap();
            assert!(output.text.is_empty());
        }
    }

    #[test]
    fn output_sink_diagnostic_is_not_rewritten() {
        struct Reject(Diagnostic);
        impl ReferenceOutput for Reject {
            fn emit(&mut self, _: &str, _: Span) -> Result<(), Diagnostic> {
                Err(self.0.clone())
            }
        }
        let image = ReferenceImage::from_checked(
            crate::compile("fn main(){7 println}").unwrap(),
            "main",
            &RunLimits::default(),
        )
        .unwrap();
        let diagnostic = Diagnostic::new("CUSTOM", "sink provenance", Span::new(3, 8));
        let error = image
            .execute(&RunLimits::default(), &mut Reject(diagnostic.clone()))
            .unwrap_err();
        assert_eq!(error, diagnostic);
    }
}
