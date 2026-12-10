//! Fresh native root execution for authenticated reference images.
//!
//! Only immutable code facts cross into the root thread. Reference values, heaps,
//! loans and evaluator state are created and destroyed there. The CPU domain
//! accounts for native admission and acknowledged output, not source allocations
//! or source fuel: those remain governed by [`RunLimits`]. This is not source
//! task execution or a source worker capture/result transport.

use crate::cpu_domain::{CpuContext, CpuDomain, CpuError, CpuLimits, FailureKind, Resources};
use crate::cpu_output::{CpuOutputProducer, OutputReport};
use crate::eval::{ReferenceOutput, RunLimits};
use crate::reference_image::ReferenceImage;
use crate::{Diagnostic, Span};
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::thread;

/// Execute an image on a fresh, bounded native root thread.
///
/// The writer stays on the calling thread and need not implement `Send`. Output
/// dispatch runs before the actual native join. On an executed source or writer
/// failure, the report retains the original failure and fully acknowledged byte
/// prefix. A failed partial write may have reached the writer but is not an ACK.
/// Output is limited to the lesser of `limits.max_output_bytes` and the native
/// output ceiling; all other reference limits retain their existing meaning.
/// Spanless evaluator failures retain their original diagnostic and use the
/// authenticated entry declaration as a runtime origin, not an opcode site.
///
/// # Errors
/// Returns a diagnostic for admission or thread-creation failure, unavailable
/// authenticated source provenance, or an unexpected root unwind. An unwind
/// diagnostic does not identify a guest opcode or promise completed cleanup.
/// Writer failure remains nonsuppressible, including during root unwinding.
pub fn execute(
    image: ReferenceImage,
    limits: &RunLimits,
    writer: &mut dyn Write,
) -> Result<OutputReport, Diagnostic> {
    let ceiling = CpuLimits::default();
    let domain = CpuDomain::new(CpuLimits {
        jobs: 1,
        threads: 1,
        native_stack_bytes: ceiling.thread_stack_bytes,
        output_bytes: limits.max_output_bytes.min(ceiling.output_bytes),
        ..ceiling
    })
    .map_err(|error| native_error(error, image.entry_span()))?;
    execute_in_domain(image, limits, writer, domain)
}

fn execute_in_domain(
    image: ReferenceImage,
    limits: &RunLimits,
    writer: &mut dyn Write,
    domain: Arc<CpuDomain>,
) -> Result<OutputReport, Diagnostic> {
    let entry_span = image.entry_span();
    // Validate the actual authenticated launch site before admitting any guest.
    image.source_site(entry_span)?;
    let stack_bytes = domain.limits().thread_stack_bytes;
    let native_reservation = domain
        .reserve(Resources {
            jobs: 1,
            threads: 1,
            stack_bytes,
            ..Resources::default()
        })
        .map_err(|error| native_error(error, entry_span))?;
    let root = domain
        .new_context(None)
        .map_err(|error| native_error(error, entry_span))?;
    let (producer, mut dispatcher) = CpuOutputProducer::new(domain.clone(), root.clone())
        .map_err(|error| native_error(error, entry_span))?;
    let mut root_limits = limits.clone();
    root_limits.max_output_bytes = root_limits
        .max_output_bytes
        .min(domain.limits().output_bytes);
    let context = root.clone();
    let worker = thread::Builder::new()
        .name("khan-reference-root".into())
        .stack_size(stack_bytes)
        .spawn(move || {
            match catch_unwind(AssertUnwindSafe(|| {
                run_root(image, root_limits, context, producer)
            })) {
                Ok(result) => result,
                Err(payload) => {
                    // No raw panic payload becomes a root result or leaves this
                    // thread. Disposal runs after unwinding, outside CPU locks.
                    dispose_panic(payload);
                    Err(root_unwind())
                }
            }
        })
        .map_err(|error| {
            Diagnostic::new(
                "R105",
                format!("reference native root thread creation failed: {error}"),
                entry_span,
            )
        })?;

    // A print waits for its real ACK. Joining first would deadlock the root.
    let mut report = dispatcher.run(writer);
    let result = match worker.join() {
        Ok(result) => result,
        Err(payload) => {
            // Defensive boundary for an unwind outside the root's guarded body.
            dispose_panic(payload);
            Err(root_unwind())
        }
    };
    // Completion or producer retirement is not native thread retirement.
    drop(native_reservation);

    if report.failure.is_some() {
        // In particular, never replace the original R104 with cancellation,
        // secondary source fallout, or an unexpected worker unwind.
        return Ok(report);
    }
    result?;
    report.failure = domain.primary_failure().or_else(|| root.failure());
    Ok(report)
}

