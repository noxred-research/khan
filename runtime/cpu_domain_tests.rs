use super::*;
use std::sync::{Barrier, mpsc};
use std::thread;
use std::time::Duration;

fn site(name: &str, start: usize) -> SourceSite {
    SourceSite {
        unit: Arc::from(name),
        digest: [17; 32],
        span: Span::new(start, start + 3),
    }
}

fn fail(context: &CpuContext, message: &str, start: usize) -> Failure {
    let site = site("worker.khan", start);
    context.fail(
        Diagnostic::new("R001", message, site.span),
        site,
        FailureKind::Source,
    )
}

#[test]
fn failed_multi_resource_reservation_is_atomic() {
    let domain = CpuDomain::new(CpuLimits {
        jobs: 2,
        roots: 2,
        payload_bytes: 64,
        ..CpuLimits::default()
    })
    .unwrap();
    let first = domain
        .reserve(Resources {
            jobs: 1,
            roots: 1,
            payload_bytes: 48,
            ..Resources::default()
        })
        .unwrap();
    let before = domain.snapshot();
    assert!(matches!(
        domain.reserve(Resources {
            jobs: 1,
            roots: 1,
            payload_bytes: 17,
            ..Resources::default()
        }),
        Err(CpuError::Quota("payload_bytes"))
    ));
    assert_eq!(domain.snapshot(), before);
    assert!(matches!(
        domain.reserve(Resources {
            jobs: usize::MAX,
            ..Resources::default()
        }),
        Err(CpuError::Overflow("jobs"))
    ));
    assert_eq!(domain.snapshot(), before);
    drop(first);
    assert_eq!(domain.snapshot().resources.jobs, 0);
    assert_eq!(domain.snapshot().resources.roots, 0);
    assert_eq!(domain.snapshot().resources.payload_bytes, 0);
}

#[test]
fn concurrent_multi_resource_admission_cannot_oversubscribe() {
    let domain = CpuDomain::new(CpuLimits {
        jobs: 3,
        roots: 3,
        payload_bytes: 96,
        ..CpuLimits::default()
    })
    .unwrap();
    let start = Arc::new(Barrier::new(9));
    let held = Arc::new(Barrier::new(9));
    let release = Arc::new(Barrier::new(9));
    let workers: Vec<_> = (0..8)
        .map(|_| {
            let domain = Arc::clone(&domain);
            let start = Arc::clone(&start);
            let held = Arc::clone(&held);
            let release = Arc::clone(&release);
            thread::spawn(move || {
                start.wait();
                let token = domain.reserve(Resources {
                    jobs: 1,
                    roots: 1,
                    payload_bytes: 32,
                    ..Resources::default()
                });
                held.wait();
                release.wait();
                token.is_ok()
            })
        })
        .collect();
    start.wait();
    held.wait();
    let live = domain.snapshot().resources;
    assert_eq!((live.jobs, live.roots, live.payload_bytes), (3, 3, 96));
    release.wait();
    assert_eq!(
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .filter(|admitted| *admitted)
            .count(),
        3
    );
    let retired = domain.snapshot().resources;
    assert_eq!(
        (retired.jobs, retired.roots, retired.payload_bytes),
        (0, 0, 0)
    );
}

#[test]
fn live_capacity_token_survives_owner_and_context_moves() {
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let context = domain.new_context(None).unwrap();
    let mut allocation = Vec::<u64>::with_capacity(128);
    allocation.extend([4, 8, 15, 16, 23, 42]);
    let capacity_bytes = allocation.capacity() * size_of::<u64>();
    let pointer = allocation.as_ptr() as usize;
    let token = domain
        .reserve(Resources {
            roots: 1,
            payload_bytes: capacity_bytes,
            ..Resources::default()
        })
        .unwrap();
    let moved_context = context.clone();
    drop(context);
    drop(domain);
    let (context, allocation, token) = thread::spawn(move || {
        assert_eq!(allocation.as_ptr() as usize, pointer);
        assert_eq!(allocation[5], 42);
        assert_eq!(
            moved_context.domain().snapshot().resources.payload_bytes,
            capacity_bytes
        );
        (moved_context, allocation, token)
    })
    .join()
    .unwrap();
    assert_eq!(context.domain().snapshot().resources.roots, 1);
    drop(allocation);
    assert_eq!(
        context.domain().snapshot().resources.payload_bytes,
        capacity_bytes
    );
    drop(token);
    assert_eq!(context.domain().snapshot().resources.payload_bytes, 0);
    assert_eq!(context.domain().snapshot().resources.roots, 0);
}

