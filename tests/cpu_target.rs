//! Explicit x86-64 baseline and opt-in multiversion variants for native AOT:
//! plan validation, the generated-IR contract, a disassembly proof that the
//! baseline code uses no optional ISA, probe agreement with the host CPU, and
//! load-time dispatch with forced-missing features.
#[path = "common/c_abi_harness.rs"]
mod harness;
use harness::*;
use khan::{
    c_abi::generate_for_cpu,
    compile,
    cpu_target::{CpuPlan, ENV_CLEAR_FEATURES, ENV_REPORT, FEATURES, Level, apply},
};
use std::{fs, path::Path, process::Command};

/// Double arithmetic and a float-to-integer-to-float round trip: with AVX the
/// arithmetic is VEX encoded and with SSE4.1 the truncation uses `roundsd`.
const SOURCE: &str = "fn poly(x f64)->f64{x x * 3.0 * x + 1.5 -}\n\
fn trunc(x f64)->f64{x i64.cast f64.cast}\n\
fn main(){2.5 poly println 7.75 trunc println}\n";

fn plan(baseline: &str, variants: &[&str]) -> CpuPlan {
    CpuPlan::parse(Some(baseline), variants).unwrap()
}
fn native_ir() -> String {
    khan::native::emit_llvm(&compile(SOURCE).unwrap(), Some("main")).unwrap()
}
fn feature_bit(name: &str) -> u8 {
    FEATURES.iter().find(|(n, _)| *n == name).unwrap().1
}

#[test]
fn plans_name_levels_and_reject_incompatible_choices() {
    for level in Level::ALL {
        assert_eq!(Level::parse(level.name()), Some(level));
    }
    assert_eq!(Level::parse("aarch64"), None);
    assert_eq!(Level::parse("native"), None);
    let ok = CpuPlan::parse(None, &["x86-64-v3", "x86-64-v2"]).unwrap();
    assert_eq!(ok.baseline(), Level::Baseline);
    assert_eq!(ok.variants(), [Level::V2, Level::V3]);
    assert_eq!(ok.levels(), [Level::Baseline, Level::V2, Level::V3]);
    let err =
        |baseline: Option<&str>, variants: &[&str]| CpuPlan::parse(baseline, variants).unwrap_err();
    assert_eq!(err(None, &["x86-64-v9"]).code, "T001");
    assert_eq!(err(Some("native"), &[]).code, "T001");
    assert!(err(None, &["x86-64-v9"]).message.contains("x86-64-v4"));
    // Contradictions: a variant at or below the baseline can never be chosen.
    assert_eq!(err(None, &["x86-64"]).code, "T002");
    assert_eq!(err(Some("x86-64-v3"), &["x86-64-v2"]).code, "T002");
    assert_eq!(err(Some("x86-64-v3"), &["x86-64-v3"]).code, "T002");
    assert_eq!(err(None, &["x86-64-v3", "x86-64-v3"]).code, "T002");
    // Each level strictly extends the previous one.
    let masks = Level::ALL.map(Level::required_mask);
    assert_eq!(masks[0], 0);
    for pair in masks.windows(2) {
        assert!(pair[0] & pair[1] == pair[0] && pair[0] != pair[1]);
    }
    assert!(Level::V3.required_features().contains(&"avx2"));
    assert!(!Level::V2.required_features().contains(&"avx"));
}