fn run_root(
    image: ReferenceImage,
    limits: RunLimits,
    context: CpuContext,
    producer: CpuOutputProducer,
) -> Result<(), Diagnostic> {
    let mut output = RootOutput {
        image: &image,
        context: &context,
        producer,
        boundary_error: None,
    };
    let result = image.execute(&limits, &mut output);
    if let Some(diagnostic) = output.boundary_error.take() {
        // An authority rejection is not a guest failure at a replacement site.
        return Err(diagnostic);
    }
    if let Err(diagnostic) = result {
        // The output sink already published any output failure. Do not create
        // another failure occurrence, especially not a suppressible writer copy.
        if context.failure().is_none() {
            let (site, kind) = if diagnostic.span == Span::default() {
                (image.source_site(image.entry_span())?, FailureKind::Runtime)
            } else {
                (image.source_site(diagnostic.span)?, FailureKind::Source)
            };
            context.fail(diagnostic, site, kind);
        }
    }
    Ok(())
}

struct RootOutput<'a> {
    image: &'a ReferenceImage,
    context: &'a CpuContext,
    producer: CpuOutputProducer,
    boundary_error: Option<Diagnostic>,
}

impl ReferenceOutput for RootOutput<'_> {
    fn emit(&mut self, text: &str, span: Span) -> Result<(), Diagnostic> {
        let site = match self.image.source_site(span) {
            Ok(site) => site,
            Err(diagnostic) => {
                self.boundary_error = Some(diagnostic.clone());
                return Err(diagnostic);
            }
        };
        match self.producer.print(text, site) {
            Ok(()) => Ok(()),
            Err(CpuError::Failed(failure)) => Err(failure.diagnostic().clone()),
            Err(error) => {
                let diagnostic = native_error(error, span);
                let site = self.image.source_site(span)?;
                let failure = self.context.fail(diagnostic, site, FailureKind::Runtime);
                Err(failure.diagnostic().clone())
            }
        }
    }
}

fn native_error(error: CpuError, span: Span) -> Diagnostic {
    match error {
        CpuError::Failed(failure) => failure.diagnostic().clone(),
        CpuError::Quota("output_bytes") | CpuError::Overflow("output_bytes") => {
            Diagnostic::new("R104", "output byte budget exceeded", span)
        }
        error => Diagnostic::new(
            "R105",
            format!("reference native execution failed: {error}"),
            span,
        ),
    }
}

fn root_unwind() -> Diagnostic {
    Diagnostic::new(
        "R105",
        "reference native root panicked; cleanup completion is not guaranteed",
        Span::default(),
    )
}

