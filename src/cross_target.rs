//! Explicit cross-compilation targets for native Khan executables (binary-only module).
//!
//! `--target aarch64-unknown-linux-musl|gnu` builds the same checked LLVM the x86-64 route
//! emits, with the same Rust runtime archive, for AArch64 Linux. The runtime is compiled with
//! `rustc --target`, the LLVM text is compiled and the final link is done by Clang with LLD,
//! never against the host's libc. The musl target links statically against the objects inside
//! the Rust toolchain's own `self-contained` directory. The glibc target links dynamically
//! against an explicit sysroot named by `KHAN_AARCH64_GLIBC_SYSROOT` (extracted from pinned
//! distribution packages; there is no default and no discovery). Every consumed sysroot file is
//! digested into the target record that is published next to the executable, together with the
//! resolved path and digest of the Clang and LLD that ran.
//!
//! Building is not support: the record says `qualification: not-qualified`, and an artifact is
//! only ever executed by tests that name the executor (an emulator or a physical AArch64 CPU).
use serde_json::json;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;

pub const RECORD_FORMAT: &str = "khan-cross-target-record";
pub const RECORD_VERSION: u32 = 1;
/// Objects linked in this order around the program: startup, program objects, libc, unwinder,
/// finalizers. `crt1.o` is the non-PIE static startup object.
const STARTUP: [&str; 2] = ["crt1.o", "crti.o"];
const LIBRARIES: [&str; 2] = ["libc.a", "libunwind.a"];
const FINALIZE: [&str; 1] = ["crtn.o"];
/// Environment variable naming the extracted glibc sysroot for `aarch64-unknown-linux-gnu`.
pub const GLIBC_SYSROOT_ENV: &str = "KHAN_AARCH64_GLIBC_SYSROOT";
/// Files of the glibc sysroot the link consumes (relative to the sysroot), in digest order.
const GLIBC_FILES: [&str; 9] = [
    "usr/lib64/crt1.o",
    "usr/lib64/crti.o",
    "usr/lib64/crtn.o",
    "usr/lib64/libc.so",
    "usr/lib64/libc.so.6",
    "usr/lib64/libc_nonshared.a",
    "usr/lib64/libm.so.6",
    "usr/lib64/libgcc_s.so.1",
    "usr/lib/ld-linux-aarch64.so.1",
];
const GLIBC_INTERPRETER: &str = "/lib/ld-linux-aarch64.so.1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrossTarget {
    Aarch64LinuxMusl,
    Aarch64LinuxGnu,
}
impl CrossTarget {
    pub const ALL: [CrossTarget; 2] = [CrossTarget::Aarch64LinuxMusl, CrossTarget::Aarch64LinuxGnu];
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|target| target.triple() == name)
    }
    pub fn triple(self) -> &'static str {
        match self {
            Self::Aarch64LinuxMusl => "aarch64-unknown-linux-musl",
            Self::Aarch64LinuxGnu => "aarch64-unknown-linux-gnu",
        }
    }
    pub fn architecture(self) -> &'static str {
        "aarch64"
    }
    pub fn libc(self) -> &'static str {
        match self {
            Self::Aarch64LinuxMusl => "musl (static, Rust self-contained)",
            Self::Aarch64LinuxGnu => "glibc (dynamic, explicit pinned sysroot)",
        }
    }
    pub fn linkage(self) -> &'static str {
        match self {
            Self::Aarch64LinuxMusl => "static, non-PIE, no dynamic loader, no host libc",
            Self::Aarch64LinuxGnu => {
                "dynamic, non-PIE, loader /lib/ld-linux-aarch64.so.1 from the sysroot, no host libc"
            }
        }
    }
}

