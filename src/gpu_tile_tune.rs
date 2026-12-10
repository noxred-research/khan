//! Opt-in, bounded schedule tuning and its on-disk cache (P006-T04, K016-AC02/AC03).
//!
//! The deterministic heuristic of [`crate::gpu_tile_sched::select`] is the default and needs
//! nothing from this module. Tuning exists only when a caller passes an explicit
//! [`TuneBudget`] (every ceiling finite and positive) and a [`Runner`]; there is no
//! first-launch tuning. A tuning run:
//!
//! * walks a fixed candidate order (the heuristic's choice first, then its ranking, then the
//!   rest of the admissible space), skipping nothing silently: every candidate ends as a
//!   recorded [`Outcome`] (timed, wrong, unsupported, over a ceiling, or not attempted);
//! * validates each candidate against an independent expectation **before** it may be timed or
//!   cached, so a wrong schedule can never win;
//! * stops starting trials when the trial, host-time, compile-time, requested-byte or
//!   outstanding-job ceiling is reached. A host deadline cannot preempt a running GPU job: a
//!   trial that overruns the deadline is quarantined (its result is discarded and tuning stops);
//! * returns the heuristic's deterministic choice when no candidate wins.
//!
//! The cache binds a winner to everything that can change its meaning: the checked program,
//! shape, numeric mode, compiler pipeline and tools, target and device/driver identity and the
//! tuning protocol. Stale, malformed, hash-mismatched or no-longer-admissible entries are
//! rejected, never trusted.
use crate::gpu_tile_sched::{Decision, NumericMode, Request, Schedule, TargetCaps, select, space};
use crate::source::{Diagnostic, Span};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn refuse(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("E0518", message, Span::default())
}

/// Caller-supplied ceilings. Every field must be positive; there is no default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TuneBudget {
    pub max_trials: u32,
    pub max_host_time: Duration,
    pub max_compile_time: Duration,
    pub max_requested_bytes: u64,
    pub max_outstanding_jobs: u32,
}
impl TuneBudget {
    pub fn validate(&self) -> Result<(), Diagnostic> {
        if self.max_trials == 0
            || self.max_host_time.is_zero()
            || self.max_compile_time.is_zero()
            || self.max_requested_bytes == 0
            || self.max_outstanding_jobs == 0
        {
            return Err(refuse(
                "tuning needs finite positive trial, host-time, compile-time, requested-byte and outstanding-job ceilings",
            ));
        }
        Ok(())
    }
    fn record(&self) -> String {
        format!(
            "trials={}|host_ns={}|compile_ns={}|bytes={}|jobs={}",
            self.max_trials,
            self.max_host_time.as_nanos(),
            self.max_compile_time.as_nanos(),
            self.max_requested_bytes,
            self.max_outstanding_jobs
        )
    }
}

/// What the tuner needs from a device-backed (or test) implementation.
pub trait Runner {
    /// Bytes the trial of `schedule` would allocate on the device (operands, output, scratch).
    fn requested_bytes(&mut self, schedule: &Schedule) -> u64;
    /// Compile the schedule; the duration is the compile/assemble time charged to the budget.
    /// `Err` means the schedule is unsupported or failed to build (recorded, never fatal).
    fn compile(&mut self, schedule: &Schedule) -> Result<Duration, String>;
    /// Compare the schedule's result with an independent expectation (bit-exact for the exact
    /// mode, within the recorded tolerance for the mma modes). `Err` is a wrong result.
    fn validate(&mut self, schedule: &Schedule) -> Result<(), String>;
    /// Measured time of one invocation (median of the runner's own repetitions).
    fn time(&mut self, schedule: &Schedule) -> Result<Duration, String>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Validated and timed.
    Timed(Duration),
    /// Failed validation against the independent expectation; never timed, never cached.
    Wrong(String),
    /// Refused by the target, failed to compile, or failed to run.
    Unsupported(String),
    /// Requested more device bytes than the budget allows; not run.
    OverRequestedBytes(u64),
    /// Finished, but after the host deadline: quarantined, result discarded.
    OverHostTime,
    /// Not started because a ceiling had already been reached.
    NotAttempted(StopReason),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    Trials,
    HostTime,
    CompileTime,
}
impl StopReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Trials => "trial-ceiling",
            Self::HostTime => "host-time-ceiling",
            Self::CompileTime => "compile-time-ceiling",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trial {
    pub schedule: Schedule,
    pub outcome: Outcome,
    pub compile_time: Duration,
    pub host_time: Duration,
}
#[derive(Clone, Debug)]
pub struct TuneReport {
    pub heuristic: Decision,
    pub trials: Vec<Trial>,
    /// The fastest validated schedule, when one exists.
    pub winner: Option<(Schedule, Duration)>,
    /// What to run: the winner, else the heuristic's deterministic choice.
    pub chosen: Schedule,
    pub stopped: Option<StopReason>,
    pub total_host_time: Duration,
    pub total_compile_time: Duration,
}

