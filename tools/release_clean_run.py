#!/usr/bin/env python3
"""K012-AC01 local check: an AOT-produced fixture binary runs in a clean container image that holds only the
platform runtime libraries.

Builds the fixture with the given `khan`, imports a root filesystem containing exactly the binary and the shared
objects `ldd` resolves for it (no Khan compiler, LLVM or ORC files) as a Docker image, asserts the image file list,
runs the binary with no network and a read-only root, compares its output with the reference evaluator, and records
the dynamic dependency trace taken inside the container. The image is a local import of host glibc files, not a
distribution base image; the check does not qualify any other platform profile.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import uuid
from pathlib import Path

FIXTURE = Path(__file__).resolve().parents[1] / "benchmarks/cases/gcd-sum.kh"
FORBIDDEN = re.compile(r"llvm|mlir|libLLVM|khan|orc|libclang|libMLIR", re.I)


def resolve_libraries(binary: Path) -> list[Path]:
    out = subprocess.run(["ldd", str(binary)], capture_output=True, text=True, check=True).stdout
    libraries = []
    for line in out.splitlines():
        match = re.search(r"=> (/\S+) \(", line) or re.match(r"\s*(/\S+) \(", line)
        if match:
            libraries.append(Path(match.group(1)))
    return libraries


def build_rootfs(binary: Path, libraries: list[Path], destination: Path) -> list[str]:
    """Tar of /app/fixture plus each library at its resolved path; returns the member list."""
    with tarfile.open(destination, "w") as tar:
        names = []
        info = tarfile.TarInfo("app/fixture")
        info.size, info.mode, info.mtime = binary.stat().st_size, 0o755, 0
        with open(binary, "rb") as stream:
            tar.addfile(info, stream)
        names.append("app/fixture")
        for library in libraries:
            real = library.resolve()
            relative = str(library).lstrip("/")
            info = tarfile.TarInfo(relative)
            info.size, info.mode, info.mtime = real.stat().st_size, 0o755, 0
            with open(real, "rb") as stream:
                tar.addfile(info, stream)
            names.append(relative)
    return names


def assert_file_list(names: list[str], libraries: list[Path]) -> None:
    allowed = {"app/fixture", *(str(p).lstrip("/") for p in libraries)}
    unexpected = [n for n in names if n not in allowed]
    forbidden = [n for n in names if n != "app/fixture" and FORBIDDEN.search(n)]
    if unexpected or forbidden:
        raise AssertionError(f"image file list is not exactly the binary and its runtime libraries: unexpected {unexpected}, forbidden {forbidden}")


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--khan", required=True)
    parser.add_argument("--out", required=True)
    args = parser.parse_args(argv)
    khan = Path(args.khan).resolve()
    with tempfile.TemporaryDirectory(prefix="khan-clean-run-") as scratch:
        scratch = Path(scratch)
        copy = scratch / "khan"
        shutil.copyfile(khan, copy)
        copy.chmod(0o755)
        khan_digest = hashlib.sha256(copy.read_bytes()).hexdigest()
        khan = copy
        binary = scratch / "fixture"
        build = subprocess.run([str(khan), "build", str(FIXTURE), "--experimental-llvm", "-o", str(binary)], capture_output=True, text=True)
        if build.returncode != 0:
            print(build.stderr, file=sys.stderr)
            return 1
        reference = subprocess.run([str(khan), "run", str(FIXTURE)], capture_output=True, text=True, check=True).stdout
        libraries = resolve_libraries(binary)
        host_forbidden = [str(p) for p in libraries if FORBIDDEN.search(p.name)]
        if host_forbidden:
            raise AssertionError(f"ldd lists compiler or LLVM libraries: {host_forbidden}")
        binary_sha256 = hashlib.sha256(binary.read_bytes()).hexdigest()
        rootfs = scratch / "rootfs.tar"
        names = build_rootfs(binary, libraries, rootfs)
        assert_file_list(names, libraries)
        tag = f"khan-clean-aot:{uuid.uuid4().hex[:12]}"
        image = subprocess.run(["docker", "import", str(rootfs), tag], capture_output=True, text=True, check=True).stdout.strip()
        try:
            run = subprocess.run(["docker", "run", "--rm", "--network", "none", "--read-only", "--cap-drop", "ALL", tag, "/app/fixture"], capture_output=True, text=True, timeout=120)
            loader = next(p for p in libraries if "ld-linux" in p.name)
            trace = subprocess.run(["docker", "run", "--rm", "--network", "none", "--env", "LD_TRACE_LOADED_OBJECTS=1", tag, str(loader), "/app/fixture"], capture_output=True, text=True, timeout=120)
            listing = subprocess.run(["docker", "image", "inspect", tag, "--format", "{{.Size}}"], capture_output=True, text=True, check=True).stdout.strip()
        finally:
            subprocess.run(["docker", "rmi", "-f", tag], capture_output=True)
    ok = run.returncode == 0 and run.stdout == reference and not FORBIDDEN.search(trace.stdout)
    receipt = {
        "kind": "khan-clean-container-run", "schema_version": 1, "acceptance": "K012-AC01 (local check)", "fixture": str(FIXTURE.relative_to(Path(__file__).resolve().parents[1])),
        "khan_sha256": khan_digest, "aot_binary_sha256": binary_sha256, "image_import_id": image, "image_bytes": int(listing), "image_file_list": names, "ldd_libraries": [str(p) for p in libraries],
        "container_run": {"network": "none", "root": "read-only", "capabilities": "none", "exit": run.returncode, "stdout": run.stdout, "reference_stdout": reference, "equal": run.stdout == reference},
        "loader_trace_inside_container": trace.stdout.strip().splitlines(), "forbidden_pattern": FORBIDDEN.pattern, "ok": ok,
        "limits": ["Local Docker import of host glibc files; not a distribution base image.", "Checks one fixture on one platform profile (x86_64 glibc).",
                   "The container runtime was Docker as installed on this host."]}
    Path(args.out).write_text(json.dumps(receipt, indent=1, sort_keys=True) + "\n")
    print(json.dumps({"ok": ok, "stdout": run.stdout.strip(), "files": len(names)}))
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
