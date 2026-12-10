//! P002-T02/T03 cross-compiled native executables through the real `khan` CLI:
//! `--target aarch64-unknown-linux-musl --experimental-llvm`. Artifacts are inspected as ELF
//! files and executed under an explicitly named user-mode emulator (`qemu-aarch64-static`), never
//! through binfmt and never presented as hardware execution. With no emulator the execution
//! tests state that and return, unless `KHAN_REQUIRE_EMULATOR` is set, which makes it a failure.
//! The build tests need only the pinned Rust toolchain's AArch64 musl standard library.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[path = "common/exec_fixture.rs"]
mod exec_fixture;
use khan::digest::sha256_hex;
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const TARGET: &str = "aarch64-unknown-linux-musl";
const EMULATOR: &str = "qemu-aarch64-static";
/// Scalar integer, wrapping and shift edge cases plus f32/f64 arithmetic and a trap.
const EDGES: &str = "fn main(){-7 3 / println -7 3 % println -8 2 >> println 1 63 << println 2147483647i32 1i32 + println 1.5f64 2.25f64 * println 1.0f32 3.0f32 / println}";
const TRAP: &str = "fn main(){1 println 1 0 / println}";

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("khan-cross-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, text).unwrap();
        path
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn khan(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_khan"))
        .args(arguments)
        .output()
        .unwrap()
}
fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}
fn build(source: &Path, output: &Path, extra: &[&str]) -> Output {
    let mut arguments = vec![
        "build",
        source.to_str().unwrap(),
        "--experimental-llvm",
        "-o",
        output.to_str().unwrap(),
    ];
    arguments.extend_from_slice(extra);
    khan(&arguments)
}
fn cross(source: &Path, output: &Path) -> Output {
    build(source, output, &["--target", TARGET])
}
fn emulator() -> Option<PathBuf> {
    let found = std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join(EMULATOR))
            .find(|candidate| candidate.is_file())
    });
    if found.is_none() {
        assert!(
            std::env::var_os("KHAN_REQUIRE_EMULATOR").is_none(),
            "{EMULATOR} required but not on PATH"
        );
        eprintln!(
            "EMULATOR NOT AVAILABLE: {EMULATOR}; AArch64 executables were built but not executed"
        );
    }
    found
}
fn run_emulated(emulator: &Path, executable: &Path) -> Output {
    Command::new(emulator).arg(executable).output().unwrap()
}
fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap())
}