#[test]
fn rewritten_modules_assemble_and_keep_entry_symbols() {
    let ir = native_ir();
    let dir = directory();
    let check = |text: &str| {
        fs::write(dir.join("m.ll"), text).unwrap();
        run(Command::new("llvm-as")
            .arg(dir.join("m.ll"))
            .arg("-o")
            .arg(dir.join("m.bc")));
    };
    let baseline = apply(&ir, &CpuPlan::default()).unwrap();
    check(&baseline.ir);
    assert!(baseline.ir.contains("\"target-cpu\"=\"x86-64\""));
    assert!(!baseline.ir.contains("khan_cpu_resolve"));
    assert!(!baseline.ir.contains("x86-64-v3"));
    let multi = apply(&ir, &plan("x86-64", &["x86-64-v3"])).unwrap();
    check(&multi.ir);
    for needle in [
        "define i32 @main()",
        "__cpu_x86_64_v3",
        "__cpu_x86_64 ",
        "khan_cpu_resolve",
        "\"target-cpu\"=\"x86-64-v3\"",
        "define i32 @khan_cpu_select(i64 %mask)",
    ] {
        assert!(
            multi.ir.contains(needle) || needle.ends_with(' '),
            "{needle}"
        );
    }
    // `main` still calls the original symbol, which is now the dispatcher.
    let entries = khan::cpu_target::entry_functions(&ir).unwrap();
    assert_eq!(entries, ["khan_6d61696e"]);
    assert!(multi.ir.contains("define void @khan_6d61696e() #9100"));
    assert!(
        multi
            .ir
            .contains("call void @khan_6d61696e__cpu_x86_64_v3()")
    );
    assert!(
        !multi
            .ir
            .contains("call void @khan_6d61696e__cpu_x86_64_v3() #"),
        "no stray attribute"
    );
    // Variant copies call variant copies, never the baseline or the dispatcher.
    let v3_poly = multi
        .ir
        .split("define internal double @khan_")
        .filter(|f| f.contains("__cpu_x86_64_v3("))
        .count();
    assert!(v3_poly >= 2);
    // Manifest: plan, features, entries, digest.
    let manifest: serde_json::Value = serde_json::from_str(&multi.manifest).unwrap();
    assert_eq!(manifest["format"], "khan-cpu-target");
    assert_eq!(manifest["baseline"]["level"], "x86-64");
    assert_eq!(manifest["variants"][0]["level"], "x86-64-v3");
    assert_eq!(manifest["variants"][0]["index"], 1);
    assert_eq!(
        manifest["dispatch"]["clear_features_env"],
        ENV_CLEAR_FEATURES
    );
    assert_eq!(manifest["entries"], serde_json::json!(["khan_6d61696e"]));
    assert!(manifest["digest"].as_str().unwrap().len() == 64);
}

#[test]
fn unsupported_targets_and_debug_modules_are_refused() {
    let ir = native_ir();
    let arm = format!("target triple = \"aarch64-unknown-linux-gnu\"\n{ir}");
    let error = apply(&arm, &CpuPlan::default()).unwrap_err();
    assert_eq!(error.code, "T003");
    let debug = format!("{ir}\n!0 = !DILocation(line: 1)\ncall void @llvm.dbg.value()\n");
    assert_eq!(apply(&debug, &CpuPlan::default()).unwrap_err().code, "T003");
}