/// Candidate order: the heuristic's choice, its ranked alternatives, then every other
/// admissible schedule of the mode in space order, each exactly once.
pub fn candidate_order(decision: &Decision, caps: &TargetCaps) -> Vec<Schedule> {
    let mut order = vec![decision.schedule];
    for schedule in decision
        .ranked
        .iter()
        .copied()
        .chain(space(decision.request.mode, caps))
    {
        if !order.contains(&schedule) {
            order.push(schedule);
        }
    }
    order
}

/// Search the candidate order within `budget`. Always returns a report; failure to find a
/// winner is a valid outcome whose `chosen` is the heuristic's deterministic schedule.
pub fn tune(
    request: &Request,
    caps: &TargetCaps,
    budget: &TuneBudget,
    runner: &mut dyn Runner,
) -> Result<TuneReport, Diagnostic> {
    budget.validate()?;
    let heuristic = select(request, caps)?;
    let candidates = candidate_order(&heuristic, caps);
    let started = Instant::now();
    let mut trials: Vec<Trial> = Vec::new();
    let mut total_compile = Duration::ZERO;
    let mut stopped = None;
    let mut best: Option<(Schedule, Duration)> = None;
    let mut attempted = 0u32;
    for schedule in candidates {
        let elapsed = started.elapsed();
        let stop = if stopped.is_some() {
            stopped
        } else if attempted >= budget.max_trials {
            Some(StopReason::Trials)
        } else if elapsed >= budget.max_host_time {
            Some(StopReason::HostTime)
        } else if total_compile >= budget.max_compile_time {
            Some(StopReason::CompileTime)
        } else {
            None
        };
        if let Some(reason) = stop {
            stopped = Some(reason);
            trials.push(Trial {
                schedule,
                outcome: Outcome::NotAttempted(reason),
                compile_time: Duration::ZERO,
                host_time: Duration::ZERO,
            });
            continue;
        }
        let bytes = runner.requested_bytes(&schedule);
        if bytes > budget.max_requested_bytes {
            trials.push(Trial {
                schedule,
                outcome: Outcome::OverRequestedBytes(bytes),
                compile_time: Duration::ZERO,
                host_time: Duration::ZERO,
            });
            continue;
        }
        attempted += 1;
        let trial_started = Instant::now();
        let remaining = budget.max_host_time.saturating_sub(elapsed);
        let mut compile_time = Duration::ZERO;
        let outcome = match schedule.check(caps) {
            Err(refusal) => Outcome::Unsupported(refusal.message),
            Ok(_) => match runner.compile(&schedule) {
                Err(why) => Outcome::Unsupported(why),
                Ok(spent) => {
                    compile_time = spent;
                    total_compile += spent;
                    match runner.validate(&schedule) {
                        Err(why) => Outcome::Wrong(why),
                        Ok(()) => match runner.time(&schedule) {
                            Err(why) => Outcome::Unsupported(why),
                            Ok(time) => Outcome::Timed(time),
                        },
                    }
                }
            },
        };
        let host_time = trial_started.elapsed();
        // A running GPU job cannot be preempted: an overrunning trial is quarantined.
        let outcome = if host_time > remaining && matches!(outcome, Outcome::Timed(_)) {
            stopped = Some(StopReason::HostTime);
            Outcome::OverHostTime
        } else {
            outcome
        };
        if let Outcome::Timed(time) = &outcome
            && best.is_none_or(|(_, current)| *time < current)
        {
            best = Some((schedule, *time));
        }
        trials.push(Trial {
            schedule,
            outcome,
            compile_time,
            host_time,
        });
    }
    let chosen = best.map_or(heuristic.schedule, |(schedule, _)| schedule);
    Ok(TuneReport {
        heuristic,
        trials,
        winner: best,
        chosen,
        stopped,
        total_host_time: started.elapsed(),
        total_compile_time: total_compile,
    })
}

// ------------------------------------------------------------------ cache identity

/// Revision of the schedule spaces, scoring, kernel emitters, numeric contract and fault-key
/// contract. Bump it with any change that can alter what a cached schedule means.
pub const SCHEDULE_REVISION: &str = "khan-tile-schedules-v1";