#[test]
fn context_pins_scope_and_parent_until_last_clone_retires() {
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let outer = domain.open_scope(None).unwrap();
    let child = domain.open_scope(Some(outer.id())).unwrap();
    let id = child.id();
    let context = domain.new_context(Some(id)).unwrap();
    let moved = context.clone();
    drop(context);
    drop(child);
    drop(outer);
    assert_eq!(domain.snapshot().resources.scopes, 2);
    let dependent = domain.new_context(Some(id)).unwrap();
    drop(moved);
    assert_eq!(domain.snapshot().resources.scopes, 2);
    drop(dependent);
    assert_eq!(domain.snapshot().resources.scopes, 0);
    assert!(matches!(
        domain.new_context(Some(id)),
        Err(CpuError::Closed)
    ));
}

#[test]
fn retired_scope_allocations_cannot_spend_refunded_metadata_twice() {
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let baseline = domain.snapshot().resources.metadata_bytes;
    let retained = crate::test_allocator::RetainedBytes::new();
    let scopes: [CpuScope; 64] = std::array::from_fn(|_| domain.open_scope(None).unwrap());
    drop(scopes);
    let spare = domain.limits().metadata_bytes - domain.snapshot().resources.metadata_bytes;
    let storage = domain.reserve(metadata(spare)).unwrap();
    let allocation = Vec::<u8>::with_capacity(spare);
    let charged = domain.snapshot().resources.metadata_bytes - baseline;
    let physical = retained.bytes();
    drop(retained);
    assert_eq!(allocation.capacity(), spare);
    assert!(
        physical <= charged as i128,
        "retired scope allocations retain {physical} bytes but only {charged} bytes remain charged"
    );
    drop(allocation);
    drop(storage);
}

#[test]
fn scope_retirement_releases_all_physical_storage_when_domain_drops() {
    let retained = crate::test_allocator::RetainedBytes::new();
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let scopes: [CpuScope; 64] = std::array::from_fn(|_| domain.open_scope(None).unwrap());
    let contexts: [CpuContext; 64] =
        std::array::from_fn(|index| domain.new_context(Some(scopes[index].id())).unwrap());
    drop(scopes);
    assert_eq!(domain.snapshot().resources.scopes, 64);
    drop(contexts);
    assert_eq!(domain.snapshot().resources.scopes, 0);
    drop(domain);
    let physical = retained.bytes();
    drop(retained);
    assert_eq!(physical, 0, "scope registry allocations formed a cycle");
}