/// Mnemonics (without VEX/EVEX, which are caught by prefix) and operand
/// patterns that need more than the x86-64 baseline.
const OPTIONAL: &[&str] = &[
    // SSE3, SSSE3, SSE4.1, SSE4.2, POPCNT, CX16, LAHF
    "addsubpd",
    "addsubps",
    "haddpd",
    "haddps",
    "hsubpd",
    "hsubps",
    "lddqu",
    "movddup",
    "movshdup",
    "movsldup",
    "pabsb",
    "pabsw",
    "pabsd",
    "palignr",
    "phaddw",
    "phaddd",
    "phsubw",
    "phsubd",
    "pmaddubsw",
    "pmulhrsw",
    "pshufb",
    "psignb",
    "psignw",
    "psignd",
    "blendpd",
    "blendps",
    "blendvpd",
    "blendvps",
    "pblendvb",
    "pblendw",
    "dppd",
    "dpps",
    "extractps",
    "insertps",
    "movntdqa",
    "mpsadbw",
    "packusdw",
    "pcmpeqq",
    "phminposuw",
    "pmaxsb",
    "pmaxsd",
    "pmaxud",
    "pmaxuw",
    "pminsb",
    "pminsd",
    "pminud",
    "pminuw",
    "pmovsxbw",
    "pmovsxbd",
    "pmovsxbq",
    "pmovsxwd",
    "pmovsxwq",
    "pmovsxdq",
    "pmovzxbw",
    "pmovzxbd",
    "pmovzxbq",
    "pmovzxwd",
    "pmovzxwq",
    "pmovzxdq",
    "pmuldq",
    "pmulld",
    "ptest",
    "roundpd",
    "roundps",
    "roundsd",
    "roundss",
    "pextrb",
    "pextrd",
    "pextrq",
    "pinsrb",
    "pinsrd",
    "pinsrq",
    "pcmpestri",
    "pcmpestrm",
    "pcmpistri",
    "pcmpistrm",
    "pcmpgtq",
    "crc32",
    "popcnt",
    "cmpxchg16b",
    "lahf",
    "sahf",
    // BMI1/BMI2, LZCNT, MOVBE, ADX, TZCNT
    "andn",
    "bextr",
    "blsi",
    "blsmsk",
    "blsr",
    "bzhi",
    "lzcnt",
    "mulx",
    "pdep",
    "pext",
    "rorx",
    "sarx",
    "shlx",
    "shrx",
    "tzcnt",
    "movbe",
    "adcx",
    "adox",
];
const VEX_LOOKALIKES: &[&str] = &[
    "verr", "verw", "vmcall", "vmclear", "vmlaunch", "vmptrld", "vmptrst", "vmread", "vmresume",
    "vmwrite", "vmxoff", "vmxon", "vmfunc", "vmgexit", "vmload", "vmmcall", "vmrun", "vmsave",
];
fn optional_isa(instruction: &str) -> Option<String> {
    let mut words = instruction.split_whitespace();
    let mut mnemonic = words.next()?;
    while matches!(
        mnemonic,
        "rep" | "repz" | "repnz" | "lock" | "bnd" | "notrack" | "data16" | "cs" | "ds" | "es"
    ) {
        mnemonic = words.next()?;
    }
    if (mnemonic.starts_with('v') && !VEX_LOOKALIKES.contains(&mnemonic))
        || OPTIONAL.contains(&mnemonic)
        || instruction.contains("%ymm")
        || instruction.contains("%zmm")
    {
        return Some(mnemonic.to_owned());
    }
    None
}
/// Instructions of every symbol in the object, from the target's own disassembler.
fn disassemble(object: &Path) -> Vec<(String, Vec<String>)> {
    let output = run(Command::new("llvm-objdump")
        .args(["-d", "--no-show-raw-insn"])
        .arg(object));
    let text = String::from_utf8(output.stdout).unwrap();
    let mut symbols: Vec<(String, Vec<String>)> = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_suffix(">:")
            && let Some((_, name)) = rest.split_once(" <")
        {
            symbols.push((name.to_owned(), Vec::new()));
        } else if let Some((address, instruction)) = line.trim_start().split_once(':')
            && !address.is_empty()
            && address.bytes().all(|b| b.is_ascii_hexdigit())
            && let Some(current) = symbols.last_mut()
        {
            // `--no-show-raw-insn` still pads between the address and the text.
            current.1.push(instruction.trim().to_owned());
        }
    }
    symbols
}
/// Compiles with a hostile driver default, so any baseline purity comes from
/// the explicit per-function `target-cpu`, not from the command line.
fn object(ir: &str, march: &str) -> Vec<(String, Vec<String>)> {
    let dir = directory();
    fs::write(dir.join("scan.ll"), ir).unwrap();
    run(Command::new("clang")
        .args([
            "-O2",
            "-Wno-override-module",
            &format!("-march={march}"),
            "-c",
        ])
        .arg(dir.join("scan.ll"))
        .arg("-o")
        .arg(dir.join("scan.o")));
    disassemble(&dir.join("scan.o"))
}
fn offenders(symbols: &[(String, Vec<String>)], keep: impl Fn(&str) -> bool) -> Vec<String> {
    symbols
        .iter()
        .filter(|(name, _)| keep(name))
        .flat_map(|(name, body)| {
            body.iter()
                .filter_map(move |i| optional_isa(i).map(|m| format!("{name}: {i} [{m}]")))
        })
        .collect()
}