/// Everything a cached winner is bound to (spec: "Cache identity").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TuneKey {
    pub schedule_revision: String,
    /// `CheckedTile::structure_identity` of the program.
    pub program_structure: String,
    pub request: Request,
    /// Compiler pipeline and tools: crate version, `llc` and `ptxas` versions and SHA-256.
    pub compiler: String,
    pub caps: TargetCaps,
    pub device_name: String,
    pub compute_capability: (i32, i32),
    pub driver_version: i32,
    /// Tuning protocol: the validation corpus and timing method the runner applies.
    pub protocol: String,
}
impl TuneKey {
    fn value(&self) -> Value {
        let s = &self.request.shape;
        json!({
            "schedule_revision": self.schedule_revision,
            "program_structure": self.program_structure,
            "shape": [s.rank, s.batch, s.m, s.k, s.n],
            "relu": self.request.relu,
            "right_transposed": self.request.right_transposed,
            "numeric_mode": self.request.mode.as_str(),
            "compiler": self.compiler,
            "architecture": self.caps.architecture.name(),
            "cp_async": self.caps.cp_async,
            "mma_m16n8k16": self.caps.mma_m16n8k16,
            "max_threads_per_block": self.caps.max_threads_per_block,
            "max_shared_bytes_per_block": self.caps.max_shared_bytes_per_block,
            "multiprocessors": self.caps.multiprocessors,
            "device_name": self.device_name,
            "compute_capability": [self.compute_capability.0, self.compute_capability.1],
            "driver_version": self.driver_version,
            "protocol": self.protocol,
        })
    }
    /// Canonical text (`serde_json` object keys are sorted).
    pub fn canonical(&self) -> String {
        self.value().to_string()
    }
    pub fn digest(&self) -> String {
        crate::digest::sha256_hex(self.canonical().as_bytes())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lookup {
    Hit {
        schedule: Schedule,
        timing: Duration,
    },
    /// No entry for this key.
    Miss,
    Rejected(Rejection),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rejection {
    Unreadable,
    Malformed,
    /// The recorded payload digest does not match the content.
    HashMismatch,
    /// Written by another schema or schedule revision.
    Stale,
    /// The entry's key is not the requested key (renamed or colliding file).
    KeyMismatch,
    /// The recorded schedule is not in the mode's current space.
    UnknownSchedule,
    /// The schedule no longer passes the target admission check.
    NotAdmissible,
}

pub struct Cache {
    directory: PathBuf,
}
impl Cache {
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
        }
    }
    pub fn path(&self, key: &TuneKey) -> PathBuf {
        self.directory.join(format!("{}.json", key.digest()))
    }
    /// Look the key up. Every hit is revalidated: schema/revision, payload digest, exact key,
    /// presence in the current schedule space and target admission.
    pub fn lookup(&self, key: &TuneKey) -> Lookup {
        let path = self.path(key);
        let text = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Lookup::Miss,
            Err(_) => return Lookup::Rejected(Rejection::Unreadable),
        };
        let Ok(mut entry) = serde_json::from_slice::<Value>(&text) else {
            return Lookup::Rejected(Rejection::Malformed);
        };
        let Some(object) = entry.as_object_mut() else {
            return Lookup::Rejected(Rejection::Malformed);
        };
        let Some(Value::String(recorded)) = object.remove("payload_sha256") else {
            return Lookup::Rejected(Rejection::Malformed);
        };
        if crate::digest::sha256_hex(Value::Object(object.clone()).to_string().as_bytes())
            != recorded
        {
            return Lookup::Rejected(Rejection::HashMismatch);
        }
        if object.get("schema") != Some(&json!(1))
            || object.get("schedule_revision") != Some(&json!(SCHEDULE_REVISION))
        {
            return Lookup::Rejected(Rejection::Stale);
        }
        if object.get("key") != Some(&key.value()) {
            return Lookup::Rejected(Rejection::KeyMismatch);
        }
        let (Some(Value::String(id)), Some(Value::Number(timing))) =
            (object.get("schedule"), object.get("timing_ns"))
        else {
            return Lookup::Rejected(Rejection::Malformed);
        };
        let Some(timing) = timing.as_u64() else {
            return Lookup::Rejected(Rejection::Malformed);
        };
        let Some(schedule) = space(key.request.mode, &key.caps)
            .into_iter()
            .chain([Schedule::Baseline8x8])
            .find(|s| s.id() == *id)
        else {
            return Lookup::Rejected(Rejection::UnknownSchedule);
        };
        if schedule.numeric() != key.request.mode || schedule.check(&key.caps).is_err() {
            return Lookup::Rejected(Rejection::NotAdmissible);
        }
        Lookup::Hit {
            schedule,
            timing: Duration::from_nanos(timing),
        }
    }
    /// Cache a tuning result. Only a validated, timed winner can be stored; a report without
    /// one (no candidate validated, or the ceilings stopped before any did) is refused.
    pub fn store(&self, key: &TuneKey, report: &TuneReport) -> Result<PathBuf, Diagnostic> {
        let Some((schedule, timing)) = report.winner else {
            return Err(refuse(
                "nothing to cache: no candidate validated and was timed within the budget",
            ));
        };
        let trials: Vec<Value> = report
            .trials
            .iter()
            .map(|t| {
                json!({
                    "schedule": t.schedule.id(),
                    "outcome": match &t.outcome {
                        Outcome::Timed(d) => format!("timed:{}", d.as_nanos()),
                        Outcome::Wrong(w) => format!("wrong:{w}"),
                        Outcome::Unsupported(w) => format!("unsupported:{w}"),
                        Outcome::OverRequestedBytes(b) => format!("over-requested-bytes:{b}"),
                        Outcome::OverHostTime => "over-host-time".to_string(),
                        Outcome::NotAttempted(r) => format!("not-attempted:{}", r.as_str()),
                    },
                })
            })
            .collect();
        let mut entry = json!({
            "schema": 1,
            "schedule_revision": SCHEDULE_REVISION,
            "key": key.value(),
            "key_digest": key.digest(),
            "schedule": schedule.id(),
            "timing_ns": timing.as_nanos() as u64,
            "heuristic_choice": report.heuristic.schedule.id(),
            "trials": trials,
        });
        let payload = crate::digest::sha256_hex(entry.to_string().as_bytes());
        entry["payload_sha256"] = json!(payload);
        std::fs::create_dir_all(&self.directory).map_err(|e| refuse(e.to_string()))?;
        let path = self.path(key);
        let temporary = path.with_extension("json.tmp");
        std::fs::write(&temporary, serde_json::to_vec_pretty(&entry).unwrap())
            .and_then(|()| std::fs::rename(&temporary, &path))
            .map_err(|e| refuse(e.to_string()))?;
        Ok(path)
    }
}

