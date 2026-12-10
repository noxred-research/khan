#!/usr/bin/env python3
"""Private, offline build of the exact Bellard engine and native Khan bridge."""
import argparse
import hashlib
import io
import importlib.util
import json
from pathlib import Path
import re
import shutil
import sys
import subprocess
import tarfile


ROOT = Path(__file__).resolve().parent
REPO = ROOT.parent.parent
BUILD_INPUT = Path(__file__).read_bytes()
VERSION = "2026-06-04"
SHA256 = "b376e839b322978313d929fd20663b11ba58b75df5a46c126dd19ea2fa70ad2a"
BC_VERSION = 5
ENGINE_FILES = (
    "quickjs.c", "quickjs.h", "quickjs-atom.h", "quickjs-opcode.h",
    "cutils.c", "cutils.h", "list.h", "libregexp.c", "libregexp.h",
    "libregexp-opcode.h", "libunicode.c", "libunicode.h", "libunicode-table.h",
    "dtoa.c", "dtoa.h", "LICENSE", "VERSION",
)
ENGINE_C = ("quickjs.c", "dtoa.c", "libregexp.c", "libunicode.c", "cutils.c")


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def command(argv, timeout=180):
    subprocess.run([str(a) for a in argv], check=True, timeout=timeout)


def identity(tool):
    return subprocess.check_output([str(tool), "--version"], text=True, timeout=10).strip()


def resolve_tool(name):
    found = shutil.which(name)
    if not found:
        raise ValueError(f"build tool unavailable: {name}")
    return Path(found).absolute()


def tool_identity(path):
    before = digest(path)
    version = identity(path)
    if digest(path) != before:
        raise ValueError(f"KQ_BUILD_INPUT_CHANGED: tool {path}")
    return {"path": str(path), "sha256": before, "version": version}


def capture(path, destination, originals, data=None, executable=False):
    data = path.read_bytes() if data is None else data
    originals[path] = hashlib.sha256(data).hexdigest()
    destination.parent.mkdir(parents=True, exist_ok=True)
    destination.write_bytes(data)
    if executable:
        destination.chmod(0o500)
    return destination


