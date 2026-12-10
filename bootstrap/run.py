#!/usr/bin/env python3
"""Compare real MLIR bootstrap boundaries privately; never select an architecture."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parent
KHAN = ROOT.parent
COMPATIBILITY = json.loads((ROOT / "pins.json").read_text())["compatibility"]
CUDA_TOOLKIT = json.loads((ROOT / COMPATIBILITY["review_record"]).read_text())["cuda_toolkit"]
# The exact ptxas report the pinned CUDA toolkit must give before the GPU probe may use it.
PTXAS_REPORT = f"Cuda compilation tools, release {CUDA_TOOLKIT['release']}, V{CUDA_TOOLKIT['components']['ptxas']}"
PIPELINE = "builtin.module(convert-math-to-llvm,convert-arith-to-llvm,convert-cf-to-llvm,convert-func-to-llvm,reconcile-unrealized-casts)"
if PIPELINE != COMPATIBILITY["pass_pipeline"]:
    raise SystemExit("run.py pass pipeline disagrees with pins.json compatibility.pass_pipeline")
LIMIT = 64 * 1024 * 1024
RUNNER_SHA256 = hashlib.sha256(Path(__file__).read_bytes()).hexdigest()
PROCESS_HELPER = KHAN / "tools/conformance.py"
PROCESS_HELPER_SHA256 = hashlib.sha256(PROCESS_HELPER.read_bytes()).hexdigest()
sys.path.insert(0, str(KHAN / "tools"))
from conformance import run_process


def sha(path):
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(65536), b""):
            digest.update(chunk)
    return digest.hexdigest()


def tool(name):
    resolved = shutil.which(str(name))
    if not resolved:
        raise ValueError(f"required tool unavailable: {name}")
    return Path(resolved).absolute()


def lookup_identity(path):
    resolved = path.resolve(strict=True)
    if resolved.is_dir():
        contents = json.dumps(sorted(entry.name for entry in resolved.iterdir())).encode()
        kind, digest = "directory", hashlib.sha256(contents).hexdigest()
    else:
        kind, digest = "file", sha(resolved)
    return {"invoked_path": str(path), "resolved_path": str(resolved),
            "kind": kind, "sha256": digest}


def header_paths(include):
    visited = set()
    for folder, directories, files in os.walk(include, followlinks=True):
        path = Path(folder)
        yield path
        resolved = path.resolve(strict=True)
        if resolved in visited:
            directories[:] = []
            continue
        visited.add(resolved)
        directories.sort()
        for name in sorted(files):
            yield path / name


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--khan", type=Path, required=True)
    parser.add_argument("--mlir-prefix", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--cc", default="clang")
    parser.add_argument("--cxx", default="clang++")
    parser.add_argument("--rustc", default="rustc")
    parser.add_argument("--cargo", default="cargo")
    parser.add_argument("--ptxas", default="ptxas",
                        help="ptxas of the pinned CUDA toolkit; its toolkit directory is given to the GPU probe")
    parser.add_argument("--llvm-config-provider", type=Path,
                        default=os.environ.get("KHAN_BOOTSTRAP_LLVM_CONFIG_PROVIDER"),
                        help="explicit delegated executable for a non-ELF llvm-config adapter")
    args = parser.parse_args()
    if args.llvm_config_provider is not None:
        args.llvm_config_provider = args.llvm_config_provider.absolute()
    prefix = args.mlir_prefix.resolve(strict=True)
    compiler = args.khan.resolve(strict=True)
    out = args.out.absolute()
    out.mkdir(parents=True, exist_ok=False)
    logs = out / "logs"
    logs.mkdir()
    inputs = out / "inputs"
    inputs.mkdir()
    env = dict(os.environ)
    env.update({"MLIR_SYS_230_PREFIX": str(prefix), "MLIR_SYS_LINK_SHARED": "1",
                "LD_LIBRARY_PATH": "",
                "PATH": f"{prefix / 'bin'}:{env.get('PATH', '')}"})
    originals = {}
    consumed = {}
    commands = []
    lookups = {}
    receipt = {"schema_version": 1, "kind": "khan-private-bootstrap-comparison",
               "qualification": "not-qualified",
               "publication_authorized": False, "source_bootstrap": False,
               "pipeline": PIPELINE, "commands": commands, "arms": {}, "capabilities": {}}

    def capture(source, destination, *, maximum=LIMIT):
        source = source.resolve(strict=True)
        if not source.is_file() or source.stat().st_size > maximum:
            raise ValueError(f"invalid bounded input: {source}")
        destination.parent.mkdir(parents=True, exist_ok=True)
        digest = hashlib.sha256()
        total = 0
        with source.open("rb") as original, destination.open("xb") as snapshot:
            for chunk in iter(lambda: original.read(65536), b""):
                total += len(chunk)
                if total > maximum:
                    raise ValueError(f"input grew beyond its byte limit: {source}")
                digest.update(chunk)
                snapshot.write(chunk)
        identity = digest.hexdigest()
        originals[str(source)] = identity
        consumed[str(destination.relative_to(out))] = identity
        return destination

    def pin_lookup(path):
        path = path.absolute()
        identity = lookup_identity(path)
        lookups[str(path)] = identity
        if identity["kind"] == "file":
            originals[identity["resolved_path"]] = identity["sha256"]
        return identity

    def run(label, argv, *, expected=None, required=True, timeout=180, sdk_runtime=False):
        budget = min(timeout, 60)
        # Recheck pinned generated inputs immediately before their next consumer.
        for argument in argv:
            path = Path(str(argument)).absolute()
            if path.is_relative_to(out):
                expected_digest = consumed.get(str(path.relative_to(out)))
                if expected_digest is not None and sha(path) != expected_digest:
                    raise ValueError(f"consumed artifact changed before {label}: {path}")
        invocation = Path(str(argv[0])).absolute()
        if str(invocation) in lookups and lookup_identity(invocation) != lookups[str(invocation)]:
            raise ValueError(f"tool lookup changed before {label}: {invocation}")
        # SDK DSOs must not shadow the host compiler's own LLVM dependencies.
        os.environ["LD_LIBRARY_PATH"] = str(prefix / "lib64") if sdk_runtime else ""
        result = run_process([str(a) for a in argv], timeout=budget, output_limit=4_194_304)
        stdout, stderr = result["stdout"].encode(), result["stderr"].encode()
        code, termination = result["returncode"], result["termination"]
        (logs / f"{label}.stdout").write_bytes(stdout)
        (logs / f"{label}.stderr").write_bytes(stderr)
        entry = {"label": label, "argv": [str(a) for a in argv], "exit_code": code,
                 "termination": termination, "elapsed_seconds": result["elapsed_seconds"],
                 "timeout_seconds": budget, "output_limit_bytes": 4_194_304,
                 "library_environment": "sdk" if sdk_runtime else "host",
                 "stdout_sha256": result.get("stdout_sha256", hashlib.sha256(stdout).hexdigest()),
                 "stderr_sha256": result.get("stderr_sha256", hashlib.sha256(stderr).hexdigest())}
        commands.append(entry)
        if required and (termination != "exited" or code != 0 or (expected is not None and stdout != expected)):
            raise ValueError(f"{label}: failed {termination}, exit={code}; see {logs}")
        return entry

    def bounded_output(path):
        if not path.is_file() or not 0 < path.stat().st_size <= LIMIT:
            raise ValueError(f"missing/oversized output: {path}")
        digest = sha(path)
        consumed[str(path.relative_to(out))] = digest
        return {"path": str(path.relative_to(out)), "bytes": path.stat().st_size, "sha256": digest}

    try:
        tools = {name: tool(value) for name, value in
                 {"cc": args.cc, "cxx": args.cxx, "rustc": args.rustc,
                  "cargo": args.cargo, "mlir-opt": prefix / "bin/mlir-opt",
                  "mlir-translate": prefix / "bin/mlir-translate"}.items()}
        for path in tools.values():
            pin_lookup(path)
        for name in ("rustc", "cargo"):
            selected = tools[name]
            if selected.resolve().name == "rustup":
                run(f"resolve-{name}", [selected.resolve(), "which", name])
                tools[name] = Path((logs / f"resolve-{name}.stdout").read_text().strip()).resolve(strict=True)
            pin_lookup(tools[name])
        identities = {name: lookup_identity(path) for name, path in tools.items()}
        env["RUSTC"] = str(tools["rustc"])
        env["CXX"] = str(tools["cxx"])
        for inherited in ("RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER", "RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS"):
            env.pop(inherited, None)
        # These changes affect only this dedicated runner process and its children.
        os.environ.clear()
        os.environ.update(env)
        os.chdir(out)
        originals[str(Path(__file__).resolve())] = RUNNER_SHA256
        originals[str(PROCESS_HELPER)] = PROCESS_HELPER_SHA256
        for name, path in tools.items():
            run(f"version-{name}", [path, "--version"], sdk_runtime=name in ("mlir-opt", "mlir-translate"))
        receipt["tools"] = identities
        run("rust-host", [tools["rustc"], "-vV"])
        hosts = [line.removeprefix("host: ") for line in (logs / "rust-host.stdout").read_text().splitlines()
                 if line.startswith("host: ")]
        if len(hosts) != 1:
            raise ValueError("selected rustc must report exactly one native host triple")
        host = hosts[0]
        receipt["rust_host"] = host
        for path in (prefix / "lib64/libMLIR.so", prefix / "lib64/libMLIR-C.so",
                     prefix / "lib64/libLLVM-23.so", prefix / "bin/llvm-config"):
            pin_lookup(path)
        config = prefix / "bin/llvm-config"
        with config.open("rb") as handle:
            native_config = handle.read(4) == b"\x7fELF"
        if not native_config:
            if args.llvm_config_provider is None:
                raise ValueError("non-ELF llvm-config requires an explicit delegated provider identity")
            provider = args.llvm_config_provider
            pin_lookup(provider)
            run("version-llvm-config-provider", [provider, "--version"])
        for query in ("version", "includedir", "libdir", "libnames", "system-libs"):
            run(f"config-{query}", [config, "--link-shared", "--" + query], sdk_runtime=True)
        if (logs / "config-version.stdout").read_text().strip() != COMPATIBILITY["llvm_version"]:
            raise ValueError(f"bootstrap SDK requires exact LLVM{COMPATIBILITY['llvm_version']}")
        for query, directory in (("includedir", prefix / "include"), ("libdir", prefix / "lib64")):
            observed = Path((logs / f"config-{query}.stdout").read_text().strip()).resolve(strict=True)
            if observed != directory.resolve(strict=True):
                raise ValueError(f"SDK metadata escapes selected {query}")
        for header in header_paths(prefix / "include"):
            pin_lookup(header)
        pin_record = json.loads(capture(ROOT / "pins.json", inputs / "pins.json").read_text())
        for field in ("architecture_selected", "selected_boundary", "selection_authority"):
            receipt[field] = pin_record[field]
        cpp = capture(ROOT / "cpp/main.cpp", inputs / "cpp/main.cpp")
        entry = capture(ROOT / "entry.c", inputs / "entry.c")
        rust = inputs / "rust-capi"
        for relative in ("Cargo.toml", "Cargo.lock", "build.rs", "src/main.rs"):
            capture(ROOT / "rust-capi" / relative, rust / relative)
        for source in sorted((KHAN / "runtime").glob("*.rs")):
            capture(source, inputs / "runtime" / source.name)
        source = capture(KHAN / "examples/square.kh", inputs / "square.kh")
        compiler_copy = capture(compiler, inputs / "khan", maximum=256 * 1024 * 1024)
        compiler_copy.chmod(0o500)
        shared = out / "input.mlir"
        run("source-to-mlir", [compiler_copy, "build", source, "--emit", "mlir", "-o", shared])
        receipt["source"] = bounded_output(source)
        receipt["shared_input"] = bounded_output(shared)
        consumed["input.mlir"] = sha(shared)
        runtime = out / "libkhan_runtime.a"
        run("build-runtime", [tools["rustc"], inputs / "runtime/native.rs", "--crate-type=staticlib",
                              "--edition=2024", "-C", "panic=abort", "-O", "-o", runtime])
        consumed[runtime.name] = sha(runtime)
        cpp_binary = out / "bootstrap-cpp"
        run("build-cpp", [tools["cxx"], "-std=c++17", "-O2", cpp,
                          "-I", prefix / "include", "-L", prefix / "lib64",
                          "-lMLIR", "-lLLVM-23", "-Wl,-rpath," + str(prefix / "lib64"),
                          "-o", cpp_binary])
        run("build-rust-capi", [tools["cargo"], "build", "--locked", "--offline", "--release",
                                "--target", host, "--manifest-path", rust / "Cargo.toml",
                                "--target-dir", out / "rust-target"], timeout=600)
        rust_binary = out / "rust-target" / host / "release/bootstrap-rust"
        if not rust_binary.is_file():
            raise ValueError("Rust crate must expose the agreed bootstrap-rust binary")
        consumed[cpp_binary.name] = sha(cpp_binary)
        consumed[str(rust_binary.relative_to(out))] = sha(rust_binary)
        for name, binary in (("cpp", cpp_binary), ("rust-capi", rust_binary)):
            llvm = out / f"{name}.ll"
            run(f"lower-{name}", [binary, shared, llvm], sdk_runtime=True)
            receipt["arms"][name] = {"llvm": bounded_output(llvm)}
        lowered = out / "text-lowered.mlir"
        llvm = out / "text.ll"
        run("lower-text", [tools["mlir-opt"], shared, "--verify-each",
                           "--pass-pipeline=" + PIPELINE, "-o", lowered], sdk_runtime=True)
        bounded_output(lowered)
        run("translate-text", [tools["mlir-translate"], lowered, "--mlir-to-llvmir", "-o", llvm], sdk_runtime=True)
        receipt["arms"]["text"] = {"llvm": bounded_output(llvm)}
        for name, arm in receipt["arms"].items():
            llvm = out / arm["llvm"]["path"]
            executable = out / f"native-{name}"
            run(f"link-{name}", [tools["cc"], llvm, entry, runtime, "-ldl", "-lpthread", "-lm", "-o", executable])
            arm["executable"] = bounded_output(executable)
            arm["execution"] = run(f"execute-{name}", [executable], expected=b"288\n", timeout=30)
            arm["expected_stdout"] = "288\n"
        for capability, suffix in (("external-pass", "mlir"), ("irdl", "mlir"), ("gpu", "cubin")):
            destination = out / f"probe-{capability}.{suffix}"
            argv = [rust_binary, "--probe-" + capability, destination]
            if capability == "gpu":
                # The probe serializes through the toolkit's own ptxas; never an unpinned default toolkit.
                ptxas = shutil.which(args.ptxas)
                if ptxas is None:
                    receipt["capabilities"][capability] = {
                        "status": "failed", "reason": f"ptxas unavailable: {args.ptxas}"}
                    continue
                ptxas = Path(ptxas).absolute()
                pin_lookup(ptxas)
                version = run("version-ptxas", [ptxas, "--version"], required=False)
                reported = (logs / "version-ptxas.stdout").read_text(errors="replace").splitlines()
                if version["exit_code"] != 0 or PTXAS_REPORT not in reported:
                    receipt["capabilities"][capability] = {
                        "status": "failed", "reason": f"ptxas {ptxas} does not report the pinned {PTXAS_REPORT!r}"}
                    continue
                argv.append(ptxas.resolve(strict=True).parent.parent)
            observation = run(f"probe-{capability}", argv, required=False, sdk_runtime=True)
            observation["status"] = "passed" if observation["exit_code"] == 0 and observation["termination"] == "exited" else "failed"
            if observation["status"] == "passed":
                observation["artifact"] = bounded_output(destination)
            receipt["capabilities"][capability] = observation
        if any(sha(Path(path)) != digest for path, digest in originals.items()):
            raise ValueError("bootstrap original input/tool revision changed during experiment")
        if any(sha(out / path) != digest for path, digest in consumed.items()):
            raise ValueError("bootstrap consumed snapshot changed during experiment")
        for invoked, identity in lookups.items():
            if lookup_identity(Path(invoked)) != identity:
                raise ValueError(f"bootstrap lookup path changed: {invoked}")
        for query in ("version", "includedir", "libdir", "libnames", "system-libs"):
            run(f"config-final-{query}", [config, "--link-shared", "--" + query], sdk_runtime=True)
            if (logs / f"config-final-{query}.stdout").read_bytes() != (logs / f"config-{query}.stdout").read_bytes():
                raise ValueError(f"SDK metadata changed: {query}")
        receipt["lookup_identities"] = lookups
        receipt["input_identities"] = originals
        receipt["consumed_snapshots"] = consumed
        receipt["comparison_status"] = "three-arms-executed"
        receipt["capability_status"] = "passed" if all(
            row["status"] == "passed" for row in receipt["capabilities"].values()) else "incomplete"
        receipt["limitations"] = ["Single local correctness observation, not a performance comparison.",
                                  "Trusted native host and operator-selected SDK; not an untrusted-IR sandbox.",
                                  "Distribution SDK identity does not establish an upstream source bootstrap.",
                                  "A failed capability is not replaced with a textual or emulated fallback."]
        return 0 if receipt["capability_status"] == "passed" else 1
    except (OSError, ValueError, subprocess.SubprocessError) as failure:
        receipt["failure"] = str(failure)
        print(f"bootstrap comparison failed: {failure}", file=sys.stderr)
        return 1
    finally:
        (out / "receipt.json").write_text(json.dumps(receipt, indent=2) + "\n")
        print(out / "receipt.json")


if __name__ == "__main__":
    raise SystemExit(main())