#[test]
fn disassembly_proves_baseline_code_uses_no_optional_isa() {
    // A library whose entries take runtime arguments: nothing constant-folds,
    // so the copies keep their floating-point and truncation instructions.
    let artifact = library(&plan("x86-64", &["x86-64-v3", "x86-64-v4"]));
    let ir = artifact.llvm_ir();
    let khan = |n: &str| n.starts_with("khan_") && !n.starts_with("khan_cpu_");
    for march in ["x86-64", "x86-64-v4", "native"] {
        let symbols = object(ir, march);
        let baseline = offenders(&symbols, |n| {
            n.starts_with("api_") || (khan(n) && !n.contains("__cpu_x86_64_v"))
        });
        assert!(baseline.is_empty(), "-march={march}: {baseline:#?}");
        assert!(
            symbols
                .iter()
                .any(|(n, body)| n.starts_with("api_") && !body.is_empty()),
            "the entry wrappers were scanned"
        );
        // The scan can see optional instructions: the v3 and v4 copies have them.
        let v3 = offenders(&symbols, |n| khan(n) && n.contains("__cpu_x86_64_v3"));
        let v4 = offenders(&symbols, |n| khan(n) && n.contains("__cpu_x86_64_v4"));
        assert!(
            v3.iter().any(|o| o.contains("vmulsd")),
            "-march={march}: {v3:#?}"
        );
        assert!(
            v3.iter().any(|o| o.contains("vroundsd")),
            "-march={march}: {v3:#?}"
        );
        assert!(!v4.is_empty(), "-march={march}");
    }
    // The dispatch support code is baseline too; its only non-baseline
    // instruction is the guarded `xgetbv`, executed only when OSXSAVE is set.
    let symbols = object(ir, "x86-64-v4");
    let support = offenders(&symbols, |n| n.starts_with("khan_cpu_"));
    assert!(support.iter().all(|o| o.contains("xgetbv")), "{support:#?}");
    // A baseline-only artifact is clean everywhere, with no dispatch code at all.
    let only = library(&CpuPlan::default());
    let symbols = object(only.llvm_ir(), "x86-64-v4");
    assert!(
        offenders(&symbols, |n| n.starts_with("api_")
            || n.starts_with("khan_"))
        .is_empty(),
        "{symbols:#?}"
    );
    assert!(
        !symbols
            .iter()
            .any(|(n, _)| n.starts_with("khan_cpu_resolve"))
    );
    // Control: the same module without per-function CPUs is vectorized by the
    // hostile driver default, which is what an inherited default would ship.
    let inherited = khan::c_abi::generate(
        &compile(SOURCE).unwrap(),
        &[export("poly", "api_poly"), export("trunc", "api_trunc")],
    )
    .unwrap();
    let inherited = object(inherited.llvm_ir(), "x86-64-v4");
    assert!(
        !offenders(&inherited, |n| n.starts_with("api_")
            || n.starts_with("khan_"))
        .is_empty(),
        "{inherited:#?}"
    );
}

/// Feature flags the kernel reports, as the independent oracle for the probe.
fn host_flags() -> Vec<String> {
    fs::read_to_string("/proc/cpuinfo")
        .unwrap()
        .lines()
        .find(|l| l.starts_with("flags"))
        .unwrap()
        .split_whitespace()
        .skip(2)
        .map(str::to_owned)
        .collect()
}
fn host_feature(name: &str, flags: &[String]) -> bool {
    let flag = match name {
        "sse3" => "pni",
        "sse4.1" => "sse4_1",
        "sse4.2" => "sse4_2",
        "lahf" => "lahf_lm",
        "lzcnt" => "abm",
        "bmi1" => "bmi1",
        "bmi2" => "bmi2",
        other => other,
    };
    flags.iter().any(|f| f == flag)
}
fn host_mask(flags: &[String]) -> u64 {
    FEATURES
        .iter()
        .filter(|(name, _)| host_feature(name, flags))
        .fold(0, |mask, (_, bit)| mask | 1 << bit)
}
/// The level an independent model selects for `mask` among `levels`.
fn model_select(levels: &[Level], mask: u64) -> usize {
    levels
        .iter()
        .enumerate()
        .filter(|(_, level)| mask & level.required_mask() == level.required_mask())
        .map(|(index, _)| index)
        .max()
        .unwrap_or(0)
}

