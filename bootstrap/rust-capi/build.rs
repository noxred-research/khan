//! Enforce the comparison SDK version without compiling a C++ adapter.
use std::{env, path::PathBuf, process::Command};

fn main() {
    for variable in ["MLIR_SYS_230_PREFIX", "PATH"] {
        println!("cargo:rerun-if-env-changed={variable}");
    }
    println!("cargo:rerun-if-changed=build.rs");
    assert_eq!(env::var("CARGO_CFG_TARGET_OS").unwrap(), "linux");
    assert_eq!(env::var("CARGO_CFG_TARGET_POINTER_WIDTH").unwrap(), "64");
    assert_eq!(env::var("HOST").unwrap(), env::var("TARGET").unwrap());
    let config = env::var_os("MLIR_SYS_220_PREFIX")
        .map(|prefix| PathBuf::from(prefix).join("bin/llvm-config"))
        .unwrap_or_else(|| PathBuf::from("llvm-config"));
    let version = Command::new(config)
        .arg("--version")
        .output()
        .expect("run explicitly selected llvm-config");
    assert!(
        version.status.success(),
        "LLVM version probe failed: {}",
        String::from_utf8_lossy(&version.stderr)
    );
    assert_eq!(String::from_utf8(version.stdout).unwrap().trim(), "23.1.7");
}