fn dispose_panic(payload: Box<dyn std::any::Any + Send>) {
    // Match the existing checked runtime boundary. A hostile secondary payload
    // is leaked rather than allowing its destructor to unwind out of disposal.
    if let Err(secondary) = catch_unwind(AssertUnwindSafe(|| drop(payload))) {
        std::mem::forget(secondary);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::LanguageProfile;
    use std::cell::RefCell;
    use std::io;
    use std::rc::Rc;
    use std::sync::Barrier;

    fn compile(source: &str) -> crate::CheckedProgram {
        crate::compile_with_profile(
            source,
            &crate::Limits::default(),
            LanguageProfile::TextBytesExperiment0,
        )
        .unwrap()
    }

    fn image(source: &str, limits: &RunLimits) -> ReferenceImage {
        ReferenceImage::from_checked(compile(source), "main", limits).unwrap()
    }

    fn domain(limits: &RunLimits) -> Arc<CpuDomain> {
        let ceiling = CpuLimits::default();
        CpuDomain::new(CpuLimits {
            jobs: 1,
            threads: 1,
            native_stack_bytes: ceiling.thread_stack_bytes,
            output_bytes: limits.max_output_bytes.min(ceiling.output_bytes),
            ..ceiling
        })
        .unwrap()
    }

    struct LocalWriter {
        bytes: Rc<RefCell<Vec<u8>>>,
        calls: Rc<RefCell<Vec<thread::ThreadId>>>,
        caller: thread::ThreadId,
        domain: Option<Arc<CpuDomain>>,
    }

    impl Write for LocalWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let current = thread::current().id();
            assert_eq!(current, self.caller);
            self.calls.borrow_mut().push(current);
            if let Some(domain) = &self.domain {
                let resources = domain.snapshot().resources;
                assert_eq!(resources.jobs, 1);
                assert_eq!(resources.threads, 1);
                assert_eq!(resources.stack_bytes, domain.limits().thread_stack_bytes);
            }
            assert!(std::str::from_utf8(bytes).is_ok());
            self.bytes.borrow_mut().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn original_arithmetic_utf8_nul_and_non_send_writer_use_real_native_lifecycle() {
        let text = format!("{}\0{}", "é".repeat(270), "🦀".repeat(140));
        let source = format!(
            "fn square(x i64)->i64 effects [trap] {{x x *}} fn main() effects [allocation trap host-io] {{12 square println \"{}\" text.print}}",
            text.replace('\0', "\\0")
        );
        let limits = RunLimits::default();
        let domain = domain(&limits);
        let baseline = domain.snapshot().resources;
        let bytes = Rc::new(RefCell::new(Vec::new()));
        let calls = Rc::new(RefCell::new(Vec::new()));
        let mut writer = LocalWriter {
            bytes: bytes.clone(),
            calls: calls.clone(),
            caller: thread::current().id(),
            domain: Some(domain.clone()),
        };
        let report = execute_in_domain(
            image(&source, &limits),
            &limits,
            &mut writer,
            domain.clone(),
        )
        .unwrap();
        let expected = format!("144\n{text}");
        assert!(report.failure.is_none());
        assert_eq!(report.acknowledged.as_slice(), expected.as_bytes());
        assert_eq!(bytes.borrow().as_slice(), expected.as_bytes());
        assert!(calls.borrow().len() > 2);
        let resources = domain.snapshot().resources;
        assert_eq!(resources.jobs, 0);
        assert_eq!(resources.threads, 0);
        assert_eq!(resources.stack_bytes, 0);
        drop(report);
        assert_eq!(domain.snapshot().resources, baseline);
    }

    #[test]
    fn source_failure_retains_original_diagnostic_site_and_acknowledged_prefix() {
        let source = "fn main() effects [allocation trap host-io] {\"hé\\0\" text.print 7 println 1 0 / drop 99 println}";
        let checked = compile(source);
        let limits = RunLimits::default();
        let mut expected_output = Vec::new();
        let expected = crate::eval::execute_with_writer(
            &checked,
            "main",
            vec![],
            &limits,
            &mut expected_output,
        )
        .unwrap_err();
        let image = ReferenceImage::from_checked(checked, "main", &limits).unwrap();
        let expected_site = image.source_site(expected.span).unwrap();
        let mut output = Vec::new();
        let report = execute(image, &limits, &mut output).unwrap();
        assert_eq!(output, b"h\xc3\xa9\x007\n");
        assert_eq!(report.acknowledged.as_slice(), expected_output);
        let failure = report.failure.unwrap();
        assert_eq!(failure.diagnostic(), &expected);
        assert_eq!(failure.site(), &expected_site);
        assert_eq!(
            failure.site().digest,
            crate::digest::sha256_bytes(source.as_bytes())
        );
        assert_eq!(failure.kind(), FailureKind::Source);
        assert!(failure.origin().is_some());
        assert!(failure.is_nonsuppressible());
    }

    struct FailSecond {
        calls: usize,
        bytes: Vec<u8>,
        panic: bool,
    }

    impl Write for FailSecond {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.calls += 1;
            if self.calls == 2 {
                if self.panic {
                    panic!("host writer panic must remain behind R104");
                }
                return Err(io::Error::other("host writer rejected second print"));
            }
            assert_eq!(self.calls, 1, "output resumed after writer failure");
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn writer_failure_and_panic_preserve_exact_site_prefix_precedence_and_drain() {
        let source = "fn main() effects [allocation trap host-io] {2 buffer.new let owner 17 println 23 println owner 0 1 buffer.set trap}";
        let limits = RunLimits::default();
        let checked = compile(source);
        let mut oracle = FailSecond {
            calls: 0,
            bytes: Vec::new(),
            panic: false,
        };
        let expected =
            crate::eval::execute_with_writer(&checked, "main", vec![], &limits, &mut oracle)
                .unwrap_err();
        let image = ReferenceImage::from_checked(checked, "main", &limits).unwrap();
        let expected_site = image.source_site(expected.span).unwrap();
        for panic in [false, true] {
            let domain = domain(&limits);
            let mut writer = FailSecond {
                calls: 0,
                bytes: Vec::new(),
                panic,
            };
            let report =
                execute_in_domain(image.clone(), &limits, &mut writer, domain.clone()).unwrap();
            assert_eq!(writer.calls, 2);
            assert_eq!(writer.bytes, b"17\n");
            assert_eq!(report.acknowledged.as_slice(), b"17\n");
            let failure = report.failure.as_ref().unwrap();
            assert_eq!(failure.diagnostic().code, "R104");
            assert_eq!(failure.diagnostic().message, "output I/O failed");
            assert_eq!(failure.diagnostic().span, expected.span);
            assert_eq!(failure.site(), &expected_site);
            assert_eq!(
                failure.site().digest,
                crate::digest::sha256_bytes(source.as_bytes())
            );
            assert_eq!(failure.kind(), FailureKind::Writer);
            assert!(failure.is_nonsuppressible());
            assert!(failure.origin().is_some());
            assert_eq!(domain.primary_failure().unwrap().ticket(), failure.ticket());
            assert_eq!(domain.snapshot().resources.jobs, 0);
            assert_eq!(domain.snapshot().resources.threads, 0);
            assert_eq!(domain.snapshot().resources.stack_bytes, 0);
            drop(report);
            let resources = domain.snapshot().resources;
            assert_eq!(resources.output_chunks, 0);
            assert_eq!(resources.pending_output_bytes, 0);
        }
    }

    #[test]
    fn repeated_and_concurrent_image_clones_get_fresh_heap_output_and_fuel() {
        let source = "fn main() effects [allocation trap host-io] {2 buffer.new let b b 0 buffer.get println b 0 41 buffer.set b 0 buffer.get 1 + println}";
        let limits = RunLimits {
            max_heap_bytes: 16,
            max_output_bytes: 6,
            ..RunLimits::default()
        };
        let image = image(source, &limits);
        fn invoke(image: ReferenceImage, limits: &RunLimits) {
            let mut output = Vec::new();
            let report = execute(image, limits, &mut output).unwrap();
            assert!(report.failure.is_none());
            assert_eq!(output, b"0\n42\n");
            assert_eq!(report.acknowledged.as_slice(), output);
        }
        let exhausted_limits = RunLimits {
            max_steps: 0,
            ..limits.clone()
        };
        let mut exhausted_output = Vec::new();
        let exhausted = execute(image.clone(), &exhausted_limits, &mut exhausted_output).unwrap();
        assert!(exhausted_output.is_empty());
        assert!(exhausted.acknowledged.as_slice().is_empty());
        assert_eq!(exhausted.failure.unwrap().diagnostic().code, "R100");
        for _ in 0..3 {
            invoke(image.clone(), &limits);
        }
        let barrier = Arc::new(Barrier::new(4));
        let workers: Vec<_> = (0..4)
            .map(|_| {
                let image = image.clone();
                let limits = limits.clone();
                let barrier = barrier.clone();
                thread::spawn(move || {
                    barrier.wait();
                    invoke(image, &limits);
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
    }

    #[test]
    fn lowered_output_limits_reject_complete_print_before_its_first_effect() {
        let source = "fn main() effects [host-io trap] {7 println 12345 println}";
        let limits = RunLimits {
            max_output_bytes: 5,
            ..RunLimits::default()
        };
        let checked = compile(source);
        let mut expected_output = Vec::new();
        let expected = crate::eval::execute_with_writer(
            &checked,
            "main",
            vec![],
            &limits,
            &mut expected_output,
        )
        .unwrap_err();
        let image = ReferenceImage::from_checked(checked, "main", &limits).unwrap();
        let mut output = Vec::new();
        let report = execute(image, &limits, &mut output).unwrap();
        assert_eq!(output, b"7\n");
        assert_eq!(report.acknowledged.as_slice(), expected_output);
        let failure = report.failure.unwrap();
        assert_eq!(failure.diagnostic(), &expected);
        assert_eq!(failure.site().span, failure.diagnostic().span);
        assert_eq!(
            failure.site().digest,
            crate::digest::sha256_bytes(source.as_bytes())
        );
        assert_eq!(failure.kind(), FailureKind::Source);
    }

    #[test]
    fn module_launch_budget_failures_keep_original_diagnostics_without_opcode_sites() {
        let source = "module app; fn main(){99 println}";
        let package = crate::modules::compile_package(
            "root",
            &[crate::modules::ModuleSource {
                id: "root".into(),
                name: "app".into(),
                text: source.into(),
                imports: Default::default(),
            }],
            &Default::default(),
        )
        .unwrap();
        for limits in [
            RunLimits {
                max_steps: 0,
                ..RunLimits::default()
            },
            RunLimits {
                max_call_depth: 0,
                ..RunLimits::default()
            },
        ] {
            let expected =
                crate::eval::execute(package.program(), package.entry(), vec![], &limits)
                    .unwrap_err();
            let image =
                ReferenceImage::from_checked(package.program().clone(), package.entry(), &limits)
                    .unwrap();
            let launch_site = image.source_site(image.entry_span()).unwrap();
            let mut output = Vec::new();
            let report = execute(image, &limits, &mut output).unwrap();
            assert!(output.is_empty());
            assert!(report.acknowledged.as_slice().is_empty());
            let failure = report.failure.unwrap();
            assert_eq!(failure.diagnostic(), &expected);
            assert_eq!(failure.site(), &launch_site);
            assert_eq!(failure.kind(), FailureKind::Runtime);
        }
    }

    #[test]
    fn spanless_callee_metadata_failure_preserves_previously_acknowledged_source_output() {
        let source = "module app; record R {b Buffer<i64>,marker i64} fn masked(take x R)->R effects [allocation trap] {true if {x} else {x drop 1 buffer.new 9 record.new R}} fn main() effects [allocation trap host-io] {7 println 1 buffer.new 7 record.new R 3 buffer.new let newer masked drop}";
        let package = crate::modules::compile_package(
            "root",
            &[crate::modules::ModuleSource {
                id: "root".into(),
                name: "app".into(),
                text: source.into(),
                imports: Default::default(),
            }],
            &crate::modules::ModuleLimits {
                language_profile: LanguageProfile::TextBytesExperiment0,
                ..Default::default()
            },
        )
        .unwrap();
        let (limits, expected) = (0..200)
            .find_map(|max_steps| {
                let limits = RunLimits {
                    max_steps,
                    ..RunLimits::default()
                };
                let mut output = Vec::new();
                let error = crate::eval::execute_with_writer(
                    package.program(),
                    package.entry(),
                    vec![],
                    &limits,
                    &mut output,
                )
                .err()?;
                (error.span == Span::default() && output == b"7\n").then_some((limits, error))
            })
            .expect("source must reach a spanless callee metadata budget failure after printing");
        let image =
            ReferenceImage::from_checked(package.program().clone(), package.entry(), &limits)
                .unwrap();
        let launch_site = image.source_site(image.entry_span()).unwrap();
        let mut output = Vec::new();
        let report = execute(image, &limits, &mut output).unwrap();
        assert_eq!(output, b"7\n");
        assert_eq!(report.acknowledged.as_slice(), output);
        let failure = report.failure.unwrap();
        assert_eq!(failure.diagnostic(), &expected);
        assert_eq!(failure.site(), &launch_site);
        assert_eq!(failure.kind(), FailureKind::Runtime);
    }

    #[test]
    fn native_admission_failure_happens_before_guest_output() {
        let limits = RunLimits::default();
        let domain = CpuDomain::new(CpuLimits {
            jobs: 0,
            ..CpuLimits::default()
        })
        .unwrap();
        let baseline = domain.snapshot().resources;
        let mut output = Vec::new();
        let result = execute_in_domain(
            image("fn main() effects [host-io trap] {99 println}", &limits),
            &limits,
            &mut output,
            domain.clone(),
        );
        let diagnostic = result.err().expect("native admission must reject");
        assert_eq!(diagnostic.code, "R105");
        assert!(output.is_empty());
        assert_eq!(domain.snapshot().resources, baseline);
    }

    #[test]
    fn unsupported_and_untrusted_entry_authority_rejects_before_execution() {
        let limits = RunLimits::default();
        let source = "fn main(x i64) effects [host-io trap] {99 println x drop}";
        assert!(ReferenceImage::from_checked(compile(source), "main", &limits).is_err());
        let checked = compile("fn main() effects [host-io trap] {99 println}");
        let raw = crate::check::check_with_profile(
            checked.program().clone(),
            &crate::Limits::default(),
            LanguageProfile::DataTypesExperiment0,
        )
        .unwrap();
        assert!(ReferenceImage::from_checked(raw, "main", &limits).is_err());
        let foreign = crate::compile(
            "extern c fn foreign_value()->i64; fn main(){99 println unsafe.call foreign_value drop}",
        )
        .unwrap();
        assert!(ReferenceImage::from_checked(foreign, "main", &limits).is_err());
    }

    #[test]
    fn panic_payload_disposal_guards_secondary_unwind_without_guest_provenance() {
        struct HostilePayload;
        impl Drop for HostilePayload {
            fn drop(&mut self) {
                panic!("panic payload destructor");
            }
        }
        dispose_panic(Box::new(HostilePayload));
        let diagnostic = root_unwind();
        assert_eq!(diagnostic.span, Span::default());
        assert_eq!(diagnostic.code, "R105");
        assert!(
            diagnostic
                .message
                .contains("cleanup completion is not guaranteed")
        );
    }
}