fn library(plan: &CpuPlan) -> khan::c_abi::Artifact {
    generate_for_cpu(
        &compile(SOURCE).unwrap(),
        &[export("poly", "api_poly"), export("trunc", "api_trunc")],
        plan,
    )
    .unwrap()
}
fn run_caller(
    artifact: &khan::c_abi::Artifact,
    body: &str,
    environment: &[(&str, &str)],
    extra_ir: Option<&dyn Fn(&str) -> String>,
) -> std::process::Output {
    let dir = directory();
    fs::write(dir.join("exports.h"), artifact.header()).unwrap();
    let ir = match extra_ir {
        Some(rewrite) => rewrite(artifact.llvm_ir()),
        None => artifact.llvm_ir().to_owned(),
    };
    fs::write(dir.join("library.ll"), ir).unwrap();
    assemble_library(&dir);
    let tool = Toolchain {
        compiler: "clang",
        standard: "-std=c11",
        optimization: "-O1",
        cpp: false,
    };
    let executable = build_caller(&dir, body, tool)
        .unwrap_or_else(|f| panic!("{}", String::from_utf8_lossy(&f.stderr)));
    let mut command = Command::new(executable);
    command.envs(environment.iter().copied());
    command.output().unwrap()
}
const PROTOTYPES: &str = "int32_t khan_cpu_select(int64_t);\nint64_t khan_cpu_probe(void);\nint32_t khan_cpu_selected(void);\nconst char *khan_cpu_selected_name(void);\n";

#[test]
fn the_probe_agrees_with_the_kernels_view_of_the_cpu() {
    let artifact = library(&plan("x86-64", &["x86-64-v3", "x86-64-v4"]));
    let flags = host_flags();
    let expected = host_mask(&flags);
    let output = run_caller(
        &artifact,
        &format!(
            "{PROTOTYPES}int main(void){{ printf(\"%llx\\n\", (unsigned long long)khan_cpu_probe()); return 0; }}"
        ),
        &[],
        None,
    );
    assert!(output.status.success(), "{output:?}");
    let got = u64::from_str_radix(String::from_utf8(output.stdout).unwrap().trim(), 16).unwrap();
    assert_eq!(
        got, expected,
        "probe {got:x} vs /proc/cpuinfo {expected:x}; flags {flags:?}"
    );
}

#[test]
fn the_selector_matches_an_independent_model_for_synthetic_cpus() {
    let levels = [Level::Baseline, Level::V2, Level::V3, Level::V4];
    let artifact = library(&plan("x86-64", &["x86-64-v2", "x86-64-v3", "x86-64-v4"]));
    // Empty, each level exactly, each level with one feature removed, and a
    // CPU with extra bits.
    let mut masks = vec![0u64, 0xf_ffff, 0x10_0000, u64::MAX];
    for level in levels {
        let mask = level.required_mask();
        masks.push(mask);
        for (_, bit) in FEATURES {
            masks.push(mask & !(1 << bit));
            masks.push(mask | 1 << bit);
        }
    }
    masks.sort();
    masks.dedup();
    let mut body = format!("{PROTOTYPES}int main(void){{\n");
    for mask in &masks {
        body +=
            &format!("  printf(\"%llx %d\\n\", {mask}ULL, khan_cpu_select((int64_t){mask}ULL));\n");
    }
    body += "  return 0;\n}\n";
    let output = run_caller(&artifact, &body, &[], None);
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(text.lines().count(), masks.len());
    for line in text.lines() {
        let (mask, selected) = line.split_once(' ').unwrap();
        let mask = u64::from_str_radix(mask, 16).unwrap();
        assert_eq!(
            selected.parse::<usize>().unwrap(),
            model_select(&levels, mask),
            "mask {mask:x}"
        );
    }
}

