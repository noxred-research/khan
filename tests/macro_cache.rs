#![cfg(unix)]
use khan::{
    digest::sha256_hex,
    eval::{RunLimits, Value, execute},
    macros::{
        Execution, ExpandRequest, ExpansionCache, MacroError, OriginKind, SandboxObservation,
        UntrustedExpansion, compile_expansion, expand,
        wire::{encode_cache_entry, request_digest, span_map_bytes},
    },
};
use std::{cell::Cell, fs, os::unix::fs::PermissionsExt, path::PathBuf};

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("khan-macro-cache-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn request(source: &str) -> ExpandRequest {
    ExpandRequest::new("cache.kh", source, &sha256_hex(b"khan-macro-test-compiler"))
}

const SOURCE: &str = "macro two { () => { 1 1 + } }\nfn answer() -> i64 { two!() }";
const COMPUTED: &str = "comptime { fn k() -> i64 { 6 } }\n\
                        macro m { ( $x:int ) => { $x $eval(k) + } }\n\
                        fn answer() -> i64 { m!(36) }";

fn entries(dir: &PathBuf) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn seal(e: &mut UntrustedExpansion) {
    e.manifest.expanded_sha256 = sha256_hex(e.expanded.as_bytes());
    e.manifest.map_sha256 = sha256_hex(&span_map_bytes(&e.map));
}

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

