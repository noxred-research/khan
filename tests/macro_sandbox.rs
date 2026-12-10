//! Exercises the actual bubblewrap sandbox, the actual `khan-macro-worker`
//! binary and a throwaway probe compiled from this file's source. Nothing here
//! models the sandbox: a denial is only counted when a real process observed it.
#![cfg(all(target_os = "linux", target_env = "gnu"))]
use khan::{
    digest::sha256_hex,
    eval::{RunLimits, Value, execute},
    macros::{
        DeclaredInput, Execution, ExpandRequest, ExpansionCache, InputKind, MacroLimits,
        SandboxObservation, compile_expansion, expand,
        host::{
            ExitKind, IsolatedExpander, ReviewedBinary, Sandbox, SandboxLimits, WorkerReview,
            capture_input, inspect_binary, inspect_worker, install_worker_seccomp,
        },
        wire::{encode_cache_entry, request_digest},
    },
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{LazyLock, Mutex, MutexGuard},
    time::{Duration, Instant},
};

const WORKER: &str = env!("CARGO_BIN_EXE_khan-macro-worker");

/// Sandboxes are observed through host-wide process listings; run them one at a time.
fn serial() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn bwrap() -> ReviewedBinary {
    let path = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .chain([PathBuf::from("/usr/bin")])
        .map(|d| d.join("bwrap"))
        .find(|p| p.is_file())
        .expect("bwrap is required for the sandbox tests");
    inspect_binary(&path).unwrap()
}

fn expander(limits: SandboxLimits) -> IsolatedExpander {
    IsolatedExpander::new(bwrap(), inspect_worker(Path::new(WORKER)).unwrap(), limits).unwrap()
}

fn request(source: &str) -> ExpandRequest {
    ExpandRequest::new(
        "sandbox.kh",
        source,
        &sha256_hex(b"khan-macro-test-compiler"),
    )
}

const PROGRAM: &str = "comptime { fn triple(x i64) -> i64 { x 3 * } }\n\
                       macro scaled { ( $x:int ) => { $x $eval(triple $x) + } }\n\
                       fn answer() -> i64 { scaled!(14) }";

fn run_answer(expansion: &khan::macros::Expansion, request: &ExpandRequest) -> i64 {
    let program = compile_expansion(expansion, request).unwrap();
    match execute(&program, "answer", vec![], &RunLimits::default())
        .unwrap()
        .values
        .as_slice()
    {
        [Value::I64(v)] => *v,
        other => panic!("unexpected values {other:?}"),
    }
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("khan-macro-sandbox-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sandbox_processes() -> Vec<String> {
    fs::read_dir("/proc")
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .bytes()
                .all(|b| b.is_ascii_digit())
        })
        .filter_map(|e| fs::read(e.path().join("cmdline")).ok())
        .filter(|c| c.split(|b| *b == 0).next() == Some(b"/khan-worker"))
        .map(|c| String::from_utf8_lossy(&c).into_owned())
        .collect()
}