/// The libc objects a cross link consumes, resolved and digested.
#[derive(Clone, Debug)]
pub struct Sysroot {
    target: CrossTarget,
    pub directory: PathBuf,
    /// (name, bytes, SHA-256) of every consumed file, in link order.
    pub files: Vec<(String, usize, String)>,
}
impl Sysroot {
    fn path(&self, name: &str) -> PathBuf {
        self.directory.join(name)
    }
    /// The `clang` arguments between the target flags and `-o`: startup objects, the program
    /// objects, libraries and finalizers in link order, for the given LLVM text and runtime.
    pub fn link_inputs(&self, ll: &Path, archive: &Path) -> Vec<std::ffi::OsString> {
        let mut inputs: Vec<std::ffi::OsString> = Vec::new();
        match self.target {
            CrossTarget::Aarch64LinuxMusl => {
                inputs.extend(["-static", "-nostdlib"].map(Into::into));
                inputs.extend(STARTUP.iter().map(|n| self.path(n).into_os_string()));
                inputs.push(ll.into());
                inputs.push(archive.into());
                inputs.extend(LIBRARIES.iter().map(|n| self.path(n).into_os_string()));
                inputs.extend(FINALIZE.iter().map(|n| self.path(n).into_os_string()));
            }
            CrossTarget::Aarch64LinuxGnu => {
                inputs.push(format!("--sysroot={}", self.directory.display()).into());
                inputs.push("-nostdlib".into());
                for name in ["usr/lib64/crt1.o", "usr/lib64/crti.o"] {
                    inputs.push(self.path(name).into_os_string());
                }
                inputs.push(ll.into());
                inputs.push(archive.into());
                inputs.push(format!("-L{}", self.path("usr/lib64").display()).into());
                inputs.extend(["-lc", "-lm", "-l:libgcc_s.so.1"].map(Into::into));
                inputs.push(self.path("usr/lib64/crtn.o").into_os_string());
                inputs.push(format!("-Wl,--dynamic-linker={GLIBC_INTERPRETER}").into());
            }
        }
        inputs
    }
}

fn digest_file(path: &Path) -> Result<(usize, String), String> {
    let bytes = std::fs::read(path)
        .map_err(|error| format!("B010: missing sysroot file {}: {error}", path.display()))?;
    Ok((
        bytes.len(),
        Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    ))
}