#[test]
fn concurrent_scope_retirement_preserves_context_pins_and_stale_ids() {
    let domain = CpuDomain::new(CpuLimits {
        jobs: 0,
        threads: 0,
        scopes: 1,
        ..CpuLimits::default()
    })
    .unwrap();
    let start = Arc::new(Barrier::new(2));
    let workers: Vec<_> = (0..2)
        .map(|_| {
            let domain = Arc::clone(&domain);
            let start = Arc::clone(&start);
            thread::spawn(move || {
                start.wait();
                for _ in 0..500 {
                    let scope = loop {
                        match domain.open_scope(None) {
                            Ok(scope) => break scope,
                            Err(CpuError::Quota("scopes")) => thread::yield_now(),
                            result => panic!("unexpected scope registration result: {result:?}"),
                        }
                    };
                    let id = scope.id();
                    let context = domain.new_context(Some(id)).unwrap();
                    scope.cancel();
                    drop(scope);
                    assert!(context.is_cancelled());
                    assert!(matches!(
                        domain.open_scope(None),
                        Err(CpuError::Quota("scopes"))
                    ));
                    drop(context);
                    assert!(matches!(
                        domain.new_context(Some(id)),
                        Err(CpuError::Closed)
                    ));
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap();
    }
    assert_eq!(domain.snapshot().resources.scopes, 0);
}

#[test]
fn cumulative_work_and_output_are_shared_across_threads_and_never_refunded() {
    let domain = CpuDomain::new(CpuLimits {
        work: 19,
        output_bytes: 23,
        ..CpuLimits::default()
    })
    .unwrap();
    let start = Arc::new(Barrier::new(9));
    let workers: Vec<_> = (0..8)
        .map(|_| {
            let domain = Arc::clone(&domain);
            let start = Arc::clone(&start);
            thread::spawn(move || {
                start.wait();
                let work = domain.debit_work(3).is_ok();
                let output = domain.reserve_output_bytes(5).is_ok();
                (work, output)
            })
        })
        .collect();
    start.wait();
    let results: Vec<_> = workers
        .into_iter()
        .map(|worker| worker.join().unwrap())
        .collect();
    assert_eq!(results.iter().filter(|result| result.0).count(), 6);
    assert_eq!(results.iter().filter(|result| result.1).count(), 4);
    assert_eq!(
        (domain.snapshot().work, domain.snapshot().output_bytes),
        (18, 20)
    );
    let token = domain
        .reserve(Resources {
            roots: 1,
            ..Resources::default()
        })
        .unwrap();
    drop(token);
    assert_eq!(
        (domain.snapshot().work, domain.snapshot().output_bytes),
        (18, 20)
    );
    domain.debit_work(1).unwrap();
    domain.reserve_output_bytes(3).unwrap();
    assert!(matches!(domain.debit_work(1), Err(CpuError::Quota("work"))));
    assert!(matches!(
        domain.reserve_output_bytes(1),
        Err(CpuError::Quota("output_bytes"))
    ));
    assert_eq!(
        (domain.snapshot().work, domain.snapshot().output_bytes),
        (19, 23)
    );
}

#[test]
fn lowered_zero_unused_allowances_are_valid_but_ceiling_increases_are_not() {
    let limits = CpuLimits {
        jobs: 0,
        scopes: 0,
        channels: 0,
        endpoints: 0,
        channel_capacity: 0,
        queue_slots: 0,
        roots: 0,
        loans: 0,
        payload_bytes: 0,
        output_bytes: 0,
        output_chunks: 0,
        pending_output_bytes: 0,
        frames: 0,
        thread_stack_bytes: 0,
        native_stack_bytes: 0,
        threads: 0,
        work: 0,
        ..CpuLimits::default()
    };
    let domain = CpuDomain::new(limits).unwrap();
    let root = domain.new_context(None).unwrap();
    assert_eq!(root.scope(), None);
    domain.debit_work(0).unwrap();
    domain.reserve_output_bytes(0).unwrap();
    assert!(matches!(
        domain.open_scope(None),
        Err(CpuError::Quota("scopes"))
    ));
    assert!(matches!(
        domain.reserve(Resources {
            roots: 1,
            ..Resources::default()
        }),
        Err(CpuError::Quota("roots"))
    ));
    assert!(matches!(
        CpuDomain::new(CpuLimits {
            threads: 66,
            ..CpuLimits::default()
        }),
        Err(CpuError::Invalid("threads"))
    ));
}

#[test]
fn nested_cancellation_only_flows_downward() {
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let outer = domain.open_scope(None).unwrap();
    let nested = domain.open_scope(Some(outer.id())).unwrap();
    let descendant = domain.open_scope(Some(nested.id())).unwrap();
    let sibling = domain.open_scope(Some(outer.id())).unwrap();
    let root_context = domain.new_context(None).unwrap();
    let nested_context = domain.new_context(Some(nested.id())).unwrap();
    nested.cancel();
    assert!(nested.is_cancelled());
    assert!(descendant.is_cancelled());
    assert!(nested_context.is_cancelled());
    assert!(!outer.is_cancelled());
    assert!(!sibling.is_cancelled());
    assert!(!root_context.is_cancelled());
    assert!(matches!(
        domain.open_scope(Some(nested.id())),
        Err(CpuError::Cancelled)
    ));
    assert!(matches!(
        domain.new_context(Some(descendant.id())),
        Err(CpuError::Cancelled)
    ));
    outer.cancel();
    assert!(sibling.is_cancelled());
    assert!(!root_context.is_cancelled());
    domain.check().unwrap();
    assert!(domain.primary_failure().is_none());
}

#[test]
fn ordinary_failure_cancels_siblings_not_ancestors_or_other_scopes() {
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let outer = domain.open_scope(None).unwrap();
    let nested = domain.open_scope(Some(outer.id())).unwrap();
    let unrelated = domain.open_scope(None).unwrap();
    let child = domain.new_context(Some(nested.id())).unwrap();
    let sibling = domain.new_context(Some(nested.id())).unwrap();
    let ancestor = domain.new_context(Some(outer.id())).unwrap();
    let error = fail(&child, "divide by zero", 41);
    assert!(child.is_cancelled());
    assert!(sibling.is_cancelled());
    assert!(!ancestor.is_cancelled());
    assert!(!unrelated.is_cancelled());
    assert_eq!(domain.primary_failure().unwrap().ticket(), error.ticket());
    domain.check().unwrap();
    domain.observe(&error).unwrap();
    assert!(domain.primary_failure().is_none());
    assert!(child.is_cancelled());
}

#[test]
fn first_context_error_is_sticky_and_exact_provenance_survives() {
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let scope = domain.open_scope(None).unwrap();
    let context = domain.new_context(Some(scope.id())).unwrap();
    let original_site = site("dependency/original.khan", 73);
    let original = Diagnostic::new("R002", "signed division overflow", original_site.span);
    let first = context.fail(original.clone(), original_site.clone(), FailureKind::Source);
    let second = context.fail(
        Diagnostic::new("runtime", "later runtime error", Span::default()),
        site("generated-join", 0),
        FailureKind::Runtime,
    );
    assert_eq!(first.ticket(), second.ticket());
    assert_eq!(second.diagnostic(), &original);
    assert_eq!(second.site(), &original_site);
    assert_eq!(context.failure().unwrap().ticket(), first.ticket());
}

#[test]
fn failure_origin_survives_propagation_observation_and_context_slot_reuse() {
    for kind in [FailureKind::Source, FailureKind::Runtime] {
        let domain = CpuDomain::new(CpuLimits {
            jobs: 0,
            threads: 0,
            scopes: 2,
            ..CpuLimits::default()
        })
        .unwrap();
        let source_scope = domain.open_scope(None).unwrap();
        let receiver_scope = domain.open_scope(None).unwrap();
        let source = domain.new_context(Some(source_scope.id())).unwrap();
        let receiver = domain.new_context(Some(receiver_scope.id())).unwrap();
        let blocker = domain.new_context(Some(receiver_scope.id())).unwrap();
        let origin = source.id();
        assert_eq!(source.clone().id(), origin);
        let original_site = site("original-task.khan", 91);
        let original = source.fail(
            Diagnostic::new("R002", "original task failure", original_site.span),
            original_site.clone(),
            kind,
        );
        assert_eq!(original.origin(), Some(origin));
        domain.observe(&original).unwrap();
        drop(source);
        let replacement = domain.new_context(Some(receiver_scope.id())).unwrap();
        assert_ne!(replacement.id(), origin);
        let propagated = domain.propagate(&receiver, &original).unwrap();
        assert_eq!(propagated.origin(), Some(origin));
        assert_ne!(propagated.origin(), Some(receiver.id()));
        domain.observe(&propagated).unwrap();
        drop(receiver);
        drop(replacement);
        drop(blocker);
        let escalated = domain.escalate(&propagated).unwrap();
        assert_eq!(escalated.origin(), Some(origin));
        assert_eq!(escalated.ticket(), original.ticket());
        assert_eq!(escalated.diagnostic(), original.diagnostic());
        assert_eq!(escalated.site(), &original_site);
        assert_eq!(domain.primary_failure().unwrap().origin(), Some(origin));
        drop(source_scope);
        drop(receiver_scope);
        drop(domain);
        assert_eq!(original.origin(), Some(origin));
    }
}

#[test]
fn context_ids_are_domain_qualified_and_hashable() {
    let first_domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let second_domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let first = first_domain.new_context(None).unwrap();
    let second = second_domain.new_context(None).unwrap();
    assert_ne!(first.id(), second.id());
    let ids = std::collections::HashSet::from([first.id(), first.clone().id(), second.id()]);
    assert_eq!(ids.len(), 2);
}

#[test]
fn observation_and_propagation_keep_ticket_but_not_shared_handled_status() {
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let child_scope = domain.open_scope(None).unwrap();
    let parent_scope = domain.open_scope(None).unwrap();
    let receiver_scope = domain.open_scope(None).unwrap();
    let child = domain.new_context(Some(child_scope.id())).unwrap();
    let parent = domain.new_context(Some(parent_scope.id())).unwrap();
    let receiver = domain.new_context(Some(receiver_scope.id())).unwrap();
    let original = fail(&child, "original child error", 88);
    domain.observe(&original).unwrap();
    assert!(domain.primary_failure().is_none());
    let propagated = domain.propagate(&parent, &original).unwrap();
    assert_eq!(propagated.ticket(), original.ticket());
    assert_eq!(propagated.diagnostic(), original.diagnostic());
    assert_eq!(propagated.site(), original.site());
    domain.observe(&original).unwrap();
    assert_eq!(
        domain.primary_failure().unwrap().ticket(),
        original.ticket()
    );
    let other = domain.propagate(&receiver, &original).unwrap();
    domain.observe(&propagated).unwrap();
    assert_eq!(
        domain.primary_failure().unwrap().ticket(),
        original.ticket()
    );
    domain.observe(&other).unwrap();
    assert!(domain.primary_failure().is_none());
    assert!(child_scope.is_cancelled());
    assert!(parent_scope.is_cancelled());
    assert!(receiver_scope.is_cancelled());
    domain.check().unwrap();
}

#[test]
fn lowest_publication_ticket_selects_primary_after_observation_and_retirement() {
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let scopes: Vec<_> = (0..3).map(|_| domain.open_scope(None).unwrap()).collect();
    let contexts: Vec<_> = scopes
        .iter()
        .map(|scope| domain.new_context(Some(scope.id())).unwrap())
        .collect();
    let first = fail(&contexts[0], "first", 1);
    let second = fail(&contexts[1], "second", 2);
    let third = fail(&contexts[2], "third", 3);
    assert!(first.ticket() < second.ticket() && second.ticket() < third.ticket());
    drop(contexts);
    assert_eq!(
        domain.primary_failure().unwrap().diagnostic().message,
        "first"
    );
    domain.observe(&first).unwrap();
    assert_eq!(domain.primary_failure().unwrap().ticket(), second.ticket());
    domain.observe(&third).unwrap();
    assert_eq!(domain.primary_failure().unwrap().ticket(), second.ticket());
    domain.observe(&second).unwrap();
    assert!(domain.primary_failure().is_none());
}

#[test]
fn racing_publications_have_unique_tickets_and_gate_ordered_primary() {
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let scope = domain.open_scope(None).unwrap();
    let contexts: Vec<_> = (0..12)
        .map(|_| domain.new_context(Some(scope.id())).unwrap())
        .collect();
    let start = Arc::new(Barrier::new(contexts.len()));
    let workers: Vec<_> = contexts
        .into_iter()
        .enumerate()
        .map(|(index, context)| {
            let start = Arc::clone(&start);
            thread::spawn(move || {
                start.wait();
                fail(&context, "racing failure", index * 5)
            })
        })
        .collect();
    let mut failures: Vec<_> = workers
        .into_iter()
        .map(|worker| worker.join().unwrap())
        .collect();
    failures.sort_by_key(Failure::ticket);
    assert!(
        failures
            .windows(2)
            .all(|pair| pair[0].ticket() < pair[1].ticket())
    );
    assert_eq!(domain.primary_failure().unwrap().site(), failures[0].site());
    for (index, failure) in failures.iter().enumerate() {
        assert_eq!(domain.primary_failure().unwrap().ticket(), failure.ticket());
        domain.observe(failure).unwrap();
        if index + 1 == failures.len() {
            assert!(domain.primary_failure().is_none());
        }
    }
}

#[test]
fn handled_failures_reuse_context_slots_without_historical_growth() {
    let domain = CpuDomain::new(CpuLimits {
        jobs: 0,
        threads: 0,
        scopes: 1,
        ..CpuLimits::default()
    })
    .unwrap();
    let retained = crate::test_allocator::RetainedBytes::new();
    let mut retired_peak = None;
    for index in 0..256 {
        let scope = domain.open_scope(None).unwrap();
        let context = domain.new_context(Some(scope.id())).unwrap();
        let failure = fail(&context, "handled", index);
        domain.observe(&failure).unwrap();
        drop(failure);
        drop(context);
        drop(scope);
        assert_eq!(domain.snapshot().resources.scopes, 0);
        let limit = *retired_peak.get_or_insert(retained.bytes());
        assert!(retained.bytes() <= limit, "historical failure storage grew");
    }
}

#[test]
fn concurrent_context_retirement_does_not_reuse_an_incomplete_drop() {
    let domain = CpuDomain::new(CpuLimits {
        jobs: 0,
        threads: 0,
        scopes: 1,
        ..CpuLimits::default()
    })
    .unwrap();
    let scope = domain.open_scope(None).unwrap();
    let start = Arc::new(Barrier::new(2));
    let workers: Vec<_> = (0..2)
        .map(|_| {
            let domain = Arc::clone(&domain);
            let start = Arc::clone(&start);
            let id = scope.id();
            thread::spawn(move || {
                start.wait();
                for _ in 0..2000 {
                    let context = domain.new_context(Some(id)).unwrap();
                    drop(context);
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap();
    }
    assert_eq!(domain.snapshot().resources.scopes, 1);
    assert!(domain.primary_failure().is_none());
}

#[test]
fn cloned_context_identity_remains_live_and_stale_scope_identity_never_rebinds() {
    let domain = CpuDomain::new(CpuLimits {
        jobs: 0,
        threads: 0,
        scopes: 1,
        ..CpuLimits::default()
    })
    .unwrap();
    let scope = domain.open_scope(None).unwrap();
    let stale = scope.id();
    let first = domain.new_context(Some(stale)).unwrap();
    let clone = first.clone();
    let second = domain.new_context(Some(stale)).unwrap();
    drop(first);
    assert!(matches!(
        domain.new_context(Some(stale)),
        Err(CpuError::Quota("contexts"))
    ));
    drop(clone);
    let replacement = domain.new_context(Some(stale)).unwrap();
    drop(second);
    drop(replacement);
    drop(scope);
    let fresh = domain.open_scope(None).unwrap();
    assert_ne!(fresh.id(), stale);
    assert!(matches!(
        domain.new_context(Some(stale)),
        Err(CpuError::Closed)
    ));
    let foreign = CpuDomain::new(CpuLimits::default()).unwrap();
    assert!(matches!(
        foreign.new_context(Some(fresh.id())),
        Err(CpuError::Foreign)
    ));
}

#[test]
fn writer_domain_and_cleanup_failures_cannot_be_observed_away() {
    for kind in [
        FailureKind::Writer,
        FailureKind::Domain,
        FailureKind::Cleanup,
    ] {
        let domain = CpuDomain::new(CpuLimits::default()).unwrap();
        let scope = domain.open_scope(None).unwrap();
        let other_scope = domain.open_scope(None).unwrap();
        let context = domain.new_context(Some(scope.id())).unwrap();
        let other = domain.new_context(Some(other_scope.id())).unwrap();
        let ordinary = fail(&context, "first source failure", 12);
        let terminal_site = site("actual-emitter.khan", 123);
        let terminal = context.fail(
            Diagnostic::new("R104", "writer or cleanup failure", terminal_site.span),
            terminal_site.clone(),
            kind,
        );
        assert!(ordinary.ticket() < terminal.ticket());
        assert_eq!(context.failure().unwrap().ticket(), ordinary.ticket());
        assert_eq!(terminal.kind(), kind);
        assert_eq!(terminal.site(), &terminal_site);
        assert!(matches!(
            domain.observe(&terminal),
            Err(CpuError::Failed(_))
        ));
        domain.observe(&ordinary).unwrap();
        assert_eq!(
            domain.primary_failure().unwrap().ticket(),
            terminal.ticket()
        );
        assert!(
            matches!(domain.check(), Err(CpuError::Failed(failure)) if failure.ticket() == terminal.ticket())
        );
        assert!(other.is_cancelled());
        let repeat = other.fail(
            Diagnostic::new("other", "later error", Span::default()),
            site("later", 0),
            kind,
        );
        assert_eq!(repeat.ticket(), terminal.ticket());
        assert_eq!(repeat.site(), &terminal_site);
    }
}

#[test]
fn prepared_writer_publication_survives_complete_metadata_exhaustion() {
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let scope = domain.open_scope(None).unwrap();
    let context = domain.new_context(Some(scope.id())).unwrap();
    let origin = context.id();
    let source = site("writer-call.khan", 52);
    let prepared = context
        .prepare_failure(
            Diagnostic::new("R104", "partial write failed", source.span),
            source.clone(),
            FailureKind::Writer,
        )
        .unwrap();
    let remaining = domain.limits().metadata_bytes - domain.snapshot().resources.metadata_bytes;
    let all_remaining = domain.reserve(metadata(remaining)).unwrap();
    let before = domain.snapshot();
    let mut sink = Vec::new();
    sink.extend_from_slice(b"partial");
    let no_alloc = crate::test_allocator::NoAlloc::new();
    let failure = context.publish_prepared(prepared).unwrap();
    let escalated = domain.escalate(&failure).unwrap();
    drop(no_alloc);
    assert_eq!(sink, b"partial");
    assert_eq!(failure.diagnostic().code, "R104");
    assert_eq!(failure.diagnostic().message, "partial write failed");
    assert_eq!(failure.site(), &source);
    assert_eq!(failure.origin(), Some(origin));
    assert_eq!(escalated.origin(), Some(origin));
    assert_eq!(escalated.ticket(), failure.ticket());
    assert_eq!(escalated.diagnostic().code, "R104");
    assert_eq!(escalated.site(), &source);
    assert_eq!(domain.snapshot(), before);
    assert!(
        matches!(domain.check(), Err(CpuError::Failed(error)) if error.ticket() == failure.ticket())
    );
    drop(all_remaining);
}

#[test]
fn prepared_failure_drops_cleanly_and_cannot_publish_in_foreign_context() {
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let context = domain.new_context(None).unwrap();
    let other = domain.new_context(None).unwrap();
    let baseline = domain.snapshot();
    let prepared = context
        .prepare_failure(
            Diagnostic::new("R104", "unused failure", Span::default()),
            site("output", 3),
            FailureKind::Writer,
        )
        .unwrap();
    assert!(domain.snapshot().resources.metadata_bytes > baseline.resources.metadata_bytes);
    assert!(matches!(
        other.publish_prepared(prepared),
        Err(CpuError::Foreign)
    ));
    assert_eq!(domain.snapshot(), baseline);
    assert!(domain.primary_failure().is_none());
}

#[test]
fn escalation_preserves_original_failure_and_overrides_prior_observation() {
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let scope = domain.open_scope(None).unwrap();
    let context = domain.new_context(Some(scope.id())).unwrap();
    let original = fail(&context, "incomplete inout after trap", 94);
    domain.observe(&original).unwrap();
    assert!(domain.primary_failure().is_none());
    let fatal = domain.escalate(&original).unwrap();
    assert_eq!(fatal.ticket(), original.ticket());
    assert_eq!(fatal.diagnostic(), original.diagnostic());
    assert_eq!(fatal.site(), original.site());
    assert!(matches!(
        domain.observe(&original),
        Err(CpuError::Failed(_))
    ));
    assert!(
        matches!(domain.check(), Err(CpuError::Failed(error)) if error.ticket() == original.ticket())
    );
}

#[test]
fn siteful_fuel_shutdown_wakes_waiters_and_keeps_original_site() {
    let domain = CpuDomain::new(CpuLimits {
        work: 1,
        ..CpuLimits::default()
    })
    .unwrap();
    let scope = domain.open_scope(None).unwrap();
    let other_scope = domain.open_scope(None).unwrap();
    let context = domain.new_context(Some(scope.id())).unwrap();
    let other = domain.new_context(Some(other_scope.id())).unwrap();
    let observed = domain.wake().epoch();
    let waiting_domain = Arc::clone(&domain);
    let waiter = thread::spawn(move || {
        waiting_domain.wake().wait_after(observed);
        waiting_domain.check()
    });
    let source = site("fuel-user.khan", 91);
    context.debit_work(1, &source).unwrap();
    let failure = match context.debit_work(1, &source) {
        Err(CpuError::Failed(failure)) => failure,
        result => panic!("expected siteful fuel failure, got {result:?}"),
    };
    // The bare debit wakes quota observers before escalation. An observer must
    // recheck its predicate; the final notification guarantees no lost shutdown.
    let result = waiter.join().unwrap();
    if result.is_ok() {
        assert!(domain.check().is_err());
    }
    assert_eq!(failure.site(), &source);
    assert_eq!(failure.diagnostic().span, source.span);
    assert!(failure.is_nonsuppressible());
    assert!(other.is_cancelled());
    assert_eq!(domain.snapshot().work, 1);
}

#[test]
fn terminal_error_storage_stays_available_when_diagnostic_metadata_is_full() {
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let scope = domain.open_scope(None).unwrap();
    let context = domain.new_context(Some(scope.id())).unwrap();
    let remaining = domain.limits().metadata_bytes - domain.snapshot().resources.metadata_bytes;
    let held = domain.reserve(metadata(remaining)).unwrap();
    let terminal = fail(&context, "cannot retain this diagnostic", 5);
    assert_eq!(terminal.origin(), Some(context.id()));
    assert_eq!(terminal.diagnostic().code, "cpu-domain-exhausted");
    assert!(terminal.is_nonsuppressible());
    assert_eq!(
        domain.snapshot().resources.metadata_bytes,
        domain.limits().metadata_bytes
    );
    assert!(
        matches!(domain.check(), Err(CpuError::Failed(error)) if error.ticket() == terminal.ticket())
    );
    drop(held);
    assert!(domain.check().is_err());
}

#[test]
fn notifications_before_and_after_predicate_checks_cannot_be_lost() {
    let signal = Arc::new(WakeSignal::default());
    let old = signal.epoch();
    signal.notify();
    signal.wait_after(old);
    let (ready_tx, ready_rx) = mpsc::sync_channel(0);
    let (done_tx, done_rx) = mpsc::sync_channel(0);
    let predicate = Arc::new(AtomicBool::new(false));
    let waiting_signal = Arc::clone(&signal);
    let waiting_predicate = Arc::clone(&predicate);
    let waiter = thread::spawn(move || {
        loop {
            let epoch = waiting_signal.epoch();
            if waiting_predicate.load(Ordering::Acquire) {
                break;
            }
            ready_tx.send(()).unwrap();
            waiting_signal.wait_after(epoch);
        }
        done_tx.send(()).unwrap();
    });
    ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    predicate.store(true, Ordering::Release);
    signal.notify();
    done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    waiter.join().unwrap();
}

#[test]
fn reservation_retirement_and_scope_cancellation_wake_domain_waiters() {
    let domain = CpuDomain::new(CpuLimits {
        roots: 1,
        ..CpuLimits::default()
    })
    .unwrap();
    let held = domain
        .reserve(Resources {
            roots: 1,
            ..Resources::default()
        })
        .unwrap();
    let epoch = domain.wake().epoch();
    let waiting = Arc::clone(&domain);
    let waiter = thread::spawn(move || {
        loop {
            let observed = waiting.wake().epoch();
            match waiting.reserve(Resources {
                roots: 1,
                ..Resources::default()
            }) {
                Ok(token) => return token,
                Err(CpuError::Quota("roots")) => waiting.wake().wait_after(observed),
                Err(error) => panic!("unexpected reservation failure: {error}"),
            }
        }
    });
    drop(held);
    domain.wake().wait_after(epoch);
    let replacement = waiter.join().unwrap();
    assert_eq!(domain.snapshot().resources.roots, 1);
    drop(replacement);
    let scope = domain.open_scope(None).unwrap();
    let context = domain.new_context(Some(scope.id())).unwrap();
    let cancellation_waiter = thread::spawn(move || {
        loop {
            let observed = context.domain().wake().epoch();
            if context.is_cancelled() {
                return;
            }
            context.domain().wake().wait_after(observed);
        }
    });
    scope.cancel();
    cancellation_waiter.join().unwrap();
}

#[test]
fn failure_records_and_reservations_do_not_form_a_domain_arc_cycle() {
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let weak = Arc::downgrade(&domain);
    let scope = domain.open_scope(None).unwrap();
    let context = domain.new_context(Some(scope.id())).unwrap();
    let token = domain
        .reserve(Resources {
            roots: 1,
            payload_bytes: 8,
            ..Resources::default()
        })
        .unwrap();
    let failure = fail(&context, "retired but unhandled", 7);
    drop(context);
    drop(scope);
    drop(domain);
    assert!(weak.upgrade().is_none());
    assert_eq!(failure.diagnostic().message, "retired but unhandled");
    assert_eq!(token.resources().payload_bytes, 8);
    drop(failure);
    drop(token);
}