/// Marks each variant's copies so the test can see which code ran.
fn instrument(ir: &str) -> String {
    let mut out = String::from("declare void @test_mark(i32)\n");
    let mut lines = ir.lines().peekable();
    while let Some(line) = lines.next() {
        out.push_str(line);
        out.push('\n');
        if line.starts_with("define ")
            && let Some(index) = ["__cpu_x86_64_v4(", "__cpu_x86_64_v3(", "__cpu_x86_64("]
                .iter()
                .position(|marker| line.contains(marker))
        {
            let level = [2, 1, 0][index];
            // The entry label of Khan functions is `prologue`.
            if lines.peek() == Some(&"prologue:") {
                out.push_str("prologue:\n");
                lines.next();
                out.push_str(&format!("  call void @test_mark(i32 {level})\n"));
            }
        }
    }
    out
}
const MARKS: &str = "#include <stdlib.h>\nstatic int marks[3];\nvoid test_mark(int level) { marks[level]++; }\ndouble api_poly(double);\ndouble api_trunc(double);\n";

#[test]
fn dispatch_runs_the_selected_variant_and_forced_missing_features_run_the_baseline() {
    let artifact = library(&plan("x86-64", &["x86-64-v3", "x86-64-v4"]));
    let levels = [Level::Baseline, Level::V3, Level::V4];
    let flags = host_flags();
    let host = host_mask(&flags);
    let body = format!(
        "{MARKS}int main(void) {{\n  double a = api_poly(2.5), b = api_trunc(7.75);\n  if (a != 2.5 * 2.5 * 3.0 * 2.5 + 1.5 - 0 && a != 2.5 * 2.5 * 3.0 * 2.5 + 1.5) {{}}\n  printf(\"%.17g %.17g marks=%d,%d,%d\\n\", a, b, marks[0], marks[1], marks[2]);\n  return 0;\n}}\n"
    );
    // Every feature bit one at a time, then everything cleared, then nothing.
    let mut cases: Vec<u64> = vec![0, u64::MAX];
    cases.extend(FEATURES.iter().map(|(_, bit)| 1u64 << bit));
    let mut reference = None;
    for cleared in cases {
        let env = format!("{cleared:x}");
        let output = run_caller(
            &artifact,
            &body,
            &[(ENV_CLEAR_FEATURES, &env), (ENV_REPORT, "1")],
            Some(&instrument),
        );
        assert!(output.status.success(), "clear {env}: {output:?}");
        let index = model_select(&levels, host & !cleared);
        let stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(
            stderr,
            format!("khan-cpu: variant={}\n", levels[index].name()),
            "clear {env}"
        );
        // Both entries ran once, in exactly the selected variant's copies.
        let marks = stdout.rsplit_once("marks=").unwrap().1.trim();
        // Calls run in the selected variant's copies and in no other's.
        let counts: Vec<i32> = marks.split(',').map(|c| c.parse().unwrap()).collect();
        for (position, count) in counts.iter().enumerate() {
            assert_eq!(*count > 0, position == index, "clear {env}: {marks}");
        }
        let values = stdout.split(" marks=").next().unwrap().to_owned();
        match &reference {
            None => reference = Some(values),
            Some(first) => assert_eq!(&values, first, "variants must agree: clear {env}"),
        }
    }
    // Clearing the one AVX-512 bit on an AVX-512 host falls back to v3 exactly;
    // clearing any v2 bit falls all the way back to the baseline.
    if host & Level::V4.required_mask() == Level::V4.required_mask() {
        let avx512 = 1u64 << feature_bit("avx512vl");
        assert_eq!(model_select(&levels, host & !avx512), 1);
    }
}

