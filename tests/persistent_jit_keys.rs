//! Persistent-object cache identity and damage policy through the real ORC
//! loader: every key-field mutation selects a different record, no mutated
//! program can load another program's object, and no damaged byte of a real
//! native object record can reach the executable loader.
#![cfg(all(
    target_arch = "x86_64",
    target_os = "linux",
    target_env = "gnu",
    target_has_atomic = "ptr"
))]

use khan::{
    CheckedProgram,
    check::LanguageProfile,
    eval::Value,
    jit::{NativeGeneration, ScalarJit},
};
use std::{
    fs, io,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

struct CacheDirectory(PathBuf);

impl CacheDirectory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "khan-persistent-keys-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut builder = fs::DirBuilder::new();
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        match builder.create(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => panic!("create {}: {error}", path.display()),
        }
        Self(path)
    }
    fn loader(&self) -> ScalarJit {
        ScalarJit::load_pinned_local_llvm_with_cache(&self.0).unwrap()
    }
    fn entries(&self) -> Vec<PathBuf> {
        let mut entries: Vec<_> = fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        entries.sort();
        entries
    }
}
impl Drop for CacheDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn shared(source: &str) -> CheckedProgram {
    khan::generics::compile_with_profile(
        source,
        &Default::default(),
        &Default::default(),
        LanguageProfile::SharedOwnershipExperiment0,
    )
    .unwrap()
}

fn answer(generation: &NativeGeneration) -> Vec<Value> {
    let function = generation.function("answer").unwrap();
    let result = function.run(&[], &Default::default()).unwrap();
    assert_eq!(result.live_buffer_handles, 0);
    assert_eq!(result.live_buffer_bytes, 0);
    result.values
}

fn miss(cache: &CacheDirectory, program: &CheckedProgram, label: &str) -> Vec<Value> {
    let jit = cache.loader();
    let generation = jit.compile_generation(program).unwrap();
    assert!(
        !generation.incremental_stats().object_cache_hit,
        "{label}: a mutated key loaded an existing object"
    );
    assert!(
        generation.incremental_stats().object_cache_published,
        "{label}: mutated program did not publish its own object"
    );
    assert!(jit.take_cache_diagnostics().is_empty(), "{label}");
    answer(&generation)
}

fn hit(cache: &CacheDirectory, program: &CheckedProgram, label: &str) -> Vec<Value> {
    let jit = cache.loader();
    let generation = jit.compile_generation(program).unwrap();
    assert!(generation.incremental_stats().object_cache_hit, "{label}");
    assert_eq!(
        generation.incremental_stats().compiled_functions,
        0,
        "{label}"
    );
    assert!(jit.take_cache_diagnostics().is_empty(), "{label}");
    answer(&generation)
}

/// One shared-ownership program whose every textual and semantic fact can be
/// varied independently.
struct Variant {
    family: &'static str,
    strong: &'static str,
    constant: i64,
    helper: &'static str,
    extra: &'static str,
    lead: &'static str,
    trail: &'static str,
    effects: &'static str,
}

impl Variant {
    const BASE: Self = Self {
        family: "local",
        strong: "LocalShared",
        constant: 42,
        helper: "read",
        extra: "",
        lead: "",
        trail: "",
        effects: "allocation trap nontermination-possible",
    };
    fn source(&self) -> String {
        format!(
            "{lead}fn {helper}(in owner {strong}[i64])->i64 effects [] {{owner {family}.shared.payload[i64]}}\n\
             fn answer()->i64 effects [{effects}] {{\
                 {constant} {family}.shared.new[i64] let owner owner {helper} owner {family}.shared.drop[i64]\
             }}\n{extra}{trail}",
            lead = self.lead,
            helper = self.helper,
            strong = self.strong,
            family = self.family,
            effects = self.effects,
            constant = self.constant,
            extra = self.extra,
            trail = self.trail,
        )
    }
}