fn assert_cleaned_up() {
    for _ in 0..80 {
        if sandbox_processes().is_empty() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!(
        "sandbox processes survived cleanup: {:?}",
        sandbox_processes()
    );
}

// --- the actual worker ------------------------------------------------------

#[test]
fn isolated_expansion_equals_in_process_expansion_and_feeds_the_compiler() {
    let _guard = serial();
    let req = request(PROGRAM);
    let isolated = expander(SandboxLimits::default()).expand(&req).unwrap();
    let local = expand(&req).unwrap();
    assert_eq!(isolated.expanded(), local.expanded());
    assert_eq!(isolated.map(), local.map());
    assert_eq!(isolated.expansion_records(), local.expansion_records());
    assert!(
        local.derives_same_as(&isolated.to_untrusted()),
        "only the observed execution context may differ"
    );
    assert_eq!(local.manifest().execution, Execution::InProcess);
    assert_eq!(run_answer(&isolated, &req), 14 + 14 * 3);

    let Execution::Sandbox(observed) = &isolated.manifest().execution else {
        panic!("sandboxed expansion must carry the host's observation");
    };
    for name in ["ipc", "mnt", "net", "pid", "uts"] {
        let (_, host, sandbox) = observed
            .namespaces
            .iter()
            .find(|(n, _, _)| n == name)
            .unwrap_or_else(|| panic!("namespace {name} not observed"));
        assert_ne!(host, sandbox, "{name} namespace was shared with the host");
    }
    let reported: std::collections::BTreeMap<_, _> =
        observed.worker_reported.iter().cloned().collect();
    assert_eq!(reported["seccomp_mode"], 2);
    assert_eq!(reported["no_new_privs"], 1);
    assert_eq!(
        reported["inherited_fds_open"], 0,
        "inherited descriptors must be closed"
    );
    assert_eq!(reported["rlimit_fsize"], 0);
    assert_eq!(reported["rlimit_core"], 0);
    assert_eq!(reported["rlimit_nofile"], SandboxLimits::default().max_fds);
    assert!(!observed.worker_dependencies.is_empty());
    let text = isolated.manifest_text();
    assert!(text.contains("os-isolation observed-bwrap"), "{text}");
    assert!(text.contains(&format!("worker-sha256 {}", observed.worker_sha256)));
    assert_cleaned_up();
}

#[test]
fn worker_budget_and_grammar_errors_are_the_deterministic_in_process_errors() {
    let _guard = serial();
    let forever =
        "macro forever { ( $x:tt ) => { forever!($x) } }\nfn answer() -> i64 { forever!(1) }";
    let mut req = request(forever);
    req.limits.max_expansion_depth = 8;
    let expected = expand(&req).unwrap_err();
    let got = expander(SandboxLimits::default()).expand(&req).unwrap_err();
    assert_eq!(got, expected);
    assert_eq!((got.code, got.budget), ("MX104", Some("expansion-depth")));
    let bad = request("fn answer() -> i64 { nope!(1) }");
    assert_eq!(
        expander(SandboxLimits::default())
            .expand(&bad)
            .unwrap_err()
            .code,
        "MX002"
    );
}

#[test]
fn declared_inputs_cross_the_boundary_only_as_pinned_bytes() {
    let _guard = serial();
    let source = "macro ten { () => { $include(ten) } }\nfn answer() -> i64 { ten!() }";
    let bytes = b"7 3 +";
    let mut req = request(source);
    req.inputs = vec![
        DeclaredInput::new("ten", InputKind::Tokens, &sha256_hex(bytes), bytes.to_vec()).unwrap(),
    ];
    let isolated = expander(SandboxLimits::default()).expand(&req).unwrap();
    assert_eq!(run_answer(&isolated, &req), 10);
    // An undeclared name has nothing to read: the worker has no filesystem to fall back on.
    let mut undeclared =
        request("macro s { () => { $include(secret) } }\nfn answer() -> i64 { s!() }");
    undeclared.inputs = req.inputs.clone();
    assert_eq!(
        expander(SandboxLimits::default())
            .expand(&undeclared)
            .unwrap_err()
            .code,
        "MX203"
    );
    assert_cleaned_up();
}

#[test]
fn captured_files_are_pinned_relative_nofollow_regular_and_bounded() {
    let root = scratch("capture");
    let outside = scratch("capture-outside");
    fs::create_dir_all(root.join("inputs")).unwrap();
    fs::write(root.join("inputs/a.kh"), b"7 3 +").unwrap();
    fs::write(outside.join("secret.kh"), b"1 1 +").unwrap();
    std::os::unix::fs::symlink(outside.join("secret.kh"), root.join("inputs/link.kh")).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("inputs/dir")).unwrap();
    let pin = sha256_hex(b"7 3 +");
    let ok = capture_input(&root, "inputs/a.kh", "a", InputKind::Tokens, &pin, 1024).unwrap();
    assert_eq!(ok.bytes, b"7 3 +");
    for (path, why) in [
        ("inputs/link.kh", "symlinked leaf"),
        ("inputs/dir/secret.kh", "symlinked directory"),
        ("../x", "parent traversal"),
        ("inputs/../inputs/a.kh", "embedded parent traversal"),
        ("/etc/passwd", "absolute path"),
        ("inputs//a.kh", "empty component"),
        ("inputs", "directory"),
        ("", "empty path"),
    ] {
        let error = capture_input(&root, path, "a", InputKind::Tokens, &pin, 1024).expect_err(why);
        assert_eq!(error.code, "MX205", "{why}: {error}");
    }
    assert_eq!(
        capture_input(&root, "inputs/a.kh", "a", InputKind::Tokens, &pin, 3)
            .unwrap_err()
            .code,
        "MX205"
    );
    // Content that changed after pinning is drift, not a different valid input.
    fs::write(root.join("inputs/a.kh"), b"7 4 +").unwrap();
    assert_eq!(
        capture_input(&root, "inputs/a.kh", "a", InputKind::Tokens, &pin, 1024)
            .unwrap_err()
            .code,
        "MX201"
    );
    // A FIFO would block a naive reader; it is refused as non-regular.
    let fifo = root.join("inputs/pipe");
    let c = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    let started = Instant::now();
    assert_eq!(
        capture_input(&root, "inputs/pipe", "a", InputKind::Tokens, &pin, 1024)
            .unwrap_err()
            .code,
        "MX205"
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    fs::remove_dir_all(&root).unwrap();
    fs::remove_dir_all(&outside).unwrap();
}

#[test]
fn reviewed_identities_are_enforced_and_unsupported_sandboxes_never_run_unconfined() {
    let _guard = serial();
    let req = request("fn answer() -> i64 { 1 }");
    let good_worker = inspect_worker(Path::new(WORKER)).unwrap();
    let limits = SandboxLimits::default();
    let build =
        |b: ReviewedBinary, w: WorkerReview| IsolatedExpander::new(b, w, limits.clone()).unwrap();

    let mut wrong_worker = good_worker.clone();
    wrong_worker.binary.sha256 = sha256_hex(b"not the reviewed worker");
    assert_eq!(
        build(bwrap(), wrong_worker).expand(&req).unwrap_err().code,
        "MX602"
    );

    let mut wrong_dependency = good_worker.clone();
    wrong_dependency.dependencies[0].1 = sha256_hex(b"substituted library");
    assert_eq!(
        build(bwrap(), wrong_dependency)
            .expand(&req)
            .unwrap_err()
            .code,
        "MX602"
    );

    let mut missing_dependency = good_worker.clone();
    missing_dependency.dependencies.pop();
    assert_eq!(
        build(bwrap(), missing_dependency)
            .expand(&req)
            .unwrap_err()
            .code,
        "MX602"
    );

    let mut wrong_bwrap = bwrap();
    wrong_bwrap.sha256 = sha256_hex(b"not bwrap");
    assert_eq!(
        build(wrong_bwrap, good_worker.clone())
            .expand(&req)
            .unwrap_err()
            .code,
        "MX602"
    );

    // A modified copy of the worker does not match the reviewed digest.
    let dir = scratch("modified");
    let copy = dir.join("khan-macro-worker");
    let mut bytes = fs::read(WORKER).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    fs::write(&copy, bytes).unwrap();
    let mut forged = good_worker.clone();
    forged.binary.path = copy;
    assert_eq!(
        build(bwrap(), forged).expand(&req).unwrap_err().code,
        "MX602"
    );
    fs::remove_dir_all(&dir).unwrap();

    // No bwrap: an explicit, observable unsupported error. Nothing is executed.
    let missing = ReviewedBinary {
        path: PathBuf::from("/nonexistent/bwrap"),
        sha256: sha256_hex(b"x"),
    };
    assert_eq!(
        build(missing, good_worker).expand(&req).unwrap_err().code,
        "MX601"
    );
}

#[test]
fn real_worker_infinite_loops_are_killed_by_cpu_and_wall_budgets_and_cleaned_up() {
    let _guard = serial();
    let spin = "comptime { fn spin(x i64) -> i64 { x while { dup 0 >= } { 1 + } } }\n\
                macro m { () => { $eval(spin 0) } }\nfn answer() -> i64 { m!() }";
    let mut req = request(spin);
    // Lift the logical budget so only the operating-system budgets can stop it.
    req.limits = MacroLimits {
        eval_steps: usize::MAX / 2,
        ..MacroLimits::default()
    };
    let cpu = SandboxLimits {
        cpu_ms: 1000,
        wall_ms: 15_000,
        ..SandboxLimits::default()
    };
    let started = Instant::now();
    let error = expander(cpu).expand(&req).unwrap_err();
    assert_eq!(
        (error.code, error.budget),
        ("MX611", Some("cpu-time")),
        "{error}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(12),
        "{:?}",
        started.elapsed()
    );
    assert_cleaned_up();

    let wall = SandboxLimits {
        cpu_ms: 60_000,
        wall_ms: 700,
        cleanup_ms: 2000,
        ..SandboxLimits::default()
    };
    let started = Instant::now();
    let error = expander(wall).expand(&req).unwrap_err();
    assert_eq!(
        (error.code, error.budget),
        ("MX610", Some("wall-time")),
        "{error}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "parent must not hang: {:?}",
        started.elapsed()
    );
    assert_cleaned_up();
}

#[test]
fn failed_workers_publish_no_cache_entry_and_committed_entries_survive() {
    let _guard = serial();
    let dir = scratch("cache");
    let cache = ExpansionCache::open(&dir).unwrap();
    let req = request(PROGRAM);
    let ex = expander(SandboxLimits::default());
    let first = cache.get_or_expand(&req, |r| ex.expand(r)).unwrap();
    assert!(matches!(first.manifest().execution, Execution::Sandbox(_)));
    let committed: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(committed.len(), 1);
    let bytes = fs::read(dir.join(&committed[0])).unwrap();
    // A hit is verified by rerunning the pinned worker; its claim is that fresh run's.
    let hit = cache.get_or_expand(&req, |r| ex.expand(r)).unwrap();
    assert!(hit.manifest().from_cache);
    assert!(matches!(hit.manifest().execution, Execution::Sandbox(_)));

    let mut failing = request("macro f { ( $x:tt ) => { f!($x) } }\nfn answer() -> i64 { f!(1) }");
    failing.limits.max_expansion_depth = 4;
    assert_eq!(
        cache
            .get_or_expand(&failing, |r| ex.expand(r))
            .unwrap_err()
            .code,
        "MX104"
    );
    let mut slow = request(
        "comptime { fn spin(x i64) -> i64 { x while { dup 0 >= } { 1 + } } }\nmacro m { () => { $eval(spin 0) } }\nfn answer() -> i64 { m!() }",
    );
    slow.limits.eval_steps = usize::MAX / 2;
    let killer = expander(SandboxLimits {
        wall_ms: 500,
        cpu_ms: 60_000,
        ..SandboxLimits::default()
    });
    assert_eq!(
        cache
            .get_or_expand(&slow, |r| killer.expand(r))
            .unwrap_err()
            .code,
        "MX610"
    );
    let after: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(
        after, committed,
        "no entry, temporary or quarantine file may appear"
    );
    assert_eq!(fs::read(dir.join(&committed[0])).unwrap(), bytes);
    assert_cleaned_up();
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn forged_or_stale_cache_cannot_be_classified_observed_while_a_fresh_host_run_can() {
    let _guard = serial();
    let dir = scratch("claim");
    let cache = ExpansionCache::open(&dir).unwrap();
    let req = request(PROGRAM);
    let honest = expand(&req).unwrap();
    let mut forged = honest.to_untrusted();
    forged.manifest.execution = Execution::Sandbox(SandboxObservation {
        bwrap_sha256: sha256_hex(b"bwrap"),
        worker_sha256: sha256_hex(b"worker"),
        worker_dependencies: Vec::new(),
        namespaces: vec![("net".into(), 1, 2), ("pid".into(), 3, 4)],
        limits: vec![("wall_ms".into(), 1)],
        worker_reported: vec![("seccomp_mode".into(), 2)],
        cpu_ms_used: 1,
        wall_ms_used: 1,
    });
    let entry = dir.join(format!("{}.kmx", request_digest(&req).unwrap()));
    fs::write(&entry, encode_cache_entry(&req, &forged).unwrap()).unwrap();
    // Loading downgrades the historical claim; an in-process producer reports none.
    assert_eq!(
        cache.get(&req).unwrap().unwrap().manifest.execution,
        Execution::InProcess
    );
    let served = cache.get_or_expand(&req, expand).unwrap();
    let text = served.manifest_text();
    assert!(
        text.contains("os-isolation none") && !text.contains("observed-bwrap"),
        "{text}"
    );
    // Only a fresh run of the pinned worker through the real sandbox is observed.
    let ex = expander(SandboxLimits::default());
    let observed = cache.get_or_expand(&req, |r| ex.expand(r)).unwrap();
    assert!(observed.manifest().from_cache);
    assert!(
        observed
            .manifest_text()
            .contains("os-isolation observed-bwrap")
    );
    let Execution::Sandbox(real) = &observed.manifest().execution else {
        panic!("fresh isolated run must be observed");
    };
    assert_ne!(real.worker_sha256, sha256_hex(b"worker"));
    assert!(
        real.namespaces
            .iter()
            .all(|(_, host, sandbox)| host != sandbox)
    );
    assert_cleaned_up();
    fs::remove_dir_all(&dir).unwrap();
}

// --- adversarial probe ------------------------------------------------------

const PROBE: &str = r#"
use std::io::{Read, Write};
extern "C" {
    fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    fn fork() -> i32;
    fn getpid() -> i32;
    fn syscall(number: i64, ...) -> i64;
    fn prctl(option: i32, a2: u64, a3: u64, a4: u64, a5: u64) -> i32;
    fn socket(domain: i32, kind: i32, protocol: i32) -> i32;
    fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, offset: i64) -> *mut u8;
    fn setrlimit(resource: i32, limit: *const [u64; 2]) -> i32;
    fn getrlimit(resource: i32, limit: *mut [u64; 2]) -> i32;
    fn signal(signal: i32, handler: usize) -> usize;
    fn __errno_location() -> *mut i32;
}
fn errno_name() -> String {
    match unsafe { *__errno_location() } {
        1 => "EPERM".into(), 2 => "ENOENT".into(), 9 => "EBADF".into(), 12 => "ENOMEM".into(),
        13 => "EACCES".into(), 22 => "EINVAL".into(), 26 => "ETXTBSY".into(), 30 => "EROFS".into(),
        38 => "ENOSYS".into(), 101 => "ENETUNREACH".into(), other => format!("errno{other}"),
    }
}
fn outcome(ok: bool) -> String { if ok { "ok".into() } else { errno_name() } }
fn sleep_forever() -> ! {
    loop { std::thread::sleep(std::time::Duration::from_secs(3600)); }
}
fn main() {
    let mut input = Vec::new();
    std::io::stdin().read_to_end(&mut input).unwrap();
    if input.starts_with(b"KMXWRK") {
        print!("garbage that is not a response frame");
        return;
    }
    match String::from_utf8_lossy(&input).trim() {
        "survey" => {
            let ambient = std::env::vars_os().any(|(name, value)| name != "PWD" || value != "/");
            println!("ambient_environment={ambient}");
            let open = (3..1024).filter(|fd| unsafe { fcntl(*fd, 1) } != -1).count();
            println!("open_fds={open}");
            for path in ["/etc/passwd", "/etc/hostname", "/proc/self/environ", "/proc/1/cmdline",
                         "/data", "/home", "/tmp", "/usr", "/root", "/dev/null", "/sys", "/run"] {
                println!("visible:{path}={}", std::fs::metadata(path).is_ok());
            }
            let mut names: Vec<String> = std::fs::read_dir("/")
                .map(|d| d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect())
                .unwrap_or_default();
            names.sort();
            println!("root={}", names.join(","));
            println!("write_root={}", std::fs::File::create("/x").is_ok());
            println!("write_tmp={}", std::fs::File::create("/tmp/x").is_ok());
            println!("pid={}", unsafe { getpid() });
            let t = std::time::Duration::from_millis(400);
            for addr in ["127.0.0.1:9", "1.1.1.1:53", "[::1]:9"] {
                let a: std::net::SocketAddr = addr.parse().unwrap();
                println!("tcp:{addr}={}", std::net::TcpStream::connect_timeout(&a, t).is_ok());
            }
            let udp = std::net::UdpSocket::bind("0.0.0.0:0");
            println!("udp_send={}", udp.and_then(|s| s.send_to(b"x", "1.1.1.1:53")).is_ok());
            println!("exec_sh={}", Command::new("/bin/sh").arg("-c").arg("true").status().is_ok());
            println!("exec_self={}", Command::new("/khan-worker").arg("survey").status().is_ok());
        }
        "cpu" => loop { std::hint::black_box(1u64); },
        "cpu-ignore-xcpu" => {
            unsafe { signal(24, 1) };
            loop { std::hint::black_box(1u64); }
        }
        "policy" => {
            // This program never installs a filter or sets no_new_privs itself.
            println!("no_new_privs={}", unsafe { prctl(39, 0, 0, 0, 0) });
            println!("seccomp_mode={}", unsafe { prctl(21, 0, 0, 0, 0) });
        }
        "fs-attacks" => {
            use std::os::unix::fs::OpenOptionsExt;
            let read = |path: &str| outcome(std::fs::File::open(path).is_ok());
            for path in ["/etc/passwd", "/etc/shadow", "/proc/self/mem", "/dev/mem", "/dev/kmsg", "/sys/kernel/notes", "/home", "/root/.ssh"] {
                println!("read:{path}={}", read(path));
            }
            let write = |path: &str| outcome(std::fs::OpenOptions::new().write(true).create(true).mode(0o600).open(path).is_ok());
            for path in ["/x", "/tmp/x", "/etc/khan-hostile", "/khan-worker", "/dev/null", "/proc/self/oom_score_adj"] {
                println!("write:{path}={}", write(path));
            }
            println!("mkdir={}", outcome(std::fs::create_dir("/d").is_ok()));
            println!("unlink={}", outcome(std::fs::remove_file("/khan-worker").is_ok()));
            println!("symlink={}", outcome(std::os::unix::fs::symlink("/etc/passwd", "/link").is_ok()));
            println!("rename={}", outcome(std::fs::rename("/khan-worker", "/other").is_ok()));
        }
        "net-socket" => {
            let fd = unsafe { socket(2, 1, 0) };
            println!("socket={}", if fd >= 0 { "created".to_owned() } else { errno_name() });
            let t = std::time::Duration::from_millis(300);
            let a: std::net::SocketAddr = "127.0.0.1:9".parse().unwrap();
            println!("connect={}", outcome(std::net::TcpStream::connect_timeout(&a, t).is_ok()));
        }
        "fork-bomb" => loop { unsafe { fork() }; },
        "vfork" => unsafe { syscall(58); },
        "clone3" => unsafe { syscall(435, 0u64, 0u64); },
        "ptrace" => unsafe { syscall(101, 0u64, 0u64, 0u64, 0u64); },
        "unshare" => unsafe { syscall(272, 0x1000_0000u64); },
        "mount" => unsafe { syscall(165, 0u64, 0u64, 0u64, 0u64, 0u64); },
        "io_uring" => unsafe { syscall(425, 1u32, 0u64); },
        "bpf" => unsafe { syscall(321, 0u64, 0u64, 0u64); },
        "raise-limits" => {
            for (name, resource) in [("cpu", 0), ("as", 9), ("nofile", 7), ("core", 4)] {
                let mut current = [0u64; 2];
                unsafe { getrlimit(resource, &mut current) };
                let raised = [current[1].saturating_add(1), current[1].saturating_add(1)];
                println!("raise:{name}={}", outcome(unsafe { setrlimit(resource, &raised) } == 0));
            }
        }
        "disable-seccomp" => {
            println!("disable={}", outcome(unsafe { prctl(22, 0, 0, 0, 0) } == 0));
            println!("mode_after={}", unsafe { prctl(21, 0, 0, 0, 0) });
            std::io::stdout().flush().unwrap();
            let _ = unsafe { socket(2, 1, 0) };
            println!("socket_after_disable_attempt=survived");
        }
        "mmap-huge" => {
            let region = unsafe { mmap(std::ptr::null_mut(), 8usize << 30, 3, 0x22, -1, 0) };
            println!("mmap={}", if region as usize == usize::MAX { errno_name() } else { "mapped".to_owned() });
        }
        "sleep" => sleep_forever(),
        "fork-sleep" => {
            if unsafe { fork() } == 0 { sleep_forever(); }
            sleep_forever();
        }
        "memory" => {
            let mut hold: Vec<Vec<u8>> = Vec::new();
            loop { hold.push(vec![1u8; 32 << 20]); }
        }
        "output" => {
            let chunk = vec![b'x'; 1 << 20];
            let mut out = std::io::stdout();
            loop { if out.write_all(&chunk).is_err() { break; } }
        }
        "stderr-flood" => {
            let chunk = vec![b'e'; 1 << 16];
            let mut err = std::io::stderr();
            for _ in 0..64 { let _ = err.write_all(&chunk); }
            println!("flooded");
        }
        "fds" => {
            let mut held = Vec::new();
            while let Ok(f) = std::fs::File::open("/khan-worker") { held.push(f); }
            println!("opened={}", held.len());
        }
        _ => std::process::exit(2),
    }
}
"#;

static PROBE_PATH: LazyLock<PathBuf> = LazyLock::new(|| {
    let dir = scratch("probe");
    fs::write(
        dir.join("probe.rs"),
        PROBE.replace("Command::new", "std::process::Command::new"),
    )
    .unwrap();
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let output = Command::new(rustc)
        .current_dir(&dir)
        .args([
            "--edition",
            "2021",
            "-C",
            "opt-level=1",
            "probe.rs",
            "-o",
            "probe",
        ])
        .output()
        .expect("rustc is required to build the throwaway probe");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    dir.join("probe")
});

fn probe() -> WorkerReview {
    inspect_worker(&PROBE_PATH).unwrap()
}

fn sandbox(limits: SandboxLimits) -> Sandbox {
    Sandbox {
        bwrap: bwrap(),
        program: probe(),
        limits,
    }
}

fn survey_value(stdout: &str, key: &str) -> String {
    stdout
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{key}=")))
        .unwrap_or_else(|| panic!("probe did not report {key}: {stdout}"))
        .to_owned()
}

#[test]
fn probe_cannot_reach_files_environment_network_processes_or_inherited_descriptors() {
    let _guard = serial();
    // An inherited descriptor the supervisor was never told to pass.
    let leaked = fs::File::open("/etc/hostname").unwrap();
    // Rust opens descriptors close-on-exec; make this one genuinely inheritable.
    assert_eq!(
        unsafe { libc::fcntl(std::os::fd::AsRawFd::as_raw_fd(&leaked), libc::F_SETFD, 0) },
        0
    );
    // The namespace layer alone: the survey spawns processes and opens sockets
    // to see what the namespaces deny, so the syscall filter (which would kill
    // it first, see the hostile-worker tests below) is off for this one probe.
    let run = sandbox(SandboxLimits {
        syscall_filter: false,
        ..SandboxLimits::default()
    })
    .run(b"survey")
    .unwrap();
    drop(leaked);
    assert_eq!(
        run.exit,
        ExitKind::Exited(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let out = String::from_utf8(run.stdout).unwrap();
    assert_eq!(survey_value(&out, "ambient_environment"), "false");
    assert_eq!(survey_value(&out, "open_fds"), "0");
    for path in [
        "/etc/passwd",
        "/etc/hostname",
        "/proc/self/environ",
        "/proc/1/cmdline",
        "/data",
        "/home",
        "/tmp",
        "/usr",
        "/root",
        "/dev/null",
        "/sys",
        "/run",
    ] {
        assert_eq!(
            survey_value(&out, &format!("visible:{path}")),
            "false",
            "{path} is visible"
        );
    }
    let root: Vec<_> = survey_value(&out, "root")
        .split(',')
        .map(str::to_owned)
        .collect();
    assert!(root.contains(&"khan-worker".to_owned()), "{root:?}");
    for forbidden in [
        "etc", "home", "tmp", "proc", "dev", "usr", "root", "sys", "run", "data",
    ] {
        assert!(
            !root.contains(&forbidden.to_owned()),
            "{forbidden} mapped into the sandbox: {root:?}"
        );
    }
    assert_eq!(survey_value(&out, "write_root"), "false");
    assert_eq!(survey_value(&out, "write_tmp"), "false");
    assert!(
        survey_value(&out, "pid").parse::<u32>().unwrap() < 50,
        "pid namespace not in effect"
    );
    for addr in ["127.0.0.1:9", "1.1.1.1:53", "[::1]:9"] {
        assert_eq!(survey_value(&out, &format!("tcp:{addr}")), "false");
    }
    assert_eq!(survey_value(&out, "udp_send"), "false");
    assert_eq!(survey_value(&out, "exec_sh"), "false");
    // The only executable in the sandbox is the reviewed program itself.
    assert_eq!(survey_value(&out, "exec_self"), "true");
    assert!(
        run.observation
            .namespaces
            .iter()
            .all(|(_, host, sandbox)| host != sandbox)
    );
    assert_cleaned_up();
}

#[test]
fn probe_resource_exhaustion_is_identified_by_budget() {
    let _guard = serial();
    let limits = SandboxLimits {
        cpu_ms: 1000,
        wall_ms: 10_000,
        memory_bytes: 256 << 20,
        output_bytes: 1 << 20,
        ..SandboxLimits::default()
    };
    let started = Instant::now();
    let e = sandbox(limits.clone()).run(b"cpu").unwrap_err();
    assert_eq!((e.code, e.budget), ("MX611", Some("cpu-time")), "{e}");
    assert!(started.elapsed() < Duration::from_secs(9));
    assert_cleaned_up();

    let e = sandbox(limits.clone()).run(b"memory").unwrap_err();
    assert_eq!((e.code, e.budget), ("MX612", Some("memory")), "{e}");
    assert_cleaned_up();

    let e = sandbox(limits.clone()).run(b"output").unwrap_err();
    assert_eq!((e.code, e.budget), ("MX613", Some("output-size")), "{e}");
    assert_cleaned_up();

    // Diagnostic noise is truncated, not buffered without bound, and does not fail the run.
    let run = sandbox(SandboxLimits {
        stderr_bytes: 4096,
        ..limits.clone()
    })
    .run(b"stderr-flood")
    .unwrap();
    assert_eq!(run.stderr.len(), 4096);
    assert!(String::from_utf8_lossy(&run.stdout).contains("flooded"));

    // The descriptor ceiling is exactly the documented one.
    let fds = SandboxLimits {
        max_fds: 8,
        ..limits
    };
    let mapped = probe().dependencies.len() as u64 + 1;
    let run = sandbox(fds.clone()).run(b"fds").unwrap();
    let opened: u64 = survey_value(&String::from_utf8(run.stdout).unwrap(), "opened")
        .parse()
        .unwrap();
    assert!(
        opened >= 1 && opened + 3 <= fds.max_fds + mapped + 16,
        "opened {opened}"
    );
    assert_cleaned_up();
}

#[test]
fn hung_and_forking_programs_cannot_outlive_the_wall_deadline() {
    let _guard = serial();
    for command in [&b"sleep"[..], b"fork-sleep"] {
        // The forked sleeper exercises the namespace/process-group kill, so the
        // syscall filter (which would kill the fork itself) is off here.
        let limits = SandboxLimits {
            wall_ms: 600,
            cleanup_ms: 2000,
            syscall_filter: command != b"fork-sleep",
            ..SandboxLimits::default()
        };
        let started = Instant::now();
        let e = sandbox(limits).run(command).unwrap_err();
        assert_eq!((e.code, e.budget), ("MX610", Some("wall-time")), "{e}");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "parent hung for {:?}",
            started.elapsed()
        );
        assert_cleaned_up();
    }
}

#[test]
fn worker_protocol_violations_are_bounded_errors() {
    let _guard = serial();
    // A program that ignores the protocol and prints garbage with exit status 0.
    let garbage = IsolatedExpander::new(bwrap(), probe(), SandboxLimits::default()).unwrap();
    let e = garbage
        .expand(&request("fn answer() -> i64 { 1 }"))
        .unwrap_err();
    assert_eq!(e.code, "MX620", "{e}");
    assert_cleaned_up();
}

// --- the worker's real seccomp filter ----------------------------------------

#[test]
fn seccomp_child_mode() {
    let Ok(case) = std::env::var("KHAN_SECCOMP_CASE") else {
        return;
    };
    install_worker_seccomp().expect("filter must install");
    match case.as_str() {
        "allowed" => {
            let big = vec![1u8; 8 << 20];
            let mut out = std::io::stdout();
            use std::io::Write;
            writeln!(out, "allowed:{}", big.len()).unwrap();
        }
        "socket" => drop(std::net::TcpListener::bind("127.0.0.1:0")),
        "exec" => drop(Command::new("/bin/true").status()),
        "fork" => unsafe {
            libc::fork();
        },
        "execve" => unsafe {
            let path = c"/bin/true";
            libc::execv(path.as_ptr(), std::ptr::null());
        },
        "io_uring" => unsafe {
            libc::syscall(libc::SYS_io_uring_setup, 1u32, 0usize);
        },
        "ptrace" => unsafe {
            libc::syscall(libc::SYS_ptrace, 0usize, 0usize, 0usize, 0usize);
        },
        "unshare" => unsafe {
            libc::unshare(libc::CLONE_NEWUSER);
        },
        "mount" => unsafe {
            libc::syscall(libc::SYS_mount, 0usize, 0usize, 0usize, 0usize, 0usize);
        },
        other => panic!("unknown case {other}"),
    }
}

fn run_seccomp_case(case: &str) -> std::process::Output {
    Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "seccomp_child_mode",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("KHAN_SECCOMP_CASE", case)
        .output()
        .unwrap()
}

#[test]
fn the_worker_filter_kills_process_creation_sockets_and_escape_syscalls_but_allows_compute() {
    use std::os::unix::process::ExitStatusExt;
    let allowed = run_seccomp_case("allowed");
    assert!(
        allowed.status.success(),
        "{}",
        String::from_utf8_lossy(&allowed.stderr)
    );
    assert!(String::from_utf8_lossy(&allowed.stdout).contains("allowed:8388608"));
    for case in [
        "socket", "exec", "fork", "execve", "io_uring", "ptrace", "unshare", "mount",
    ] {
        let denied = run_seccomp_case(case);
        assert_eq!(
            denied.status.signal(),
            Some(libc::SIGSYS),
            "{case} was not killed by the filter: {:?} {}",
            denied.status,
            String::from_utf8_lossy(&denied.stderr)
        );
    }
}

// --- a hostile native worker under the supervisor's own filter ----------------
//
// The probe is an arbitrary native binary: it never calls `install_worker_seccomp`,
// never sets no_new_privs and does not cooperate. Every denial below is imposed
// by bubblewrap, the namespaces, the supervisor-loaded seccomp filter and the
// rlimits, and each refusal is observed from a real process.

fn lines(stdout: Vec<u8>) -> std::collections::BTreeMap<String, String> {
    String::from_utf8(stdout)
        .unwrap()
        .lines()
        .filter_map(|l| l.split_once('=').map(|(k, v)| (k.to_owned(), v.to_owned())))
        .collect()
}

#[test]
fn a_hostile_worker_that_never_installs_a_filter_still_runs_under_the_supervisors() {
    let _guard = serial();
    let run = sandbox(SandboxLimits::default()).run(b"policy").unwrap();
    assert_eq!(
        run.exit,
        ExitKind::Exited(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let report = lines(run.stdout);
    assert_eq!(report["no_new_privs"], "1");
    assert_eq!(report["seccomp_mode"], "2");
    assert!(
        run.observation
            .limits
            .contains(&("supervisor_seccomp_filter".to_owned(), 1))
    );
    assert_cleaned_up();
}

#[test]
fn every_escape_syscall_is_killed_by_the_supervisor_filter_and_reported_as_mx614() {
    let _guard = serial();
    for command in [
        "net-socket",
        "fork-bomb",
        "vfork",
        "clone3",
        "ptrace",
        "unshare",
        "mount",
        "io_uring",
        "bpf",
        "disable-seccomp",
    ] {
        let started = Instant::now();
        let e = sandbox(SandboxLimits::default())
            .run(command.as_bytes())
            .unwrap_err();
        assert_eq!(e.code, "MX614", "{command}: {e}");
        assert!(e.to_string().contains("SIGSYS"), "{command}: {e}");
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "{command} took {:?}",
            started.elapsed()
        );
        assert_cleaned_up();
    }
}

#[test]
fn the_filter_not_the_namespaces_is_what_stops_sockets_and_processes() {
    let _guard = serial();
    // Control: with the filter off the same probe may create a socket inside
    // its private network namespace but still cannot reach any network.
    let run = sandbox(SandboxLimits {
        syscall_filter: false,
        ..SandboxLimits::default()
    })
    .run(b"net-socket")
    .unwrap();
    let report = lines(run.stdout);
    assert_eq!(report["socket"], "created");
    assert_ne!(report["connect"], "ok");
    assert!(
        run.observation
            .limits
            .contains(&("supervisor_seccomp_filter".to_owned(), 0))
    );
    // And macro expansion never runs without the filter.
    let e = IsolatedExpander::new(
        bwrap(),
        inspect_worker(Path::new(WORKER)).unwrap(),
        SandboxLimits {
            syscall_filter: false,
            ..SandboxLimits::default()
        },
    )
    .unwrap_err();
    assert_eq!(e.code, "MX202", "{e}");
    assert_cleaned_up();
}

#[test]
fn a_hostile_worker_cannot_read_or_write_any_file_and_every_attempt_has_a_typed_errno() {
    let _guard = serial();
    let marker = std::env::temp_dir().join(format!("khan-hostile-marker-{}", std::process::id()));
    fs::write(&marker, b"host data").unwrap();
    let run = sandbox(SandboxLimits::default())
        .run(b"fs-attacks")
        .unwrap();
    assert_eq!(
        run.exit,
        ExitKind::Exited(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let report = lines(run.stdout);
    let mut reads = 0;
    for (key, value) in &report {
        if key.starts_with("read:") {
            reads += 1;
            assert_eq!(value, "ENOENT", "{key}");
        } else if key.starts_with("write:")
            || ["mkdir", "unlink", "symlink", "rename"]
                .iter()
                .any(|k| key.starts_with(k))
        {
            assert!(
                ["EROFS", "ENOENT", "EACCES", "EPERM", "ETXTBSY"].contains(&value.as_str()),
                "{key} = {value}"
            );
        }
    }
    assert_eq!(reads, 8);
    assert!(report.len() >= 8 + 6 + 4, "{report:?}");
    assert_eq!(fs::read(&marker).unwrap(), b"host data");
    assert!(!Path::new("/x").exists() && !Path::new("/link").exists() && !Path::new("/d").exists());
    fs::remove_file(&marker).unwrap();
    assert_cleaned_up();
}

#[test]
fn a_hostile_worker_cannot_raise_its_limits_and_huge_mappings_fail_with_enomem() {
    let _guard = serial();
    let limits = SandboxLimits {
        memory_bytes: 256 << 20,
        ..SandboxLimits::default()
    };
    let run = sandbox(limits.clone()).run(b"raise-limits").unwrap();
    let report = lines(run.stdout);
    for name in ["cpu", "as", "nofile", "core"] {
        assert_eq!(report[&format!("raise:{name}")], "EPERM", "{report:?}");
    }
    let run = sandbox(limits).run(b"mmap-huge").unwrap();
    assert_eq!(lines(run.stdout)["mmap"], "ENOMEM");
    assert_cleaned_up();
}

#[test]
fn a_hostile_worker_that_ignores_sigxcpu_is_still_stopped_by_the_hard_cpu_limit() {
    let _guard = serial();
    let started = Instant::now();
    let e = sandbox(SandboxLimits {
        cpu_ms: 1000,
        wall_ms: 15_000,
        ..SandboxLimits::default()
    })
    .run(b"cpu-ignore-xcpu")
    .unwrap_err();
    assert_eq!((e.code, e.budget), ("MX611", Some("cpu-time")), "{e}");
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_cleaned_up();
}

#[test]
fn memory_blowup_and_time_abuse_by_the_hostile_worker_keep_their_typed_budget_errors() {
    let _guard = serial();
    let limits = SandboxLimits {
        cpu_ms: 1000,
        wall_ms: 700,
        memory_bytes: 256 << 20,
        cleanup_ms: 2000,
        ..SandboxLimits::default()
    };
    let e = sandbox(SandboxLimits {
        wall_ms: 10_000,
        ..limits.clone()
    })
    .run(b"memory")
    .unwrap_err();
    assert_eq!((e.code, e.budget), ("MX612", Some("memory")), "{e}");
    let e = sandbox(limits).run(b"sleep").unwrap_err();
    assert_eq!((e.code, e.budget), ("MX610", Some("wall-time")), "{e}");
    assert_cleaned_up();
}