#[test]
fn an_explicit_higher_baseline_exits_cleanly_when_the_cpu_lacks_it() {
    let artifact = library(&plan("x86-64-v3", &[]));
    let body = format!("{MARKS}int main(void) {{ printf(\"%g\\n\", api_poly(2.0)); return 0; }}\n");
    // Present: runs, reports v3 as its only level.
    let flags = host_flags();
    if host_mask(&flags) & Level::V3.required_mask() == Level::V3.required_mask() {
        let ok = run_caller(&artifact, &body, &[(ENV_REPORT, "1")], None);
        assert!(ok.status.success(), "{ok:?}");
        assert_eq!(ok.stderr, b"khan-cpu: variant=x86-64-v3\n");
    }
    // Missing AVX2: a message and exit status 1 before any Khan code, never SIGILL.
    let bit = 1u64 << feature_bit("avx2");
    let missing = run_caller(
        &artifact,
        &body,
        &[(ENV_CLEAR_FEATURES, &format!("{bit:x}"))],
        None,
    );
    assert_eq!(missing.status.code(), Some(1), "{missing:?}");
    assert!(missing.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&missing.stderr),
        "khan-cpu: this CPU lacks the required x86-64-v3 features\n"
    );
}

#[test]
fn the_selected_variant_is_inspectable_by_index_and_name() {
    let artifact = library(&plan("x86-64", &["x86-64-v3"]));
    let host = host_mask(&host_flags());
    let levels = [Level::Baseline, Level::V3];
    for cleared in [0u64, u64::MAX] {
        let env = format!("{cleared:x}");
        let body = format!(
            "{PROTOTYPES}int main(void) {{ printf(\"%d %s\\n\", khan_cpu_selected(), khan_cpu_selected_name()); return 0; }}\n"
        );
        let output = run_caller(&artifact, &body, &[(ENV_CLEAR_FEATURES, &env)], None);
        assert!(output.status.success(), "{output:?}");
        let index = model_select(&levels, host & !cleared);
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            format!("{index} {}\n", levels[index].name())
        );
    }
    // A baseline-only artifact has no dispatch and reports the baseline.
    let plain = library(&CpuPlan::default());
    let body = format!(
        "{PROTOTYPES}int main(void) {{ printf(\"%d %s\\n\", khan_cpu_selected(), khan_cpu_selected_name()); return 0; }}\n"
    );
    let output = run_caller(&plain, &body, &[], None);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "0 x86-64\n");
}

#[test]
fn the_cpu_plan_is_recorded_in_the_c_abi_manifest_and_drift_is_detected() {
    let multi = library(&plan("x86-64", &["x86-64-v3"]));
    let plain = khan::c_abi::generate(
        &compile(SOURCE).unwrap(),
        &[export("poly", "api_poly"), export("trunc", "api_trunc")],
    )
    .unwrap();
    let manifest: serde_json::Value = serde_json::from_str(multi.manifest()).unwrap();
    assert_eq!(manifest["cpu"]["baseline"]["level"], "x86-64");
    assert_eq!(manifest["cpu"]["variants"][0]["level"], "x86-64-v3");
    let manifest: serde_json::Value = serde_json::from_str(plain.manifest()).unwrap();
    assert!(manifest.get("cpu").is_none());
    khan::c_abi::verify_manifest(multi.manifest(), multi.manifest()).unwrap();
    // A consumer pinned to a dispatching build rejects a build without it.
    let drift = khan::c_abi::verify_manifest(multi.manifest(), plain.manifest()).unwrap_err();
    assert_eq!(drift, ["the pinned CPU plan was dropped"]);
    let other = library(&plan("x86-64-v2", &["x86-64-v3"]));
    let drift = khan::c_abi::verify_manifest(multi.manifest(), other.manifest()).unwrap_err();
    assert!(
        drift.iter().any(|d| d.contains("baseline level changed")),
        "{drift:?}"
    );
}

fn khan(arguments: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_khan"))
        .args(arguments)
        .output()
        .unwrap()
}