#[test]
fn every_program_key_field_mutation_misses_and_keeps_its_own_object() {
    let base = Variant::BASE;
    let variants = [
        ("base", Variant { ..base }),
        (
            "payload constant",
            Variant {
                constant: 43,
                ..base
            },
        ),
        (
            "helper name",
            Variant {
                helper: "peek",
                ..base
            },
        ),
        (
            "added unused function",
            Variant {
                extra: "fn spare()->i64 effects [] {1}",
                ..base
            },
        ),
        (
            "leading whitespace moves spans",
            Variant { lead: " ", ..base },
        ),
        (
            "trailing comment",
            Variant {
                trail: "# note",
                ..base
            },
        ),
        (
            "other trailing comment",
            Variant {
                trail: "# nota",
                ..base
            },
        ),
        (
            "handle family",
            Variant {
                family: "atomic",
                strong: "AtomicShared",
                ..base
            },
        ),
        (
            "effect row",
            Variant {
                effects: "allocation trap nontermination-possible host-io",
                ..base
            },
        ),
    ];
    let cache = CacheDirectory::new();
    let mut programs = Vec::new();
    for (index, (label, variant)) in variants.iter().enumerate() {
        let program = shared(&variant.source());
        let values = miss(&cache, &program, label);
        assert_eq!(values, [Value::I64(variant.constant)], "{label}");
        assert_eq!(cache.entries().len(), index + 1, "{label}: one new record");
        programs.push((label, variant.constant, program));
    }
    let records: Vec<Vec<u8>> = cache
        .entries()
        .iter()
        .map(|p| fs::read(p).unwrap())
        .collect();
    // Every program now hits its own record and none of the records changes.
    for (label, constant, program) in &programs {
        assert_eq!(
            hit(&cache, program, label),
            [Value::I64(*constant)],
            "{label}"
        );
    }
    assert_eq!(cache.entries().len(), variants.len());
    let after: Vec<Vec<u8>> = cache
        .entries()
        .iter()
        .map(|p| fs::read(p).unwrap())
        .collect();
    assert_eq!(records, after);
}

fn layout_source(family: &str, strong: &str, reordered: bool) -> String {
    let (fields, constructor) = if reordered {
        ("text Text, marker i64", "\"new\" 43")
    } else {
        ("marker i64, text Text", "42 \"old\"")
    };
    format!(
        "record Payload {{{fields}}}\n\
         fn read(in owner {strong}[Payload])->i64 effects [] {{owner {family}.shared.payload[Payload] field.get Payload marker}}\n\
         fn answer()->i64 effects [allocation trap nontermination-possible] {{\
             {constructor} record.new Payload {family}.shared.new[Payload] let owner owner read owner {family}.shared.drop[Payload]\
         }}"
    )
}

#[test]
fn record_layout_field_type_and_name_mutations_miss() {
    let cache = CacheDirectory::new();
    let mut programs = Vec::new();
    for (family, strong) in [("local", "LocalShared"), ("atomic", "AtomicShared")] {
        for reordered in [false, true] {
            let program = shared(&layout_source(family, strong, reordered));
            let expected = if reordered { 43 } else { 42 };
            assert_eq!(
                miss(&cache, &program, &format!("{family} reordered={reordered}")),
                [Value::I64(expected)]
            );
            programs.push((family, reordered, expected, program));
        }
    }
    // Renaming the payload record or one field changes record identity even
    // though the physical layout is the same.
    for (label, source) in [
        (
            "record name",
            layout_source("local", "LocalShared", false).replace("Payload", "Cargo"),
        ),
        (
            "field name",
            layout_source("local", "LocalShared", false).replace("marker", "tag"),
        ),
    ] {
        let program = shared(&source);
        assert_eq!(miss(&cache, &program, label), [Value::I64(42)], "{label}");
    }
    assert_eq!(cache.entries().len(), 6);
    for (family, reordered, expected, program) in &programs {
        assert_eq!(
            hit(&cache, program, &format!("{family} {reordered}")),
            [Value::I64(*expected)]
        );
    }
}

const SOURCE: &str = "fn base(x i64)->i64{x 1 +} fn answer()->i64{41 base}";