#[test]
fn hits_are_candidates_verified_by_rederivation_and_every_input_change_is_a_miss() {
    let dir = scratch("hit");
    let cache = ExpansionCache::open(&dir).unwrap();
    let req = request(SOURCE);
    assert!(cache.get(&req).unwrap().is_none());
    let first = cache.get_or_expand(&req, expand).unwrap();
    assert!(!first.manifest().from_cache);
    assert_eq!(entries(&dir).len(), 1);

    // A hit still pays for the independent rederivation and returns *its* result.
    let calls = Cell::new(0);
    let hit = cache
        .get_or_expand(&req, |r| {
            calls.set(calls.get() + 1);
            expand(r)
        })
        .unwrap();
    assert_eq!(calls.get(), 1);
    assert!(hit.manifest().from_cache);
    assert_eq!(hit.expanded(), first.expanded());
    assert_eq!(hit.map(), first.map());
    assert!(hit.manifest_text().contains("from-cache yes"));

    let raw = cache.get(&req).unwrap().expect("committed entry");
    assert!(first.derives_same_as(&raw));
    assert_eq!(raw.manifest.execution, Execution::InProcess);

    let mut changed = req.clone();
    changed.source.push_str("\n# drift");
    assert!(
        cache.get(&changed).unwrap().is_none(),
        "changed source must not hit a stale entry"
    );
    let mut seeded = req.clone();
    seeded.seed = Some(5);
    assert!(cache.get(&seeded).unwrap().is_none());
    let mut limited = req.clone();
    limited.limits.max_expansions -= 1;
    assert!(cache.get(&limited).unwrap().is_none());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn tampered_or_misfiled_entries_are_rejected_never_served() {
    let dir = scratch("tamper");
    let cache = ExpansionCache::open(&dir).unwrap();
    let req = request(SOURCE);
    cache.get_or_expand(&req, expand).unwrap();
    let name = entries(&dir).remove(0);
    let path = dir.join(&name);
    let original = fs::read(&path).unwrap();

    let mut flipped = original.clone();
    let at = flipped.len() / 2;
    flipped[at] ^= 0x01;
    fs::remove_file(&path).unwrap();
    fs::write(&path, &flipped).unwrap();
    assert_eq!(cache.get(&req).unwrap_err().code, "MX301");
    assert_eq!(
        cache
            .get_or_expand(&req, |_| panic!(
                "tampered entry must not be silently regenerated"
            ))
            .unwrap_err()
            .code,
        "MX301"
    );
    assert_eq!(
        fs::read(&path).unwrap(),
        flipped,
        "a rejected entry is left for inspection"
    );

    // A valid entry filed under another request's key is bound to the wrong request.
    let other = request("macro two { () => { 2 } }\nfn answer() -> i64 { two!() }");
    fs::write(
        dir.join(format!("{}.kmx", request_digest(&other).unwrap())),
        &original,
    )
    .unwrap();
    assert_eq!(cache.get(&other).unwrap_err().code, "MX301");

    // Truncation and symlinked entries fail closed.
    fs::remove_file(&path).unwrap();
    fs::write(&path, &original[..original.len() - 1]).unwrap();
    assert_eq!(cache.get(&req).unwrap_err().code, "MX301");
    fs::remove_file(&path).unwrap();
    let target = dir.join("elsewhere");
    fs::write(&target, &original).unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    assert_eq!(cache.get(&req).unwrap_err().code, "MX301");

    // Explicit eviction restores service.
    assert!(cache.evict(&req).unwrap());
    cache.get_or_expand(&req, expand).unwrap();
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn self_consistent_forged_entries_cannot_mint_trusted_results() {
    // k returns 6, so m!(36) is honestly 42; a forged entry says 9 (45).
    let dir = scratch("forged");
    let cache = ExpansionCache::open(&dir).unwrap();
    let req = request(COMPUTED);
    let honest = expand(&req).unwrap();
    let mut forged = honest.to_untrusted();
    let computed = forged
        .map
        .iter()
        .find(|e| e.origin.kind == OriginKind::Generated)
        .unwrap()
        .out;
    forged
        .expanded
        .replace_range(computed.start..computed.end, "9");
    seal(&mut forged);
    assert!(forged.expanded.contains("36 9 +"));
    // The file format is public, so the attacker writes a fully valid-looking entry.
    fs::write(
        dir.join(format!("{}.kmx", request_digest(&req).unwrap())),
        encode_cache_entry(&req, &forged).unwrap(),
    )
    .unwrap();
    let candidate = cache
        .get(&req)
        .unwrap()
        .expect("structurally valid candidate");
    assert!(candidate.expanded.contains("36 9 +"));
    let error = cache.get_or_expand(&req, expand).unwrap_err();
    assert_eq!(error.code, "MX301", "{error}");

    // After eviction the authentic expansion is produced, published and executes to 42.
    assert!(cache.evict(&req).unwrap());
    let fresh = cache.get_or_expand(&req, expand).unwrap();
    assert_eq!(run_answer(&fresh, &req), 42);
    let again = cache.get_or_expand(&req, expand).unwrap();
    assert!(again.manifest().from_cache);
    assert_eq!(run_answer(&again, &req), 42);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_cache_file_cannot_launder_an_observed_isolation_claim() {
    let dir = scratch("claim");
    let cache = ExpansionCache::open(&dir).unwrap();
    let req = request(SOURCE);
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
    fs::write(
        dir.join(format!("{}.kmx", request_digest(&req).unwrap())),
        encode_cache_entry(&req, &forged).unwrap(),
    )
    .unwrap();
    let candidate = cache.get(&req).unwrap().expect("candidate");
    assert_eq!(
        candidate.manifest.execution,
        Execution::InProcess,
        "loads downgrade historical claims"
    );
    // The returned result carries the *fresh* run's execution: here an in-process one.
    let served = cache.get_or_expand(&req, expand).unwrap();
    let text = served.manifest_text();
    assert!(
        text.contains("os-isolation none") && !text.contains("observed-bwrap"),
        "{text}"
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn failed_producers_publish_nothing_and_leave_committed_entries_untouched() {
    let dir = scratch("failed");
    let cache = ExpansionCache::open(&dir).unwrap();
    let good = request(SOURCE);
    cache.get_or_expand(&good, expand).unwrap();
    let committed = entries(&dir);
    let committed_bytes = fs::read(dir.join(&committed[0])).unwrap();

    let other = request("fn answer() -> i64 { 3 }");
    let error = cache
        .get_or_expand(&other, |_| {
            Err(MacroError::budget(
                "MX610",
                "wall-time",
                "simulated wall-time kill",
                None,
            ))
        })
        .unwrap_err();
    assert_eq!((error.code, error.budget), ("MX610", Some("wall-time")));
    assert_eq!(
        entries(&dir),
        committed,
        "no entry, temp or quarantine file may be left behind"
    );
    assert_eq!(fs::read(dir.join(&committed[0])).unwrap(), committed_bytes);

    // A producer that fails while verifying a hit does not disturb the entry either.
    let error = cache
        .get_or_expand(&good, |_| Err(MacroError::new("MX611", "killed", None)))
        .unwrap_err();
    assert_eq!(error.code, "MX611");
    assert_eq!(fs::read(dir.join(&committed[0])).unwrap(), committed_bytes);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn concurrent_publishers_converge_on_one_valid_entry() {
    let dir = scratch("race");
    let req = request(SOURCE);
    let results: Vec<_> = (0..6)
        .map(|_| {
            let (dir, req) = (dir.clone(), req.clone());
            std::thread::spawn(move || {
                ExpansionCache::open(&dir)
                    .unwrap()
                    .get_or_expand(&req, expand)
                    .unwrap()
                    .expanded()
                    .to_owned()
            })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|h| h.join().unwrap())
        .collect();
    assert!(results.windows(2).all(|w| w[0] == w[1]));
    let names = entries(&dir);
    assert_eq!(names.len(), 1, "{names:?}");
    assert!(names[0].ends_with(".kmx"));
    assert!(
        ExpansionCache::open(&dir)
            .unwrap()
            .get(&req)
            .unwrap()
            .is_some()
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_pinned_directory_survives_rename_and_symlink_substitution() {
    let base = scratch("pinned");
    let a = base.join("a");
    let b = base.join("b");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    let cache = ExpansionCache::open(&a).unwrap();
    let req = request(SOURCE);
    cache.get_or_expand(&req, expand).unwrap();

    // An unrelated directory holds a same-named file and an unrelated entry.
    let victim = b.join(format!("{}.kmx", request_digest(&req).unwrap()));
    fs::write(&victim, b"unrelated B bytes").unwrap();
    fs::write(b.join("bystander"), b"keep").unwrap();
    let before = entries(&b);

    // Move the cache aside and put a symlink to B where it used to be.
    let moved = base.join("a-moved");
    fs::rename(&a, &moved).unwrap();
    std::os::unix::fs::symlink(&b, &a).unwrap();

    assert!(
        cache.evict(&req).unwrap(),
        "evict acts on the directory that was opened"
    );
    assert_eq!(fs::read(&victim).unwrap(), b"unrelated B bytes");
    assert!(entries(&moved).is_empty());
    let other = request("fn answer() -> i64 { 3 }");
    cache.get_or_expand(&other, expand).unwrap();
    assert_eq!(
        entries(&b),
        before,
        "nothing may be published into the substituted directory"
    );
    assert_eq!(entries(&moved).len(), 1);
    assert_eq!(fs::read(b.join("bystander")).unwrap(), b"keep");
    // Reopening by the substituted path refuses a symlink.
    assert_eq!(
        ExpansionCache::open(&a).err().map(|e| e.code),
        Some("MX302")
    );
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn unsafe_cache_directory_permissions_are_refused() {
    let dir = scratch("perms");
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o777)).unwrap();
    assert_eq!(
        ExpansionCache::open(&dir).err().map(|e| e.code),
        Some("MX302")
    );
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o770)).unwrap();
    assert_eq!(
        ExpansionCache::open(&dir).err().map(|e| e.code),
        Some("MX302")
    );
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(ExpansionCache::open(&dir).is_ok());
    let file = dir.join("not-a-directory");
    fs::write(&file, b"x").unwrap();
    assert_eq!(
        ExpansionCache::open(&file).err().map(|e| e.code),
        Some("MX302")
    );
    fs::remove_dir_all(&dir).unwrap();
}