// ------------------------------------------------------------------ resolution

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The deterministic heuristic: no file, device or network was consulted.
    Heuristic,
    Cache,
    Tuned,
}
#[derive(Clone, Debug)]
pub struct Resolved {
    pub schedule: Schedule,
    pub source: Source,
    pub heuristic: Decision,
}
/// Explicit opt-in to tuning: budget, runner and the cache key (with its cache).
pub struct Tuning<'a> {
    pub budget: TuneBudget,
    pub runner: &'a mut dyn Runner,
    pub key: TuneKey,
    pub cache: &'a Cache,
}
/// Choose a schedule. With `tuning == None` this is exactly [`select`]: no cache read, no
/// hardware, no network (K016-AC01). With tuning opted in, a validated cache hit is used;
/// otherwise a bounded search runs and a validated winner is cached. Either way a failed or
/// empty search yields the heuristic's schedule.
pub fn resolve(
    request: &Request,
    caps: &TargetCaps,
    tuning: Option<Tuning<'_>>,
) -> Result<Resolved, Diagnostic> {
    let heuristic = select(request, caps)?;
    let Some(tuning) = tuning else {
        return Ok(Resolved {
            schedule: heuristic.schedule,
            source: Source::Heuristic,
            heuristic,
        });
    };
    tuning.budget.validate()?;
    if tuning.key.request != *request || tuning.key.caps != *caps {
        return Err(refuse(
            "tuning cache key does not describe this request and target",
        ));
    }
    if let Lookup::Hit { schedule, .. } = tuning.cache.lookup(&tuning.key) {
        return Ok(Resolved {
            schedule,
            source: Source::Cache,
            heuristic,
        });
    }
    let report = tune(request, caps, &tuning.budget, tuning.runner)?;
    if report.winner.is_some() {
        tuning.cache.store(&tuning.key, &report)?;
    }
    let source = if report.winner.is_some() {
        Source::Tuned
    } else {
        Source::Heuristic
    };
    Ok(Resolved {
        schedule: report.chosen,
        source,
        heuristic,
    })
}

impl TuneBudget {
    /// Canonical text of the ceilings, for retained receipts.
    pub fn canonical(&self) -> String {
        self.record()
    }
}
/// The exact mode name, for receipts that name the mode a key was built for.
pub fn mode_name(mode: NumericMode) -> &'static str {
    mode.as_str()
}
/// Path helper for tests and tools.
pub fn cache_file_name(key: &TuneKey) -> String {
    format!("{}.json", key.digest())
}
#[allow(dead_code)]
fn _assert_path(_: &Path) {}
