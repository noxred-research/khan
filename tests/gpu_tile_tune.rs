//! P006-T04 (K016-AC01/02/03) without a device: untuned behaviour, the explicit search budget,
//! validation before timing and caching, and cache invalidation on every identity field.
//! A scripted [`Runner`] stands in for the device; `gpu_tile_sched_native.rs` runs the same
//! tuner against the RTX 5090.
use khan::gpu::NvidiaArchitecture;
use khan::gpu_tile_plan::MatmulShape;
use khan::gpu_tile_sched::*;
use khan::gpu_tile_tune::*;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::time::Duration;

fn caps() -> TargetCaps {
    TargetCaps::for_architecture(NvidiaArchitecture::Sm120).with_device(170, 1024, 49152)
}
fn request() -> Request {
    Request {
        shape: MatmulShape::rank2(300, 200, 250),
        relu: true,
        right_transposed: false,
        mode: NumericMode::ExactF32,
    }
}
fn key_for(request: Request, caps: TargetCaps) -> TuneKey {
    TuneKey {
        schedule_revision: SCHEDULE_REVISION.into(),
        program_structure: "0123456789abcdef".repeat(4),
        request,
        compiler: "khan-0.1.0|llc:23.1.7:sha-l|ptxas:12.9.86:sha-p".into(),
        caps,
        device_name: "NVIDIA GeForce RTX 5090".into(),
        compute_capability: (12, 0),
        driver_version: 13000,
        protocol: "oracle-v1|median-of-5".into(),
    }
}
fn budget() -> TuneBudget {
    TuneBudget {
        max_trials: 1000,
        max_host_time: Duration::from_secs(60),
        max_compile_time: Duration::from_secs(60),
        max_requested_bytes: 1 << 30,
        max_outstanding_jobs: 1,
    }
}
fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("khan-tune-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// Scripted runner. Time is a deterministic function of the schedule so winners are known.
#[derive(Default)]
struct Script {
    log: RefCell<Vec<String>>,
    time_ns: BTreeMap<String, u64>,
    wrong: Vec<String>,
    fail_compile: Vec<String>,
    compile_cost: Duration,
    sleep: Duration,
    bytes: u64,
    big_bytes: Vec<String>,
    in_flight: u32,
    max_in_flight: u32,
}
impl Script {
    fn id_time(&self, schedule: &Schedule) -> u64 {
        self.time_ns
            .get(&schedule.id())
            .copied()
            .unwrap_or(10_000_000)
    }
}
impl Runner for Script {
    fn requested_bytes(&mut self, schedule: &Schedule) -> u64 {
        if self.big_bytes.contains(&schedule.id()) {
            u64::MAX / 2
        } else {
            self.bytes
        }
    }
    fn compile(&mut self, schedule: &Schedule) -> Result<Duration, String> {
        self.log
            .borrow_mut()
            .push(format!("compile {}", schedule.id()));
        self.in_flight += 1;
        self.max_in_flight = self.max_in_flight.max(self.in_flight);
        std::thread::sleep(self.sleep);
        self.in_flight -= 1;
        if self.fail_compile.contains(&schedule.id()) {
            return Err("scripted compile failure".into());
        }
        Ok(self.compile_cost)
    }
    fn validate(&mut self, schedule: &Schedule) -> Result<(), String> {
        self.log
            .borrow_mut()
            .push(format!("validate {}", schedule.id()));
        if self.wrong.contains(&schedule.id()) {
            Err("scripted wrong result".into())
        } else {
            Ok(())
        }
    }
    fn time(&mut self, schedule: &Schedule) -> Result<Duration, String> {
        self.log
            .borrow_mut()
            .push(format!("time {}", schedule.id()));
        self.in_flight += 1;
        self.max_in_flight = self.max_in_flight.max(self.in_flight);
        std::thread::sleep(self.sleep);
        self.in_flight -= 1;
        Ok(Duration::from_nanos(self.id_time(schedule)))
    }
}
fn calls(runner: &Script, verb: &str) -> usize {
    runner
        .log
        .borrow()
        .iter()
        .filter(|l| l.starts_with(verb))
        .count()
}

// ------------------------------------------------------------------ budget (K016-AC02)

#[test]
fn every_ceiling_must_be_finite_and_positive() {
    let ok = budget();
    ok.validate().unwrap();
    for broken in [
        TuneBudget {
            max_trials: 0,
            ..ok
        },
        TuneBudget {
            max_host_time: Duration::ZERO,
            ..ok
        },
        TuneBudget {
            max_compile_time: Duration::ZERO,
            ..ok
        },
        TuneBudget {
            max_requested_bytes: 0,
            ..ok
        },
        TuneBudget {
            max_outstanding_jobs: 0,
            ..ok
        },
    ] {
        let err = broken.validate().unwrap_err();
        assert_eq!(err.code, "E0518");
        let mut runner = Script::default();
        assert!(tune(&request(), &caps(), &broken, &mut runner).is_err());
        assert!(
            runner.log.borrow().is_empty(),
            "nothing runs under an invalid budget"
        );
    }
}

#[test]
fn the_trial_ceiling_stops_new_trials_and_records_the_rest_as_not_attempted() {
    let mut runner = Script::default();
    let b = TuneBudget {
        max_trials: 3,
        ..budget()
    };
    let report = tune(&request(), &caps(), &b, &mut runner).unwrap();
    assert_eq!(calls(&runner, "time"), 3);
    assert_eq!(report.stopped, Some(StopReason::Trials));
    let timed = report
        .trials
        .iter()
        .filter(|t| matches!(t.outcome, Outcome::Timed(_)))
        .count();
    assert_eq!(timed, 3);
    let skipped: Vec<_> = report
        .trials
        .iter()
        .filter(|t| t.outcome == Outcome::NotAttempted(StopReason::Trials))
        .collect();
    assert_eq!(skipped.len(), report.trials.len() - 3);
    // Every admissible candidate has a recorded outcome: nothing is dropped silently.
    let order = candidate_order(&report.heuristic, &caps());
    assert_eq!(
        report.trials.iter().map(|t| t.schedule).collect::<Vec<_>>(),
        order
    );
    assert_eq!(
        order[0], report.heuristic.schedule,
        "the heuristic's choice is tried first"
    );
}

#[test]
fn the_host_time_ceiling_stops_new_trials_and_quarantines_an_overrunning_trial() {
    // Each trial costs ~2 sleeps of 30 ms; the ceiling admits about two trials, the third trial
    // overruns the deadline and its result is discarded.
    let mut runner = Script {
        sleep: Duration::from_millis(30),
        ..Script::default()
    };
    let b = TuneBudget {
        max_host_time: Duration::from_millis(100),
        ..budget()
    };
    let report = tune(&request(), &caps(), &b, &mut runner).unwrap();
    assert!(
        report.total_host_time < Duration::from_secs(2),
        "the search stopped instead of running the whole space: {:?}",
        report.total_host_time
    );
    assert_eq!(report.stopped, Some(StopReason::HostTime));
    assert!(calls(&runner, "time") <= 3, "{}", calls(&runner, "time"));
    assert!(
        report
            .trials
            .iter()
            .any(|t| t.outcome == Outcome::OverHostTime)
            || report
                .trials
                .iter()
                .any(|t| t.outcome == Outcome::NotAttempted(StopReason::HostTime))
    );
    // A quarantined result is never a winner.
    for t in &report.trials {
        if t.outcome == Outcome::OverHostTime {
            assert_ne!(report.winner.map(|w| w.0), Some(t.schedule));
        }
    }
    assert_eq!(runner.max_in_flight, 1, "one outstanding job at a time");
}

#[test]
fn the_compile_time_ceiling_counts_runner_reported_compile_time() {
    let mut runner = Script {
        compile_cost: Duration::from_millis(40),
        ..Script::default()
    };
    let b = TuneBudget {
        max_compile_time: Duration::from_millis(100),
        ..budget()
    };
    let report = tune(&request(), &caps(), &b, &mut runner).unwrap();
    assert_eq!(report.stopped, Some(StopReason::CompileTime));
    assert_eq!(
        calls(&runner, "compile"),
        3,
        "40+40+40 ms reaches the 100 ms ceiling after three compiles"
    );
    assert!(report.total_compile_time >= Duration::from_millis(100));
}

#[test]
fn a_candidate_that_would_request_too_many_bytes_is_recorded_and_never_run() {
    let heuristic = select(&request(), &caps()).unwrap();
    let big = heuristic.ranked[1].id();
    let mut runner = Script {
        big_bytes: vec![big.clone()],
        bytes: 1000,
        ..Script::default()
    };
    let b = TuneBudget {
        max_requested_bytes: 1 << 20,
        ..budget()
    };
    let report = tune(&request(), &caps(), &b, &mut runner).unwrap();
    let t = report
        .trials
        .iter()
        .find(|t| t.schedule.id() == big)
        .unwrap();
    assert!(matches!(t.outcome, Outcome::OverRequestedBytes(_)));
    assert!(
        !runner.log.borrow().iter().any(|l| l.ends_with(&big)),
        "a refused candidate is never compiled or run"
    );
}

// ------------------------------------------------------------------ validation before timing and caching

#[test]
fn a_wrong_candidate_is_never_timed_never_wins_and_never_reaches_the_cache() {
    let heuristic = select(&request(), &caps()).unwrap();
    let fastest = heuristic.ranked[0].id();
    let second = heuristic.ranked[1].id();
    let mut runner = Script {
        time_ns: BTreeMap::from([(fastest.clone(), 1), (second.clone(), 2)]),
        wrong: vec![fastest.clone()],
        ..Script::default()
    };
    let report = tune(&request(), &caps(), &budget(), &mut runner).unwrap();
    assert!(
        matches!(report.trials[0].outcome, Outcome::Wrong(_)),
        "the heuristic's own choice can be wrong"
    );
    assert!(
        !runner
            .log
            .borrow()
            .iter()
            .any(|l| l == &format!("time {fastest}")),
        "a wrong schedule is never timed"
    );
    let (winner, _) = report.winner.unwrap();
    assert_eq!(winner.id(), second, "the fastest correct schedule wins");
    assert_eq!(report.chosen, winner);
    let dir = temp_dir("wrong");
    let cache = Cache::new(&dir);
    let key = key_for(request(), caps());
    cache.store(&key, &report).unwrap();
    let text = std::fs::read_to_string(cache.path(&key)).unwrap();
    assert!(text.contains(&format!("\"schedule\": \"{second}\"")));
    assert!(
        text.contains("wrong:scripted wrong result"),
        "losing and wrong trials are preserved in the entry"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unsupported_failed_and_wrong_everything_falls_back_to_the_heuristic_and_caches_nothing() {
    let heuristic = select(&request(), &caps()).unwrap();
    let order = candidate_order(&heuristic, &caps());
    let mut runner = Script {
        wrong: order.iter().skip(1).step_by(2).map(Schedule::id).collect(),
        fail_compile: order.iter().step_by(2).map(Schedule::id).collect(),
        ..Script::default()
    };
    let report = tune(&request(), &caps(), &budget(), &mut runner).unwrap();
    assert!(report.winner.is_none());
    assert_eq!(
        report.chosen, heuristic.schedule,
        "no winner means the verified deterministic choice"
    );
    assert_eq!(calls(&runner, "time"), 0);
    let dir = temp_dir("nothing");
    let cache = Cache::new(&dir);
    assert!(cache.store(&key_for(request(), caps()), &report).is_err());
    assert!(!dir.exists(), "a refused store creates nothing");
}

#[test]
fn the_fastest_validated_schedule_wins_deterministically_with_ties_to_the_earlier_candidate() {
    let heuristic = select(&request(), &caps()).unwrap();
    let order = candidate_order(&heuristic, &caps());
    let times: BTreeMap<String, u64> = order
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id(), 5000 - (i as u64 % 7)))
        .collect();
    let mut one = Script {
        time_ns: times.clone(),
        ..Script::default()
    };
    let mut two = Script {
        time_ns: times,
        ..Script::default()
    };
    let a = tune(&request(), &caps(), &budget(), &mut one).unwrap();
    let b = tune(&request(), &caps(), &budget(), &mut two).unwrap();
    assert_eq!(a.winner, b.winner);
    let (winner, time) = a.winner.unwrap();
    // The earliest candidate among those with the minimum time.
    let min = a
        .trials
        .iter()
        .filter_map(|t| match t.outcome {
            Outcome::Timed(d) => Some(d),
            _ => None,
        })
        .min()
        .unwrap();
    assert_eq!(time, min);
    let first_min = a
        .trials
        .iter()
        .find(|t| t.outcome == Outcome::Timed(min))
        .unwrap()
        .schedule;
    assert_eq!(winner, first_min);
}

#[test]
fn candidate_order_is_the_choice_then_the_ranking_then_the_space_each_once() {
    let d = select(&request(), &caps()).unwrap();
    let order = candidate_order(&d, &caps());
    assert_eq!(order[0], d.schedule);
    let unique: std::collections::BTreeSet<_> = order.iter().collect();
    assert_eq!(unique.len(), order.len());
    assert_eq!(order.len(), space(NumericMode::ExactF32, &caps()).len());
    assert_eq!(
        order[..d.ranked.len().min(order.len())].to_vec()[..1],
        [d.schedule]
    );
    for s in &d.ranked {
        assert!(order.contains(s));
    }
    // Mma mode tunes only tensor-core schedules of the requested input type.
    let mma = Request {
        mode: NumericMode::MmaBf16F32,
        ..request()
    };
    let d = select(&mma, &caps()).unwrap();
    for s in candidate_order(&d, &caps()) {
        assert_eq!(s.numeric(), NumericMode::MmaBf16F32);
    }
}

// ------------------------------------------------------------------ cache (K016-AC03)

fn tuned_report(request: Request, caps: TargetCaps) -> TuneReport {
    let mut runner = Script::default();
    tune(
        &request,
        &caps,
        &TuneBudget {
            max_trials: 4,
            ..budget()
        },
        &mut runner,
    )
    .unwrap()
}

#[test]
fn a_stored_winner_is_a_validated_hit_for_exactly_its_key() {
    let dir = temp_dir("hit");
    let cache = Cache::new(&dir);
    let key = key_for(request(), caps());
    assert_eq!(cache.lookup(&key), Lookup::Miss);
    let report = tuned_report(request(), caps());
    let path = cache.store(&key, &report).unwrap();
    assert!(
        path.starts_with(&dir)
            && path.file_name().unwrap().to_str().unwrap() == cache_file_name(&key)
    );
    let (schedule, timing) = report.winner.unwrap();
    assert_eq!(cache.lookup(&key), Lookup::Hit { schedule, timing });
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn every_identity_field_invalidates_the_cached_schedule() {
    let dir = temp_dir("invalidate");
    let cache = Cache::new(&dir);
    let key = key_for(request(), caps());
    cache.store(&key, &tuned_report(request(), caps())).unwrap();
    assert!(matches!(cache.lookup(&key), Lookup::Hit { .. }));
    let r = request();
    let c = caps();
    let mut changed: Vec<(&str, TuneKey)> = Vec::new();
    let mut push = |name: &'static str, key: TuneKey| changed.push((name, key));
    push(
        "schedule revision",
        TuneKey {
            schedule_revision: "khan-tile-schedules-v2".into(),
            ..key.clone()
        },
    );
    push(
        "program structure",
        TuneKey {
            program_structure: "f".repeat(64),
            ..key.clone()
        },
    );
    for (name, shape) in [
        ("batch", MatmulShape::rank3(2, 300, 200, 250)),
        ("m", MatmulShape::rank2(301, 200, 250)),
        ("k", MatmulShape::rank2(300, 201, 250)),
        ("n", MatmulShape::rank2(300, 200, 251)),
    ] {
        push(name, key_for(Request { shape, ..r }, c));
    }
    push(
        "layout",
        key_for(
            Request {
                right_transposed: true,
                ..r
            },
            c,
        ),
    );
    push("relu", key_for(Request { relu: false, ..r }, c));
    push(
        "numeric mode",
        key_for(
            Request {
                mode: NumericMode::MmaF16F32,
                ..r
            },
            c,
        ),
    );
    push(
        "compiler",
        TuneKey {
            compiler: "khan-0.1.0|llc:23.1.8:sha-l|ptxas:12.9.86:sha-p".into(),
            ..key.clone()
        },
    );
    push(
        "architecture",
        key_for(
            r,
            TargetCaps {
                architecture: NvidiaArchitecture::Sm90,
                ..c
            },
        ),
    );
    push(
        "cp.async capability",
        key_for(
            r,
            TargetCaps {
                cp_async: false,
                ..c
            },
        ),
    );
    push(
        "mma capability",
        key_for(
            r,
            TargetCaps {
                mma_m16n8k16: false,
                ..c
            },
        ),
    );
    push(
        "thread limit",
        key_for(
            r,
            TargetCaps {
                max_threads_per_block: 512,
                ..c
            },
        ),
    );
    push(
        "shared limit",
        key_for(
            r,
            TargetCaps {
                max_shared_bytes_per_block: 32768,
                ..c
            },
        ),
    );
    push(
        "multiprocessors",
        key_for(
            r,
            TargetCaps {
                multiprocessors: 84,
                ..c
            },
        ),
    );
    push(
        "device name",
        TuneKey {
            device_name: "NVIDIA GeForce RTX 5080".into(),
            ..key.clone()
        },
    );
    push(
        "compute capability",
        TuneKey {
            compute_capability: (12, 1),
            ..key.clone()
        },
    );
    push(
        "driver",
        TuneKey {
            driver_version: 13010,
            ..key.clone()
        },
    );
    push(
        "protocol",
        TuneKey {
            protocol: "oracle-v1|median-of-9".into(),
            ..key.clone()
        },
    );
    let digests: std::collections::BTreeSet<String> =
        changed.iter().map(|(_, k)| k.digest()).collect();
    assert_eq!(
        digests.len(),
        changed.len(),
        "each field changes the identity"
    );
    assert!(!digests.contains(&key.digest()));
    for (name, other) in &changed {
        assert_eq!(
            cache.lookup(other),
            Lookup::Miss,
            "{name} must invalidate the cached schedule"
        );
    }
    // The original entry is untouched by all of that.
    assert!(matches!(cache.lookup(&key), Lookup::Hit { .. }));
    std::fs::remove_dir_all(dir).unwrap();
}

fn rewrite(path: &std::path::Path, edit: impl FnOnce(&mut Value), rehash: bool) {
    let mut entry: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    entry.as_object_mut().unwrap().remove("payload_sha256");
    edit(&mut entry);
    if rehash {
        let payload = khan::digest::sha256_hex(entry.to_string().as_bytes());
        entry["payload_sha256"] = json!(payload);
    } else {
        entry["payload_sha256"] = json!("0".repeat(64));
    }
    std::fs::write(path, serde_json::to_vec_pretty(&entry).unwrap()).unwrap();
}

#[test]
fn stale_malformed_tampered_or_inadmissible_entries_are_rejected_never_trusted() {
    let dir = temp_dir("reject");
    let cache = Cache::new(&dir);
    let key = key_for(request(), caps());
    let report = tuned_report(request(), caps());
    let path = cache.store(&key, &report).unwrap();
    let good = std::fs::read(&path).unwrap();
    let restore = || std::fs::write(&path, &good).unwrap();

    // Tampered content (wrong payload digest).
    rewrite(&path, |e| e["timing_ns"] = json!(1), false);
    assert_eq!(
        cache.lookup(&key),
        Lookup::Rejected(Rejection::HashMismatch)
    );
    restore();
    // Content edited and the digest recomputed: still bound to the key and revision.
    rewrite(&path, |e| e["schema"] = json!(2), true);
    assert_eq!(cache.lookup(&key), Lookup::Rejected(Rejection::Stale));
    restore();
    rewrite(
        &path,
        |e| e["schedule_revision"] = json!("khan-tile-schedules-v0"),
        true,
    );
    assert_eq!(cache.lookup(&key), Lookup::Rejected(Rejection::Stale));
    restore();
    // An entry for another key under this file name.
    rewrite(&path, |e| e["key"]["driver_version"] = json!(1), true);
    assert_eq!(cache.lookup(&key), Lookup::Rejected(Rejection::KeyMismatch));
    restore();
    // A schedule that is not in the current space.
    rewrite(
        &path,
        |e| e["schedule"] = json!("tiled-99x99x99-t9x9-sync-padded"),
        true,
    );
    assert_eq!(
        cache.lookup(&key),
        Lookup::Rejected(Rejection::UnknownSchedule)
    );
    restore();
    // A schedule of another numeric mode is not admissible for this key.
    rewrite(
        &path,
        |e| e["schedule"] = json!(Schedule::Baseline8x8.id()),
        true,
    );
    assert!(
        matches!(cache.lookup(&key), Lookup::Hit { .. }),
        "the baseline is in the exact mode's space"
    );
    let mma = Request {
        mode: NumericMode::MmaF16F32,
        ..request()
    };
    let mma_key = key_for(mma, caps());
    std::fs::copy(&path, cache.path(&mma_key)).unwrap();
    rewrite(
        &cache.path(&mma_key),
        |e| {
            e["key"] =
                serde_json::from_slice::<Value>(&std::fs::read(&path).unwrap()).unwrap()["key"]
                    .clone()
        },
        true,
    );
    assert_eq!(
        cache.lookup(&mma_key),
        Lookup::Rejected(Rejection::KeyMismatch)
    );
    restore();
    // Malformed JSON, truncation, missing fields, wrong types.
    std::fs::write(&path, b"{not json").unwrap();
    assert_eq!(cache.lookup(&key), Lookup::Rejected(Rejection::Malformed));
    std::fs::write(&path, &good[..good.len() / 2]).unwrap();
    assert_eq!(cache.lookup(&key), Lookup::Rejected(Rejection::Malformed));
    std::fs::write(&path, b"[]").unwrap();
    assert_eq!(cache.lookup(&key), Lookup::Rejected(Rejection::Malformed));
    restore();
    rewrite(
        &path,
        |e| {
            e.as_object_mut().unwrap().remove("timing_ns");
        },
        true,
    );
    assert_eq!(cache.lookup(&key), Lookup::Rejected(Rejection::Malformed));
    restore();
    rewrite(&path, |e| e["timing_ns"] = json!("fast"), true);
    assert_eq!(cache.lookup(&key), Lookup::Rejected(Rejection::Malformed));
    restore();
    assert!(matches!(cache.lookup(&key), Lookup::Hit { .. }));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_hit_is_revalidated_against_target_admission() {
    // An entry for a target without cp.async that names a cp.async schedule must be rejected
    // even with a valid digest and key (e.g. a hand-edited or downgraded-driver cache).
    let dir = temp_dir("admission");
    let cache = Cache::new(&dir);
    let old = TargetCaps::for_architecture(NvidiaArchitecture::Sm70);
    let key = key_for(request(), old);
    cache.store(&key, &tuned_report(request(), old)).unwrap();
    assert!(matches!(cache.lookup(&key), Lookup::Hit { .. }));
    let cp = space(NumericMode::ExactF32, &caps())
        .into_iter()
        .find(|s| matches!(s, Schedule::Tiled(t) if t.copy == CopyKind::CpAsyncDoubleBuffer))
        .unwrap();
    rewrite(&cache.path(&key), |e| e["schedule"] = json!(cp.id()), true);
    assert_eq!(
        cache.lookup(&key),
        Lookup::Rejected(Rejection::UnknownSchedule),
        "a schedule outside the target's space is not trusted"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

// ------------------------------------------------------------------ opt-in resolution

#[test]
fn resolve_never_tunes_or_touches_a_cache_unless_tuning_is_requested() {
    let dir = temp_dir("untuned");
    let r = request();
    let resolved = resolve(&r, &caps(), None).unwrap();
    assert_eq!(resolved.source, Source::Heuristic);
    assert_eq!(resolved.schedule, select(&r, &caps()).unwrap().schedule);
    assert!(!dir.exists());
}

#[test]
fn resolve_tunes_once_caches_the_winner_and_then_hits_without_running_anything() {
    let dir = temp_dir("resolve");
    let cache = Cache::new(&dir);
    let r = request();
    let heuristic = select(&r, &caps()).unwrap();
    let target = heuristic.ranked[2];
    let mut runner = Script {
        time_ns: BTreeMap::from([(target.id(), 1)]),
        ..Script::default()
    };
    let resolved = resolve(
        &r,
        &caps(),
        Some(Tuning {
            budget: TuneBudget {
                max_trials: 6,
                ..budget()
            },
            runner: &mut runner,
            key: key_for(r, caps()),
            cache: &cache,
        }),
    )
    .unwrap();
    assert_eq!(resolved.source, Source::Tuned);
    assert_eq!(resolved.schedule, target);
    assert_eq!(calls(&runner, "time"), 6, "bounded by the trial ceiling");
    // Second resolution: a validated cache hit, the runner is never called.
    let mut idle = Script::default();
    let again = resolve(
        &r,
        &caps(),
        Some(Tuning {
            budget: budget(),
            runner: &mut idle,
            key: key_for(r, caps()),
            cache: &cache,
        }),
    )
    .unwrap();
    assert_eq!(again.source, Source::Cache);
    assert_eq!(again.schedule, target);
    assert!(idle.log.borrow().is_empty());
    // A changed key (different driver) tunes again instead of trusting the old entry.
    let mut other = key_for(r, caps());
    other.driver_version += 1;
    let mut third = Script::default();
    let resolved = resolve(
        &r,
        &caps(),
        Some(Tuning {
            budget: TuneBudget {
                max_trials: 2,
                ..budget()
            },
            runner: &mut third,
            key: other,
            cache: &cache,
        }),
    )
    .unwrap();
    assert_eq!(resolved.source, Source::Tuned);
    assert_eq!(calls(&third, "time"), 2);
    // A key that does not describe the request is a caller error, not a silent mismatch.
    let wrong = key_for(Request { relu: false, ..r }, caps());
    let mut fourth = Script::default();
    assert!(
        resolve(
            &r,
            &caps(),
            Some(Tuning {
                budget: budget(),
                runner: &mut fourth,
                key: wrong,
                cache: &cache
            })
        )
        .is_err()
    );
    // An invalid budget refuses before any lookup or trial.
    let mut fifth = Script::default();
    assert!(
        resolve(
            &r,
            &caps(),
            Some(Tuning {
                budget: TuneBudget {
                    max_trials: 0,
                    ..budget()
                },
                runner: &mut fifth,
                key: key_for(r, caps()),
                cache: &cache
            })
        )
        .is_err()
    );
    assert!(fifth.log.borrow().is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_empty_search_resolves_to_the_heuristic_choice_and_leaves_no_cache_file() {
    let dir = temp_dir("empty-search");
    let cache = Cache::new(&dir);
    let r = request();
    let mut runner = Script {
        wrong: space(NumericMode::ExactF32, &caps())
            .iter()
            .map(Schedule::id)
            .collect(),
        ..Script::default()
    };
    let resolved = resolve(
        &r,
        &caps(),
        Some(Tuning {
            budget: budget(),
            runner: &mut runner,
            key: key_for(r, caps()),
            cache: &cache,
        }),
    )
    .unwrap();
    assert_eq!(resolved.source, Source::Heuristic);
    assert_eq!(resolved.schedule, select(&r, &caps()).unwrap().schedule);
    assert!(!dir.exists());
}