def check_engine_pin(engine_c, manifest, host_c):
    """Pinned bytecode version: engine source, manifest and host must all agree."""
    declared = re.findall(r"^#define BC_VERSION ([0-9]+)$", engine_c, re.M)
    if declared != [str(BC_VERSION)]:
        raise ValueError("engine BC_VERSION mismatch")
    if manifest["engine"]["bc_version"] != BC_VERSION:
        raise ValueError("manifest bc_version differs from the build pin")
    if re.findall(r"^#define KQ_PINNED_BC_VERSION ([0-9]+)$", host_c, re.M) != [str(BC_VERSION)]:
        raise ValueError("host KQ_PINNED_BC_VERSION differs from the build pin")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--khan", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--source", type=Path, default=ROOT / "scalar.kh")
    parser.add_argument("--export", action="append", default=[])
    parser.add_argument("--engine-archive", type=Path, default=ROOT / f"quickjs-{VERSION}.tar.xz")
    parser.add_argument("--cc", default="clang")
    parser.add_argument("--rustc", default="rustc")
    args = parser.parse_args()
    khan = args.khan.resolve(strict=True)
    source = args.source.resolve(strict=True)
    source_data = source.read_bytes()
    if len(source_data) > 1024*1024:
        raise ValueError("native source input exceeds bridge build budget")
    data = args.engine_archive.read_bytes()
    if hashlib.sha256(data).hexdigest() != SHA256:
        raise ValueError("pinned official QuickJS archive checksum mismatch")
    exports = args.export
    if not exports:
        if source != (ROOT / "scalar.kh").resolve():
            raise ValueError("custom source requires explicit --export function=C_symbol grants")
        exports = ["square=api_square", "both=api_both", "mix=api_mix", "divide=api_divide", "idle=api_idle", "spin=api_spin"]
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    originals = {}
    frozen = out / "inputs"
    frozen_bridge = frozen / "bridge"
    frozen_runtime = frozen / "runtime"
    bridge_names = ("host.c", "host.h", "bridge.h", "generate.py", "build.py",
                    "cli.c", "consumer.c", "stress.c", "bare_engine.c", "manifest.json", "LICENSE.quickjs")
    for name in bridge_names:
        capture(ROOT / name, frozen_bridge / name, originals,
                data=BUILD_INPUT if name == "build.py" else None)
    for path in sorted((REPO / "khan/runtime").glob("*.rs")):
        capture(path, frozen_runtime / path.name, originals)
    compiler = capture(khan, frozen / "khan", originals, executable=True)
    snapshot = capture(source, out / "source.kh", originals, data=source_data)
    archive_path = args.engine_archive.resolve()
    originals[archive_path] = SHA256
    tools = {"cc": tool_identity(resolve_tool(args.cc)),
             "rustc": tool_identity(resolve_tool(args.rustc)),
             "python": tool_identity(Path(sys.executable).absolute())}
    cc, rustc = tools["cc"]["path"], tools["rustc"]["path"]
    sys.dont_write_bytecode = True
    spec = importlib.util.spec_from_file_location("khan_quickjs_generate", frozen_bridge / "generate.py")
    generator = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(generator)
    consumed = {path: digest(path) for path in frozen.rglob("*") if path.is_file()}
    consumed[snapshot] = originals[source]
    engine = out / "engine"
    engine.mkdir()
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:xz") as archive:
        for name in ENGINE_FILES:
            member = archive.getmember(f"quickjs-{VERSION}/{name}")
            if not member.isfile() or member.size > 8*1024*1024:
                raise ValueError("unexpected pinned engine member")
            (engine / name).write_bytes(archive.extractfile(member).read())
            consumed[engine / name] = digest(engine / name)
    if (engine / "VERSION").read_text().strip() != VERSION:
        raise ValueError("engine VERSION mismatch")
    check_engine_pin((engine / "quickjs.c").read_text(),
                     json.loads((frozen_bridge / "manifest.json").read_text()),
                     (frozen_bridge / "host.c").read_text())
    if (engine / "LICENSE").read_bytes() != (frozen_bridge / "LICENSE.quickjs").read_bytes():
        raise ValueError("copied engine license differs from pinned archive")
    selection = [item for export in exports for item in ("--export", export)]
    for kind, destination in [("c-header", "exports.h"), ("c-llvm", "library.ll")]:
        command([compiler, "build", snapshot, "--emit", kind, *selection, "-o", out / destination])
        consumed[out / destination] = digest(out / destination)
    adapter, interfaces = generator.generate((out / "exports.h").read_text(), (out / "library.ll").read_text())
    (out / "adapter.c").write_text(adapter)
    consumed[out / "adapter.c"] = digest(out / "adapter.c")
    includes = ["-I", frozen_bridge, "-I", out, "-isystem", engine]
    objects = []
    for name in ENGINE_C:
        obj = out / (Path(name).stem + ".o")
        command([cc, "-std=gnu11", "-O2", "-fno-strict-aliasing", "-D_GNU_SOURCE",
                 f'-DCONFIG_VERSION="{VERSION}"', *includes, "-c", engine / name, "-o", obj])
        objects.append(obj)
        consumed[obj] = digest(obj)
    own_flags = ["-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", *includes]
    for name in ("host.c", "adapter.c"):
        path = frozen_bridge / name if name == "host.c" else out / name
        obj = out / (Path(name).stem + ".o")
        command([cc, *own_flags, "-c", path, "-o", obj])
        objects.append(obj)
        consumed[obj] = digest(obj)
    native = out / "library.o"
    command([cc, "-O2", "-Wno-override-module", "-c", out / "library.ll", "-o", native])
    consumed[native] = digest(native)
    runtime = out / "libkhan_runtime.a"
    command([rustc, frozen_runtime / "native.rs", "--crate-type=staticlib", "--edition=2024",
             "-C", "panic=abort", "-O", "-o", runtime])
    consumed[runtime] = digest(runtime)
    links = [*objects, native, runtime, "-ldl", "-lpthread", "-lm"]
    for source_c, output in [("cli.c", "khan-qjs"), ("consumer.c", "consumer"), ("stress.c", "stress")]:
        command([cc, *own_flags, frozen_bridge / source_c, *links, "-o", out / output])
        consumed[out / output] = digest(out / output)
    command([cc, *own_flags, frozen_bridge / "bare_engine.c", *objects[:len(ENGINE_C)], "-ldl", "-lpthread", "-lm",
             "-o", out / "bare-engine"])
    consumed[out / "bare-engine"] = digest(out / "bare-engine")
    manifest = json.loads((frozen_bridge / "manifest.json").read_text())
    manifest["selected_exports"] = interfaces
    manifest["source_input"] = {"path": str(source), "sha256": hashlib.sha256(source_data).hexdigest()}
    manifest["input_sha256"] = {str(path): sha for path, sha in originals.items()}
    manifest["compiler_input"] = {"path": str(khan), "sha256": originals[khan]}
    manifest["compiler_sha256"] = originals[khan]
    manifest["tools"] = tools
    manifest["artifacts_sha256"] = {name: digest(out / name) for name in
                                    ("exports.h", "library.ll", "adapter.c", "khan-qjs", "consumer", "stress", "bare-engine")}
    manifest["engine_license_sha256"] = digest(engine / "LICENSE")
    for path, expected in [*originals.items(), *consumed.items()]:
        if digest(path) != expected:
            raise ValueError(f"KQ_BUILD_INPUT_CHANGED: {path}")
    for record in tools.values():
        if tool_identity(Path(record["path"])) != record:
            raise ValueError(f"KQ_BUILD_INPUT_CHANGED: tool {record['path']}")
    with (out / "manifest.json").open("x") as output:
        output.write(json.dumps(manifest, indent=2) + "\n")
    print(out / "khan-qjs")


if __name__ == "__main__":
    main()
