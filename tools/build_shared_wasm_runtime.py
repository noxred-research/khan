#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Build/cache the private Wasm32 checked static runtime with matching std.

All generated files and Cargo outputs stay below --out. This tool never installs
SDK components. Both modes rebuild the installed nightly's matching rust-src,
offline; application-only feature flags are not a matching standard library.
"""
import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

TOOLCHAIN = "nightly-2026-08-01"
TARGET = "wasm32-unknown-unknown"
FORMAT = 1


def sha256(path):
    digest = hashlib.sha256()
    with Path(path).open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode()


def run(arguments, *, env=None, cwd=None):
    completed = subprocess.run(arguments, check=True, env=env, cwd=cwd,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    return completed.stdout.strip()


def tree_inventory(root):
    """Bind actual file names and bytes, including the matching std lockfile."""
    root = Path(root)
    return {path.relative_to(root).as_posix(): sha256(path)
            for path in sorted(root.rglob("*")) if path.is_file()}


def atomic_json(path, value):
    descriptor, name = tempfile.mkstemp(prefix=".runtime-", suffix=".json", dir=path.parent)
    try:
        with os.fdopen(descriptor, "w", encoding="utf-8") as stream:
            json.dump(value, stream, sort_keys=True, indent=2)
            stream.write("\n")
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(name, path)
    finally:
        if os.path.exists(name):
            os.unlink(name)


def build(arguments):
    root = Path(__file__).resolve().parents[1]
    out = arguments.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    if arguments.triple != TARGET:
        raise ValueError("private checked runtime requires wasm32-unknown-unknown")
    if not arguments.data_layout or "\x00" in arguments.data_layout or "\n" in arguments.data_layout:
        raise ValueError("data layout must be a nonempty single-line LLVM DataLayout")
    rustup = shutil.which("rustup")
    if rustup is None:
        raise RuntimeError("installed rustup and nightly-2026-08-01 are required")
    # Resolve only installed executables. No rustup install/target/component command.
    rustc = Path(run([rustup, "which", "--toolchain", TOOLCHAIN, "rustc"])).resolve()
    cargo = Path(run([rustup, "which", "--toolchain", TOOLCHAIN, "cargo"])).resolve()
    compiler = run([str(rustc), "-vV"])
    sysroot = Path(run([str(rustc), "--print", "sysroot"])).resolve()
    library = sysroot / "lib/rustlib/src/rust/library"
    if not (library / "std/src/lib.rs").is_file() or not (library / "Cargo.lock").is_file():
        raise RuntimeError("matching installed nightly rust-src and library/Cargo.lock are required")
    flags = ["-C", "target-cpu=mvp", "-C", "panic=abort", "-C", "codegen-units=1",
             "-C", "opt-level=2", "-C", "debuginfo=0", "-C", "relocation-model=static"]
    flags += ["--check-cfg", "cfg(khan_wasm_atomic)"]
    if arguments.mode == "atomic":
        flags += ["-C", "target-feature=+atomics,+bulk-memory,+mutable-globals",
                  "--cfg", "khan_wasm_atomic", "-Z", "tls-model=local-exec"]
    else:
        flags += ["-C", "target-feature=-atomics,-bulk-memory,-mutable-globals,-reference-types,-multivalue,-sign-ext,-nontrapping-fptoint,-simd128,-relaxed-simd"]
    runtime_sources = {str(path.relative_to(root)): sha256(path)
                       for path in sorted((root / "runtime").rglob("*.rs"))}
    runtime_sources[str(Path(__file__).resolve().relative_to(root))] = sha256(__file__)
    std_sources = tree_inventory(library)
    cargo_home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")).resolve()
    # No absolute build-host path may reach the artifact (P009-T02 release scan): the later mapping wins in rustc, so the output
    # directory, which may sit below the others, is mapped last.
    flags += [f"--remap-path-prefix={sysroot}=/rust-sysroot", f"--remap-path-prefix={cargo_home}=/cargo-home",
              f"--remap-path-prefix={root}=/khan", f"--remap-path-prefix={out}=/build"]
    config_paths = {cargo_home / "config", cargo_home / "config.toml"}
    for ancestor in (out, *out.parents):
        config_paths.update((ancestor / ".cargo/config", ancestor / ".cargo/config.toml"))
    cargo_configs = {str(path): sha256(path) for path in sorted(config_paths) if path.is_file()}
    compiler_libraries = {str(path.relative_to(sysroot)): sha256(path)
                          for path in sorted((sysroot / "lib").glob("*rustc_driver*")) if path.is_file()}
    provenance = {
        "format": FORMAT, "mode": arguments.mode, "triple": arguments.triple,
        "data_layout": arguments.data_layout,
        "toolchain": TOOLCHAIN, "compiler": compiler,
        "rustc": str(rustc), "rustc_sha256": sha256(rustc),
        "cargo": str(cargo), "cargo_sha256": sha256(cargo),
        "cargo_version": run([str(cargo), "-V"]),
        "compiler_libraries": compiler_libraries, "cargo_configs": cargo_configs,
        "sysroot": str(sysroot), "std_source_root": str(library),
        "std_sources_sha256": hashlib.sha256(canonical(std_sources)).hexdigest(),
        "std_lock_sha256": sha256(library / "Cargo.lock"),
        "runtime_sources": runtime_sources,
        "rustflags": flags,
        "cargo_arguments": ["build", "--offline", "--release", "--target", TARGET,
                            "-Z", "build-std=std,panic_abort"],
        "build_std": ["std", "panic_abort"],
        "environment": {"CARGO_INCREMENTAL": "0", "CARGO_NET_OFFLINE": "true"},
    }
    contract = hashlib.sha256(canonical(provenance)).hexdigest()
    metadata_path = out / "runtime.json"
    archive = out / "libkhan_wasm_checked.a"
    if metadata_path.is_file() and archive.is_file():
        try:
            cached = json.loads(metadata_path.read_text(encoding="utf-8"))
            if (cached.get("contract_sha256") == contract
                    and cached.get("provenance") == provenance
                    and cached.get("std_sources") == std_sources
                    and (out / "crate/Cargo.lock").is_file()
                    and cached.get("crate_lock_sha256") == sha256(out / "crate/Cargo.lock")
                    and cached.get("archive") == str(archive)
                    and cached.get("archive_sha256") == sha256(archive)
                    and archive.stat().st_size > 8):
                with archive.open("rb") as stream:
                    if stream.read(8) == b"!<arch>\n":
                        print(metadata_path)
                        return
        except (OSError, ValueError, TypeError):
            pass
    crate = out / "crate"
    crate.mkdir(exist_ok=True)
    # Keep the crate outside the compiler's Cargo workspace without copying or
    # rewriting runtime sources. Absolute path still compiles exact source bytes.
    manifest = ('[package]\nname = "khan-wasm-checked"\nversion = "0.0.0"\n'
                'edition = "2024"\n\n[workspace]\n\n[lib]\n'
                'name = "khan_wasm_checked"\ncrate-type = ["staticlib"]\n'
                f'path = {json.dumps(str(root / "runtime/wasm_checked.rs"))}\n\n'
                '[profile.release]\npanic = "abort"\nopt-level = 2\n'
                'codegen-units = 1\nlto = false\ndebug = false\n')
    (crate / "Cargo.toml").write_text(manifest, encoding="utf-8")
    # Remove inherited compilation knobs: they could silently alter the archive
    # while leaving the cache's contract fingerprint unchanged.
    environment = dict(os.environ)
    for key in list(environment):
        if (key in {"RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER",
                    "RUSTC", "RUSTDOC", "CARGO_BUILD_RUSTFLAGS", "CARGO_BUILD_TARGET",
                    "CARGO_TARGET_DIR", "RUSTUP_TOOLCHAIN", "CARGO_BUILD_RUSTC_WRAPPER",
                    "RUSTC_BOOTSTRAP", "RUSTC_FORCE_INCREMENTAL", "CARGO_BUILD_INCREMENTAL"}
                or key.startswith(("CARGO_TARGET_", "CARGO_PROFILE_", "CARGO_BUILD_"))):
            environment.pop(key, None)
    environment.update({"RUSTC": str(rustc), "RUSTDOC": str(rustc.with_name("rustdoc")),
                        "RUSTUP_TOOLCHAIN": TOOLCHAIN,
                        "CARGO_TARGET_DIR": str(out / "target"),
                        "CARGO_ENCODED_RUSTFLAGS": "\x1f".join(flags),
                        "CARGO_INCREMENTAL": "0", "CARGO_NET_OFFLINE": "true",
                        "KHAN_SHARED_TARGET_TRIPLE": arguments.triple,
                        "KHAN_SHARED_TARGET_DATALAYOUT": arguments.data_layout})
    command = [str(cargo), *provenance["cargo_arguments"], "--manifest-path", str(crate / "Cargo.toml")]
    try:
        result = subprocess.run(command, env=environment, cwd=out, check=True,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    except subprocess.CalledProcessError as error:
        sys.stderr.write(error.stdout or "")
        sys.stderr.write(error.stderr or "")
        raise RuntimeError("offline matching-std runtime build failed") from error
    (out / "build.stdout").write_text(result.stdout, encoding="utf-8")
    (out / "build.stderr").write_text(result.stderr, encoding="utf-8")
    built = out / "target" / TARGET / "release/libkhan_wasm_checked.a"
    if not built.is_file() or built.stat().st_size <= 8:
        raise RuntimeError("Cargo did not produce a nonempty static runtime archive")
    with built.open("rb") as stream:
        if stream.read(8) != b"!<arch>\n":
            raise RuntimeError("runtime output is not a static archive")
    current_sources = {str(path.relative_to(root)): sha256(path)
                       for path in sorted((root / "runtime").rglob("*.rs"))}
    current_sources[str(Path(__file__).resolve().relative_to(root))] = sha256(__file__)
    if current_sources != runtime_sources or tree_inventory(library) != std_sources:
        raise RuntimeError("runtime or matching std sources changed during build; archive not published")
    temporary_archive = out / ".libkhan_wasm_checked.a.tmp"
    shutil.copyfile(built, temporary_archive)
    os.replace(temporary_archive, archive)
    metadata = {"archive": str(archive), "archive_sha256": sha256(archive),
                "contract_sha256": contract, "mode": arguments.mode,
                "triple": arguments.triple, "data_layout": arguments.data_layout,
                "provenance": provenance,
                "std_sources": std_sources,
                "crate_lock_sha256": sha256(crate / "Cargo.lock")}
    atomic_json(metadata_path, metadata)
    print(metadata_path)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mode", required=True, choices=("local", "atomic"))
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--triple", required=True)
    parser.add_argument("--data-layout", required=True)
    arguments = parser.parse_args()
    try:
        arguments.out.mkdir(parents=True, exist_ok=True)
        with (arguments.out / ".build.lock").open("a") as lock:
            fcntl.flock(lock.fileno(), fcntl.LOCK_EX)
            build(arguments)
    except (OSError, RuntimeError, ValueError, subprocess.CalledProcessError) as error:
        detail = error.stderr if isinstance(error, subprocess.CalledProcessError) else str(error)
        parser.exit(1, f"checked Wasm runtime: {str(detail)[-16384:]}\n")


if __name__ == "__main__":
    main()