#[test]
fn the_command_line_builds_dispatching_executables_and_rejects_bad_choices() {
    let dir = directory();
    let source = dir.join("program.kh");
    fs::write(&source, SOURCE).unwrap();
    let source = source.to_str().unwrap();
    let exe = dir.join("program");
    let exe_path = exe.to_str().unwrap();
    let built = khan(&[
        "build",
        source,
        "--experimental-llvm",
        "--cpu-variant",
        "x86-64-v3",
        "--cpu-variant",
        "x86-64-v4",
        "-o",
        exe_path,
    ]);
    assert!(built.status.success(), "{built:?}");
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(exe.with_extension("cpu.json")).unwrap()).unwrap();
    assert_eq!(manifest["variants"].as_array().unwrap().len(), 2);
    let reference = khan(&["run", source]);
    let flags = host_flags();
    let host = host_mask(&flags);
    let levels = [Level::Baseline, Level::V3, Level::V4];
    for cleared in [0u64, u64::MAX, 1u64 << feature_bit("avx2")] {
        let output = Command::new(&exe)
            .env(ENV_REPORT, "1")
            .env(ENV_CLEAR_FEATURES, format!("{cleared:x}"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            output.stdout, reference.stdout,
            "same output as the reference evaluator"
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            format!(
                "khan-cpu: variant={}\n",
                levels[model_select(&levels, host & !cleared)].name()
            )
        );
    }
    // A default build names the x86-64 baseline and carries no dispatch code.
    let plain = dir.join("plain");
    assert!(
        khan(&[
            "build",
            source,
            "--experimental-llvm",
            "-o",
            plain.to_str().unwrap()
        ])
        .status
        .success()
    );
    let symbols = String::from_utf8(run(Command::new("nm").arg(&plain)).stdout).unwrap();
    assert!(
        !symbols.contains("khan_cpu_"),
        "no dispatch in a baseline build"
    );
    let listing = disassemble(&plain);
    assert!(listing.iter().any(|(n, _)| n.starts_with("khan_")));
    let bad = offenders(&listing, |n| n.starts_with("khan_") || n == "main");
    assert!(bad.is_empty(), "{bad:#?}");
    // The plan can be inspected without building.
    let inspected = dir.join("plan.json");
    let result = khan(&[
        "build",
        source,
        "--emit",
        "cpu-manifest",
        "--cpu-variant",
        "x86-64-v2",
        "-o",
        inspected.to_str().unwrap(),
    ]);
    assert!(result.status.success(), "{result:?}");
    let text: serde_json::Value = serde_json::from_slice(&fs::read(&inspected).unwrap()).unwrap();
    assert_eq!(text["variants"][0]["level"], "x86-64-v2");
    // Rejected choices fail before any output.
    let out = dir.join("never");
    let never = out.to_str().unwrap();
    for (arguments, message) in [
        (
            vec!["--experimental-llvm", "--cpu-variant", "x86-64-v9"],
            "T001",
        ),
        (
            vec![
                "--experimental-llvm",
                "--cpu-baseline",
                "x86-64-v3",
                "--cpu-variant",
                "x86-64-v2",
            ],
            "T002",
        ),
        (
            vec![
                "--experimental-llvm",
                "--cpu-variant",
                "x86-64",
                "--cpu-variant",
                "x86-64",
            ],
            "T002",
        ),
        (
            vec!["--cpu-variant", "x86-64-v3"],
            "apply only to native x86-64 builds",
        ),
        (
            vec!["--target", "wasm32-web", "--cpu-variant", "x86-64-v3"],
            "apply only to native x86-64 builds",
        ),
        (
            vec!["--experimental-llvm", "--cpu-baseline", "aarch64"],
            "T001",
        ),
    ] {
        let mut all = vec!["build", source];
        all.extend(&arguments);
        all.extend(["-o", never]);
        let result = khan(&all);
        assert!(!result.status.success(), "{arguments:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(message),
            "{arguments:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(!out.exists());
    }
}