/// A real scalar object record, damaged at sampled offsets across the header,
/// key and ELF object; every damaged record must rebuild correctly and never
/// reach the loader.
#[test]
fn damage_at_sampled_offsets_across_a_real_record_always_rebuilds_without_loading() {
    let program = khan::compile(SOURCE).unwrap();
    let cache = CacheDirectory::new();
    {
        let jit = cache.loader();
        let generation = jit.compile_generation(&program).unwrap();
        assert!(generation.incremental_stats().object_cache_published);
    }
    let entry = cache.entries().remove(0);
    let record = fs::read(&entry).unwrap();
    let key_len = u64::from_le_bytes(record[16..24].try_into().unwrap()) as usize;
    let object_start = 96 + key_len;
    assert!(record.len() > object_start + 64, "native object is present");
    assert_eq!(&record[object_start..object_start + 4], b"\x7fELF");
    // Field boundaries and interiors of the header; the per-byte header sweep
    // lives in the cache unit tests, where no native compile is needed.
    let mut offsets: Vec<usize> = vec![0, 1, 15, 16, 23, 24, 31, 32, 33, 63, 64, 65, 95];
    offsets.extend((96..object_start).step_by((key_len / 8).max(1))); // key
    offsets.extend([
        object_start - 1,
        object_start,
        object_start + 1,
        object_start + 3,
    ]);
    offsets
        .extend((object_start..record.len()).step_by(((record.len() - object_start) / 16).max(1)));
    offsets.push(record.len() - 1);
    offsets.sort_unstable();
    offsets.dedup();
    let jit = cache.loader();
    for offset in offsets {
        let mut damaged = record.clone();
        damaged[offset] ^= 0x10;
        fs::write(&entry, &damaged).unwrap();
        // Same loader, but no retained comparison state: the persistent record
        // is read again for every damaged variant.
        jit.clear_incremental_cache();
        let generation = jit.compile_generation(&program).unwrap();
        let stats = generation.incremental_stats();
        assert!(
            !stats.object_cache_hit,
            "offset {offset}: damaged record loaded"
        );
        assert!(
            !stats.object_cache_published,
            "offset {offset}: damaged record replaced"
        );
        assert_eq!(stats.compiled_functions, 2, "offset {offset}");
        assert_eq!(answer(&generation), [Value::I64(42)], "offset {offset}");
        let diagnostics = jit.take_cache_diagnostics();
        assert!(
            !diagnostics.is_empty(),
            "offset {offset}: rejection is observable"
        );
        assert!(
            diagnostics.iter().all(|d| d.code == "J004"),
            "offset {offset}"
        );
        assert_eq!(fs::read(&entry).unwrap(), damaged, "offset {offset}");
    }
    // The undamaged record still loads, proving the sweep never rewrote it.
    fs::write(&entry, &record).unwrap();
    assert_eq!(hit(&cache, &program, "restored"), [Value::I64(42)]);
}

/// The same damage policy for a shared-ownership artifact, whose object also
/// contains layout tables and cleanup glue.
#[test]
fn damaged_shared_object_records_never_load() {
    let program = shared(&Variant::BASE.source());
    let cache = CacheDirectory::new();
    assert_eq!(miss(&cache, &program, "seed"), [Value::I64(42)]);
    let entry = cache.entries().remove(0);
    let record = fs::read(&entry).unwrap();
    let key_len = u64::from_le_bytes(record[16..24].try_into().unwrap()) as usize;
    let object_start = 96 + key_len;
    let jit = cache.loader();
    for offset in [
        0,
        15,
        16,
        24,
        32,
        64,
        95,
        96,
        object_start - 1,
        object_start,
        object_start + record[object_start..].len() / 2,
        record.len() - 1,
    ] {
        let mut damaged = record.clone();
        damaged[offset] ^= 1;
        fs::write(&entry, &damaged).unwrap();
        jit.clear_incremental_cache();
        let generation = jit.compile_generation(&program).unwrap();
        assert!(
            !generation.incremental_stats().object_cache_hit,
            "offset {offset}"
        );
        assert!(
            !generation.incremental_stats().object_cache_published,
            "offset {offset}"
        );
        assert_eq!(answer(&generation), [Value::I64(42)], "offset {offset}");
        assert!(!jit.take_cache_diagnostics().is_empty(), "offset {offset}");
    }
    for length in [0, 95, 96, record.len() - 1] {
        fs::write(&entry, &record[..length]).unwrap();
        jit.clear_incremental_cache();
        let generation = jit.compile_generation(&program).unwrap();
        assert!(
            !generation.incremental_stats().object_cache_hit,
            "length {length}"
        );
        assert_eq!(answer(&generation), [Value::I64(42)], "length {length}");
        assert!(!jit.take_cache_diagnostics().is_empty(), "length {length}");
    }
}