fn run(command: &mut Command, what: &str) -> Result<String, String> {
    let output = command
        .output()
        .map_err(|error| format!("{what}: cannot start tool: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "{what} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Locate and digest the libc objects for `target`. A missing standard library, sysroot or
/// file is a typed refusal naming it, never a fallback to the host.
pub fn resolve_sysroot(target: CrossTarget, rustc: &str) -> Result<Sysroot, String> {
    let (directory, names): (PathBuf, Vec<&str>) = match target {
        CrossTarget::Aarch64LinuxMusl => {
            let root = run(
                Command::new(rustc).args(["--print", "sysroot"]),
                "rustc --print sysroot",
            )?;
            let directory = Path::new(root.trim())
                .join("lib/rustlib")
                .join(target.triple())
                .join("lib/self-contained");
            if !directory.is_dir() {
                return Err(format!(
                    "B010: no Rust standard library for {} under {}; install it with `rustup target add {}`",
                    target.triple(),
                    directory.display(),
                    target.triple()
                ));
            }
            (
                directory,
                STARTUP
                    .iter()
                    .chain(&LIBRARIES)
                    .chain(&FINALIZE)
                    .copied()
                    .collect(),
            )
        }
        CrossTarget::Aarch64LinuxGnu => {
            let directory = std::env::var_os(GLIBC_SYSROOT_ENV)
                .map(PathBuf::from)
                .ok_or_else(|| {
                    format!(
                        "B010: {} needs an explicit glibc sysroot; set {GLIBC_SYSROOT_ENV} to a directory extracted from pinned AArch64 glibc packages (there is no default)",
                        target.triple()
                    )
                })?;
            if !directory.is_dir() {
                return Err(format!(
                    "B010: {GLIBC_SYSROOT_ENV} is not a directory: {}",
                    directory.display()
                ));
            }
            (directory, GLIBC_FILES.to_vec())
        }
    };
    let mut files = Vec::new();
    for name in names {
        let (bytes, sha) = digest_file(&directory.join(name))?;
        files.push((name.to_owned(), bytes, sha));
    }
    Ok(Sysroot {
        target,
        directory,
        files,
    })
}

/// Resolved path and digest of an executable found on `PATH` (or given as a path).
fn tool_identity(name: &str, version_flag: &str) -> Result<serde_json::Value, String> {
    let path = if name.contains('/') {
        PathBuf::from(name)
    } else {
        std::env::var_os("PATH")
            .and_then(|paths| {
                std::env::split_paths(&paths)
                    .map(|dir| dir.join(name))
                    .find(|candidate| candidate.is_file())
            })
            .ok_or_else(|| format!("{name}: not found on PATH"))?
    };
    let resolved = path
        .canonicalize()
        .map_err(|error| format!("{name}: {error}"))?;
    let (_, sha256) = digest_file(&resolved)?;
    Ok(json!({
        "path": path.display().to_string(),
        "resolvedPath": resolved.display().to_string(),
        "sha256": sha256,
        "version": first_line(Command::new(&path).arg(version_flag), name)?,
    }))
}

/// The cross link: Clang as driver, LLD as linker, nothing from the host's libc.
pub fn link_command(
    target: CrossTarget,
    sysroot: &Sysroot,
    clang: &str,
    ll: &Path,
    archive: &Path,
    executable: &Path,
) -> Command {
    let mut command = Command::new(clang);
    command
        .arg(format!("--target={}", target.triple()))
        .args(["-O2", "-fuse-ld=lld", "-Wno-override-module"])
        .args(sysroot.link_inputs(ll, archive))
        .arg("-o")
        .arg(executable);
    command
}

fn first_line(command: &mut Command, what: &str) -> Result<String, String> {
    Ok(run(command, what)?
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .to_owned())
}

/// Published next to the executable. It describes how it was built, never how it ran.
pub fn record(
    target: CrossTarget,
    sysroot: &Sysroot,
    clang: &str,
    rustc: &str,
    program_sha256: &str,
    ll_sha256: &str,
    runtime_archive_sha256: &str,
) -> Result<String, String> {
    let rustc_version = run(Command::new(rustc).arg("-vV"), "rustc -vV")?;
    let record = json!({
        "format": RECORD_FORMAT,
        "version": RECORD_VERSION,
        "target": {
            "triple": target.triple(),
            "architecture": target.architecture(),
            "libc": target.libc(),
            "linkage": target.linkage(),
        },
        "host": {"triple": rustc_version.lines().find_map(|l| l.strip_prefix("host: ")).unwrap_or("unknown")},
        "tools": {
            "clang": tool_identity(clang, "--version")?,
            "ld.lld": tool_identity("ld.lld", "--version")?,
            "rustc": first_line(Command::new(rustc).arg("--version"), "rustc --version")?,
            "rustcLlvm": rustc_version.lines().find_map(|l| l.strip_prefix("LLVM version: ")).unwrap_or("unknown"),
        },
        "sysroot": {
            "directory": sysroot.directory.display().to_string(),
            "provider": match target {
                CrossTarget::Aarch64LinuxMusl => "the active rustc's rustlib self-contained directory".to_owned(),
                CrossTarget::Aarch64LinuxGnu => format!("explicit directory named by {GLIBC_SYSROOT_ENV}"),
            },
            "files": sysroot.files.iter().map(|(name, bytes, sha)| json!({"name": name, "bytes": bytes, "sha256": sha})).collect::<Vec<_>>(),
        },
        "artifacts": {
            "llvmSha256": ll_sha256,
            "runtimeArchiveSha256": runtime_archive_sha256,
            "executableSha256": program_sha256,
        },
        "cpu": "target default of the LLVM AArch64 backend (generic armv8-a); no feature level is named or dispatched",
        "execution": "not executed by this build; an executor must be named by whoever runs it",
        "qualification": "not-qualified",
    });
    serde_json::to_string_pretty(&record)
        .map(|text| text + "\n")
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_listed_triple_parses() {
        assert_eq!(
            CrossTarget::parse("aarch64-unknown-linux-musl"),
            Some(CrossTarget::Aarch64LinuxMusl)
        );
        assert_eq!(
            CrossTarget::parse("aarch64-unknown-linux-gnu"),
            Some(CrossTarget::Aarch64LinuxGnu)
        );
        for name in [
            "aarch64-linux-gnu",
            "aarch64-linux-musl",
            "x86_64-unknown-linux-gnu",
            "riscv64gc-unknown-linux-musl",
            "",
            "AARCH64-UNKNOWN-LINUX-MUSL",
        ] {
            assert_eq!(CrossTarget::parse(name), None, "{name}");
        }
    }

    #[test]
    fn a_missing_standard_library_is_a_typed_refusal_that_names_the_fix() {
        let error =
            resolve_sysroot(CrossTarget::Aarch64LinuxMusl, "/nonexistent/rustc").unwrap_err();
        assert!(error.contains("rustc --print sysroot"), "{error}");
    }
}