#[test]
fn cross_build_makes_a_static_aarch64_elf_and_a_target_record_that_binds_every_input() {
    let scratch = Scratch::new("elf");
    let source = scratch.write("edges.kh", EDGES);
    let exe = scratch.path("edges.arm");
    let built = cross(&source, &exe);
    assert!(built.status.success(), "{}", stderr(&built));
    let bytes = fs::read(&exe).unwrap();
    assert_eq!(&bytes[..4], b"\x7fELF");
    assert_eq!((bytes[4], bytes[5]), (2, 1), "ELF64 little endian");
    assert_eq!(u16_at(&bytes, 16), 2, "ET_EXEC: static, non-PIE");
    assert_eq!(u16_at(&bytes, 18), 183, "EM_AARCH64");
    // No program interpreter and no dynamic section: nothing from the host loader or libc.
    let program_headers = u64::from_le_bytes(bytes[32..40].try_into().unwrap()) as usize;
    let (entry_size, count) = (u16_at(&bytes, 54) as usize, u16_at(&bytes, 56) as usize);
    for index in 0..count {
        let kind = u32::from_le_bytes(
            bytes[program_headers + index * entry_size..][..4]
                .try_into()
                .unwrap(),
        );
        assert!(kind != 3 && kind != 2, "PT_INTERP/PT_DYNAMIC present");
    }
    let record_path = scratch.path("edges.arm.target.json");
    let text = fs::read_to_string(&record_path).unwrap();
    let record: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(record["format"], "khan-cross-target-record");
    assert_eq!(record["target"]["triple"], TARGET);
    assert_eq!(record["qualification"], "not-qualified");
    assert!(
        record["execution"]
            .as_str()
            .unwrap()
            .contains("not executed")
    );
    assert_eq!(record["artifacts"]["executableSha256"], sha256_hex(&bytes));
    // The record's sysroot digests are the bytes of the files the link consumed.
    let directory = PathBuf::from(record["sysroot"]["directory"].as_str().unwrap());
    let files = record["sysroot"]["files"].as_array().unwrap();
    assert_eq!(
        files
            .iter()
            .map(|f| f["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["crt1.o", "crti.o", "libc.a", "libunwind.a", "crtn.o"]
    );
    for file in files {
        let on_disk = fs::read(directory.join(file["name"].as_str().unwrap())).unwrap();
        assert_eq!(file["bytes"].as_u64().unwrap() as usize, on_disk.len());
        assert_eq!(file["sha256"], sha256_hex(&on_disk));
    }
    // clang and ld.lld are recorded as identities (path, resolved path, bytes digest, version line);
    // rustc is its version line.
    for tool in ["clang", "ld.lld"] {
        let identity = &record["tools"][tool];
        assert!(
            identity["version"].as_str().unwrap().contains("23."),
            "{tool}"
        );
        let resolved = fs::read(identity["resolvedPath"].as_str().unwrap()).unwrap();
        assert_eq!(
            identity["sha256"],
            sha256_hex(&resolved),
            "{tool} digest is the resolved tool's bytes"
        );
    }
    assert!(
        record["tools"]["rustc"]
            .as_str()
            .unwrap()
            .starts_with("rustc ")
    );
    // The record is produced even though nothing ran: a second build is byte-identical in
    // everything that is a pure function of the inputs.
    let again = scratch.path("again.arm");
    assert!(cross(&source, &again).status.success());
    let second: Value =
        serde_json::from_str(&fs::read_to_string(scratch.path("again.arm.target.json")).unwrap())
            .unwrap();
    assert_eq!(
        record["artifacts"], second["artifacts"],
        "reproducible build"
    );
    assert_eq!(fs::read(&again).unwrap(), bytes);
}

#[test]
fn emulated_aarch64_output_equals_native_x86_output_for_values_wrapping_floats_and_traps() {
    let Some(emulator) = emulator() else { return };
    let scratch = Scratch::new("diff");
    for (name, text) in [("edges", EDGES), ("trap", TRAP)] {
        let source = scratch.write(&format!("{name}.kh"), text);
        let (host, arm) = (
            scratch.path(&format!("{name}.host")),
            scratch.path(&format!("{name}.arm")),
        );
        assert!(build(&source, &host, &[]).status.success());
        let built = cross(&source, &arm);
        assert!(built.status.success(), "{}", stderr(&built));
        let native = Command::new(&host).output().unwrap();
        let emulated = run_emulated(&emulator, &arm);
        assert_eq!(emulated.stdout, native.stdout, "{name}: stdout");
        assert_eq!(emulated.stderr, native.stderr, "{name}: stderr");
        assert_eq!(emulated.status.code(), native.status.code(), "{name}: exit");
        // The reference interpreter is a third, independent observer.
        let reference = khan(&["run", source.to_str().unwrap()]);
        assert_eq!(
            emulated.stdout, reference.stdout,
            "{name}: reference stdout"
        );
        assert_eq!(
            emulated.status.code(),
            reference.status.code(),
            "{name}: reference exit"
        );
    }
    let trap = run_emulated(&emulator, &scratch.path("trap.arm"));
    assert_eq!(trap.status.code(), Some(1));
    assert!(stderr(&trap).contains("R001"), "{}", stderr(&trap));
    assert_eq!(
        String::from_utf8_lossy(&trap.stdout),
        "1\n",
        "output before the trap is kept"
    );
    let edges = run_emulated(&emulator, &scratch.path("edges.arm"));
    assert_eq!(
        String::from_utf8_lossy(&edges.stdout),
        "-2\n-1\n-2\n-9223372036854775808\n-2147483648\n3.375\n0.33333334\n"
    );
}

#[test]
fn shipped_examples_agree_between_host_and_emulated_aarch64() {
    let Some(emulator) = emulator() else { return };
    let scratch = Scratch::new("examples");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let mut compared = 0;
    for name in ["loop.kh", "square.kh"] {
        let source = root.join(name);
        let (host, arm) = (scratch.path("host"), scratch.path("arm"));
        let _ = (fs::remove_file(&host), fs::remove_file(&arm));
        let native = build(&source, &host, &[]);
        if !native.status.success() {
            continue;
        }
        let built = cross(&source, &arm);
        assert!(built.status.success(), "{name}: {}", stderr(&built));
        let a = Command::new(&host).output().unwrap();
        let b = run_emulated(&emulator, &arm);
        assert_eq!(
            (a.stdout, a.status.code()),
            (b.stdout, b.status.code()),
            "{name}"
        );
        compared += 1;
    }
    assert!(
        compared >= 1,
        "at least one shipped example builds natively"
    );
}

#[test]
fn unsupported_combinations_are_typed_refusals_and_publish_nothing() {
    let scratch = Scratch::new("refuse");
    let source = scratch.write("edges.kh", EDGES);
    let out = scratch.path("out.arm");
    let c_file = scratch.write("f.c", "int f(void){return 1;}\n");
    let cases: [(&[&str], &str); 6] = [
        (
            &[
                "build",
                source.to_str().unwrap(),
                "--target",
                TARGET,
                "-o",
                out.to_str().unwrap(),
            ],
            "B011",
        ),
        (
            &[
                "build",
                source.to_str().unwrap(),
                "--experimental-llvm",
                "--target",
                TARGET,
                "--emit",
                "llvm",
                "-o",
                out.to_str().unwrap(),
            ],
            "B011",
        ),
        (
            &[
                "build",
                source.to_str().unwrap(),
                "--experimental-llvm",
                "--target",
                TARGET,
                "--link-c",
                c_file.to_str().unwrap(),
                "-o",
                out.to_str().unwrap(),
            ],
            "link-c",
        ),
        (
            &[
                "build",
                source.to_str().unwrap(),
                "--experimental-llvm",
                "--target",
                TARGET,
                "--cpu-baseline",
                "x86-64",
                "-o",
                out.to_str().unwrap(),
            ],
            "x86-64",
        ),
        (
            &[
                "build",
                source.to_str().unwrap(),
                "--experimental-llvm",
                "--target",
                "aarch64-unknown-linux-gnu",
                "-o",
                out.to_str().unwrap(),
            ],
            "needs an explicit glibc sysroot",
        ),
        (
            &[
                "build",
                source.to_str().unwrap(),
                "--experimental-llvm",
                "--target",
                "riscv64gc-unknown-linux-musl",
                "-o",
                out.to_str().unwrap(),
            ],
            "unsupported target",
        ),
    ];
    for (arguments, expected) in cases {
        // The glibc target is supported with an explicit sysroot; the refusal under test is its absence.
        let output = Command::new(env!("CARGO_BIN_EXE_khan"))
            .args(arguments)
            .env_remove("KHAN_AARCH64_GLIBC_SYSROOT")
            .output()
            .unwrap();
        assert!(!output.status.success(), "{arguments:?}");
        assert!(
            stderr(&output).contains(expected),
            "{arguments:?}: {}",
            stderr(&output)
        );
        assert!(!out.exists(), "{arguments:?} published an artifact");
        assert!(!scratch.path("out.arm.target.json").exists());
    }
    // A data language profile is outside the scalar cross scope.
    let records = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/records.kh");
    let output = khan(&[
        "build",
        records.to_str().unwrap(),
        "--experimental-llvm",
        "--target",
        TARGET,
        "--language-profile",
        "data-types-experiment-0",
        "-o",
        out.to_str().unwrap(),
    ]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("B011"), "{}", stderr(&output));
    assert!(!out.exists());
}

#[test]
fn a_missing_aarch64_standard_library_is_a_typed_refusal_not_a_host_fallback() {
    // A rustc whose sysroot has no aarch64-unknown-linux-musl library: a stub that reports a
    // directory without it. The build must fail naming the missing library and publish nothing.
    let scratch = Scratch::new("nostd");
    let source = scratch.write("edges.kh", "fn main(){1 println}");
    let stub = scratch.path("bin");
    fs::create_dir(&stub).unwrap();
    let real = Command::new("rustc")
        .args(["--print", "sysroot"])
        .output()
        .unwrap();
    let real = String::from_utf8_lossy(&real.stdout).trim().to_owned();
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = \"--print\" ] && [ \"$2\" = \"sysroot\" ]; then echo {}; exit 0; fi\nif [ \"$1\" = \"-vV\" ]; then exec {real}/bin/rustc -vV; fi\nfor a in \"$@\"; do if [ \"$a\" = \"aarch64-unknown-linux-musl\" ]; then echo 'error[E0463]: can not find crate for `std`' >&2; exit 1; fi; done\nexec {real}/bin/rustc \"$@\"\n",
        scratch.0.display()
    );
    let path = stub.join("rustc");
    exec_fixture::install_executable(&path, script.as_bytes(), 0o755);
    let out = scratch.path("out.arm");
    let existing = std::env::var("PATH").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_khan"))
        .env("PATH", format!("{}:{existing}", stub.display()))
        .args([
            "build",
            source.to_str().unwrap(),
            "--experimental-llvm",
            "--target",
            TARGET,
            "-o",
            out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        !out.exists(),
        "nothing published when the standard library is missing"
    );
    assert!(!scratch.path("out.arm.target.json").exists());
}

/// The glibc target links dynamically against an explicit sysroot (`KHAN_AARCH64_GLIBC_SYSROOT`, no default).
/// Without that variable the build tests above already pin the typed refusal; this one needs the extracted sysroot.
#[test]
fn glibc_cross_build_with_an_explicit_sysroot_is_a_dynamic_elf_whose_record_binds_the_sysroot_files()
 {
    let Some(sysroot) = std::env::var_os("KHAN_AARCH64_GLIBC_SYSROOT").map(PathBuf::from) else {
        assert!(
            std::env::var_os("KHAN_REQUIRE_GLIBC_SYSROOT").is_none(),
            "KHAN_AARCH64_GLIBC_SYSROOT required"
        );
        eprintln!(
            "GLIBC SYSROOT NOT AVAILABLE: set KHAN_AARCH64_GLIBC_SYSROOT to an extracted AArch64 glibc sysroot"
        );
        return;
    };
    let scratch = Scratch::new("glibc");
    let source = scratch.write("edges.kh", EDGES);
    let exe = scratch.path("edges.arm");
    let built = build(&source, &exe, &["--target", "aarch64-unknown-linux-gnu"]);
    assert!(built.status.success(), "{}", stderr(&built));
    let bytes = fs::read(&exe).unwrap();
    assert_eq!(&bytes[..4], b"\x7fELF");
    assert_eq!(u16_at(&bytes, 18), 183, "EM_AARCH64");
    let program_headers = u64::from_le_bytes(bytes[32..40].try_into().unwrap()) as usize;
    let (entry_size, count) = (u16_at(&bytes, 54) as usize, u16_at(&bytes, 56) as usize);
    let kinds: Vec<u32> = (0..count)
        .map(|index| {
            u32::from_le_bytes(
                bytes[program_headers + index * entry_size..][..4]
                    .try_into()
                    .unwrap(),
            )
        })
        .collect();
    assert!(
        kinds.contains(&3) && kinds.contains(&2),
        "dynamic glibc executable has PT_INTERP and PT_DYNAMIC"
    );
    let record: Value =
        serde_json::from_str(&fs::read_to_string(scratch.path("edges.arm.target.json")).unwrap())
            .unwrap();
    assert_eq!(record["target"]["triple"], "aarch64-unknown-linux-gnu");
    assert_eq!(record["qualification"], "not-qualified");
    assert_eq!(
        record["sysroot"]["directory"],
        sysroot.display().to_string()
    );
    for file in record["sysroot"]["files"].as_array().unwrap() {
        let on_disk = fs::read(sysroot.join(file["name"].as_str().unwrap())).unwrap();
        assert_eq!(file["sha256"], sha256_hex(&on_disk));
    }
    // A missing sysroot directory is a typed refusal that publishes nothing.
    let missing = scratch.path("absent-sysroot");
    let refused = Command::new(env!("CARGO_BIN_EXE_khan"))
        .args([
            "build",
            source.to_str().unwrap(),
            "--experimental-llvm",
            "--target",
            "aarch64-unknown-linux-gnu",
            "-o",
            scratch.path("none.arm").to_str().unwrap(),
        ])
        .env("KHAN_AARCH64_GLIBC_SYSROOT", &missing)
        .output()
        .unwrap();
    assert!(!refused.status.success() && stderr(&refused).contains("is not a directory"));
    assert!(!scratch.path("none.arm").exists());
}
