//! Shared harness for the C ABI integration tests: generated artifacts are
//! assembled with `llvm-as`, linked with the matching Rust runtime and run
//! against C and C++ translation units from several real compilers.
//! Each test crate uses a subset of the helpers, as in the other shared
//! test modules.
#![allow(dead_code)]
use khan::{
    Limits,
    c_abi::{Artifact, Export},
    check::{CheckedProgram, LanguageProfile},
    compile_with_profile,
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::{
        LazyLock,
        atomic::{AtomicUsize, Ordering},
    },
};

pub fn checked(source: &str) -> CheckedProgram {
    compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap()
}
pub fn export(function: &str, symbol: &str) -> Export {
    Export {
        function: function.into(),
        symbol: symbol.into(),
    }
}
pub fn directory() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
        "target/c-abi-aggregate-tests/{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&path).unwrap();
    path
}
static RUNTIME: LazyLock<PathBuf> = LazyLock::new(|| {
    let path = directory().join("libkhan_runtime.a");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let result = Command::new("rustc")
        .arg(root.join("runtime/native.rs"))
        .args([
            "--crate-type=staticlib",
            "--edition=2024",
            "-C",
            "panic=abort",
            "-O",
            "-o",
        ])
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    path
});
pub fn run(command: &mut Command) -> Output {
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{command:?}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

/// One C-side compiler configuration: the library is always compiled by clang
/// from the generated LLVM; only the foreign translation unit's compiler varies.
#[derive(Clone, Copy)]
pub struct Toolchain {
    pub compiler: &'static str,
    pub standard: &'static str,
    pub optimization: &'static str,
    pub cpp: bool,
}
pub const CALLERS: &[Toolchain] = &[
    Toolchain {
        compiler: "clang",
        standard: "-std=c11",
        optimization: "-O0",
        cpp: false,
    },
    Toolchain {
        compiler: "clang",
        standard: "-std=c11",
        optimization: "-O2",
        cpp: false,
    },
    Toolchain {
        compiler: "gcc",
        standard: "-std=c11",
        optimization: "-O2",
        cpp: false,
    },
    Toolchain {
        compiler: "clang++",
        standard: "-std=c++17",
        optimization: "-O2",
        cpp: true,
    },
    Toolchain {
        compiler: "g++",
        standard: "-std=c++17",
        optimization: "-O1",
        cpp: true,
    },
];

pub fn write_library(artifact: &Artifact, dir: &Path) {
    fs::write(dir.join("exports.h"), artifact.header()).unwrap();
    fs::write(dir.join("library.ll"), artifact.llvm_ir()).unwrap();
    assemble_library(dir);
}
pub fn assemble_library(dir: &Path) {
    run(Command::new("llvm-as")
        .arg(dir.join("library.ll"))
        .arg("-o")
        .arg(dir.join("library.bc")));
    run(Command::new("clang")
        .args(["-O2", "-Wno-override-module", "-c"])
        .arg(dir.join("library.ll"))
        .arg("-o")
        .arg(dir.join("library.o")));
}
/// Compiles `body` (after the generated header, included twice on purpose) with
/// `tool` and links it with the library. `Err` carries the failing command's
/// output.
pub fn build_caller(dir: &Path, body: &str, tool: Toolchain) -> Result<PathBuf, Output> {
    let extension = if tool.cpp { "cpp" } else { "c" };
    let caller = dir.join(format!("caller.{extension}"));
    fs::write(
        &caller,
        format!(
            "#include \"exports.h\"\n#include \"exports.h\"\n#include <assert.h>\n#include <stdio.h>\n#include <string.h>\n#include <stddef.h>\n{body}\n"
        ),
    )
    .unwrap();
    let object = dir.join(format!("caller-{}-{}.o", tool.compiler, tool.optimization));
    let compiled = Command::new(tool.compiler)
        .args([
            tool.standard,
            "-Wall",
            "-Wextra",
            "-Werror",
            tool.optimization,
            "-c",
        ])
        .arg(&caller)
        .arg("-o")
        .arg(&object)
        .output()
        .unwrap();
    if !compiled.status.success() {
        return Err(compiled);
    }
    let executable = dir.join(format!("caller-{}-{}", tool.compiler, tool.optimization));
    let linked = Command::new(if tool.cpp { "clang++" } else { "clang" })
        .arg(&object)
        .arg(dir.join("library.o"))
        .arg(&*RUNTIME)
        // The host gcc/g++ objects are position-dependent; the pinned clang links PIE by default.
        .args(["-no-pie", "-ldl", "-lpthread", "-lm", "-o"])
        .arg(&executable)
        .output()
        .unwrap();
    if !linked.status.success() {
        return Err(linked);
    }
    Ok(executable)
}
/// Runs a whole translation unit (with its own `main`) under every toolchain;
/// each run must succeed and print exactly `ok`.
pub fn every_program(artifact: &Artifact, program: &str) {
    let dir = directory();
    write_library(artifact, &dir);
    for tool in CALLERS {
        let executable = build_caller(&dir, program, *tool).unwrap_or_else(|failure| {
            panic!(
                "{} {} {}:\n{}",
                tool.compiler,
                tool.standard,
                tool.optimization,
                String::from_utf8_lossy(&failure.stderr)
            )
        });
        let output = Command::new(executable).output().unwrap();
        assert!(
            output.status.success() && output.stdout == b"ok\n",
            "{} {} {}: {output:?}",
            tool.compiler,
            tool.standard,
            tool.optimization
        );
    }
}
/// Runs `body` as `main` under every toolchain.
pub fn every_caller(artifact: &Artifact, body: &str) {
    every_program(artifact, &format!("int main(void){{{body}}}"));
}

pub struct Shape {
    pub name: &'static str,
    pub fields: &'static [(&'static str, &'static str)],
}
/// Chosen to cover every System V classification the generator can produce:
/// one INTEGER eightbyte (4 and 8 bytes), one SSE eightbyte (float, two floats,
/// double), mixed INTEGER/SSE eightbytes in both orders, a 12-byte tail, mixed
/// alignment with padding, and records beyond 16 bytes that go through memory.
pub const SHAPES: &[Shape] = &[
    Shape {
        name: "S4",
        fields: &[("a", "i32")],
    },
    Shape {
        name: "F4",
        fields: &[("a", "f32")],
    },
    Shape {
        name: "B4",
        fields: &[("a", "bool")],
    },
    Shape {
        name: "I8",
        fields: &[("a", "i64")],
    },
    Shape {
        name: "D8",
        fields: &[("a", "f64")],
    },
    Shape {
        name: "S8",
        fields: &[("a", "i32"), ("b", "f32")],
    },
    Shape {
        name: "F8",
        fields: &[("a", "f32"), ("b", "f32")],
    },
    Shape {
        name: "Flags",
        fields: &[("a", "bool"), ("b", "bool")],
    },
    Shape {
        name: "S16",
        fields: &[("a", "i64"), ("b", "f64")],
    },
    Shape {
        name: "R16",
        fields: &[("a", "f64"), ("b", "i64")],
    },
    Shape {
        name: "D16",
        fields: &[("a", "f64"), ("b", "f64")],
    },
    Shape {
        name: "I16",
        fields: &[("a", "i64"), ("b", "i64")],
    },
    Shape {
        name: "P16",
        fields: &[("a", "i32"), ("b", "i64")],
    },
    Shape {
        name: "Q16",
        fields: &[("a", "f32"), ("b", "f64")],
    },
    Shape {
        name: "T12",
        fields: &[("a", "i32"), ("b", "i32"), ("c", "i32")],
    },
    Shape {
        name: "F12",
        fields: &[("a", "f32"), ("b", "f32"), ("c", "f32")],
    },
    Shape {
        name: "M12",
        fields: &[("a", "i32"), ("b", "f32"), ("c", "bool")],
    },
    Shape {
        name: "Mixed",
        fields: &[("a", "i32"), ("b", "i64"), ("c", "f32"), ("d", "bool")],
    },
    Shape {
        name: "Big",
        fields: &[("a", "i64"), ("b", "i64"), ("c", "i64")],
    },
    Shape {
        name: "Wide",
        fields: &[("a", "f64"), ("b", "f64"), ("c", "f64"), ("d", "f64")],
    },
    Shape {
        name: "Pad17",
        fields: &[("a", "i64"), ("b", "i64"), ("c", "i32")],
    },
    Shape {
        name: "Five",
        fields: &[
            ("a", "i32"),
            ("b", "i32"),
            ("c", "f32"),
            ("d", "i32"),
            ("e", "bool"),
        ],
    },
];

pub fn c_type(khan: &str) -> &'static str {
    match khan {
        "i32" => "int32_t",
        "i64" => "int64_t",
        "f32" => "float",
        "f64" => "double",
        "bool" => "uint32_t",
        other => panic!("{other}"),
    }
}
/// Deterministic, field-specific values distinct across fields and shapes.
pub fn c_value(khan: &str, seed: usize) -> String {
    match khan {
        "i32" => format!("{}", 1_000 + 7 * seed as i32),
        "i64" => format!("INT64_C({})", 0x1122_3344_5566_0000_i64 + 3 * seed as i64),
        "f32" => format!("{}.25f", 2 + seed),
        "f64" => format!("-{}.5", 3 + 2 * seed),
        "bool" => "1".into(),
        other => panic!("{other}"),
    }
}
/// The record declarations of every shape, one per line.
pub fn shape_records() -> String {
    SHAPES
        .iter()
        .map(|shape| {
            let fields = shape
                .fields
                .iter()
                .map(|(n, t)| format!("{n} {t}"))
                .collect::<Vec<_>>()
                .join(", ");
            format!("record {} {{ {fields} }}\n", shape.name)
        })
        .collect()
}
