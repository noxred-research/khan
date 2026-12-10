#!/usr/bin/env python3
"""One command that reproduces the QuickJS embedding-profile release evidence.

It builds the pinned engine and native Khan bridge with build.py, runs the
existing run_suite.py, then measures: the bare-engine negative, the pinned
BC_VERSION (and detection of mutated copies), strings/arrays/async/disposal
boundary stress, stale/forged handle refusal, bytecode refusal, and an
AddressSanitizer/UBSan/LeakSanitizer pass. Every case records expected versus
observed. A receipt is always written (to a path that must not exist), a
failing case is kept in it, and the exit status is non-zero if any case differs.

    python3 khan/quickjs/evidence.py --khan khan/target/debug/khan \
        --receipt khan/evidence/quickjs/<new-name>.json

Mutation tests use private copies under the work directory; the shared tree is
never edited. Nothing here is a profile qualification or publication approval.
"""
import argparse
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time

ROOT = Path(__file__).resolve().parent
REPO = ROOT.parent.parent
SCHEMA = "khan-quickjs-embedding-evidence-v1"
GROUPS = ("strings", "arrays", "async", "disposal", "handles", "bytecode")
INPUT_FILES = ("README.md", "manifest.json", "build.py", "generate.py", "run_suite.py", "evidence.py",
               "host.c", "host.h", "bridge.h", "cli.c", "consumer.c", "stress.c", "bare_engine.c",
               "sanitizer_shim.c", "scalar.kh", "example.js", "LICENSE.quickjs",
               "quickjs-2026-06-04.tar.xz")

spec = importlib.util.spec_from_file_location("khan_quickjs_build", ROOT / "build.py")
build = importlib.util.module_from_spec(spec)
sys.dont_write_bytecode = True
spec.loader.exec_module(build)


def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def run(argv, cwd=None, timeout=300, env=None, check=False):
    result = subprocess.run([str(a) for a in argv], cwd=cwd, capture_output=True, timeout=timeout,
                            env=env)
    if check and result.returncode:
        raise RuntimeError(f"{argv}: exit {result.returncode}: {result.stderr.decode(errors='replace')[-2000:]}")
    return result


def text(data):
    return data.decode("utf-8", "replace")


class Receipt:
    def __init__(self):
        self.cases = []

    def case(self, section, name, expected, observed, passed, **extra):
        item = {"section": section, "case": name, "expected": expected, "observed": observed,
                "pass": bool(passed)}
        item.update(extra)
        self.cases.append(item)
        return item

    def section(self, name):
        return [c for c in self.cases if c["section"] == name]


def version_line(argv):
    try:
        out = run(argv, timeout=20)
        return (text(out.stdout) or text(out.stderr)).strip().splitlines()[0]
    except Exception as error:  # a missing tool is recorded, never hidden
        return f"unavailable: {error}"


def which_record(name, version_args):
    path = shutil.which(name)
    if not path:
        return {"path": None, "version": "unavailable"}
    return {"path": path, "sha256": sha(path), "version": version_line([path, *version_args])}


# ---------------------------------------------------------------- engine pin
def engine_pin_section(receipt, manifest, archive_bytes):
    section = "bytecode-version-pin"
    manifest_sha = manifest["engine"]["sha256"]
    actual = hashlib.sha256(archive_bytes).hexdigest()
    receipt.case(section, "archive-sha256-equals-manifest-and-build-pin",
                 f"{manifest_sha} == {build.SHA256}", actual,
                 actual == manifest_sha == build.SHA256)
    with tarfile.open(fileobj=io.BytesIO(archive_bytes), mode="r:xz") as archive:
        source = archive.extractfile(f"quickjs-{build.VERSION}/quickjs.c").read().decode()
        version = archive.extractfile(f"quickjs-{build.VERSION}/VERSION").read().decode().strip()
    declared = re.findall(r"^#define BC_VERSION ([0-9]+)$", source, re.M)
    receipt.case(section, "archive-VERSION-equals-manifest", manifest["engine"]["version"], version,
                 version == manifest["engine"]["version"])
    receipt.case(section, "archive-quickjs.c-BC_VERSION-equals-manifest", str(manifest["engine"]["bc_version"]),
                 ",".join(declared), declared == [str(manifest["engine"]["bc_version"])],
                 quickjs_c_sha256=hashlib.sha256(source.encode()).hexdigest())
    host_pin = re.findall(r"^#define KQ_PINNED_BC_VERSION ([0-9]+)$", (ROOT / "host.c").read_text(), re.M)
    receipt.case(section, "host.c-KQ_PINNED_BC_VERSION-equals-source-constant", ",".join(declared),
                 ",".join(host_pin), host_pin == declared)
    try:
        build.check_engine_pin(source, manifest, (ROOT / "host.c").read_text())
        observed = "accepted"
    except ValueError as error:
        observed = str(error)
    receipt.case(section, "build.check_engine_pin-accepts-the-shipped-triple", "accepted", observed, observed == "accepted")
    return source


def mutation_cases(receipt, source, manifest, work, build_dir, khan, cc):
    section = "bytecode-version-pin"
    host = (ROOT / "host.c").read_text()

    def refused(name, fn, needle):
        try:
            fn()
            observed = "accepted"
        except ValueError as error:
            observed = str(error)
        receipt.case(section, name, f"refused: {needle}", observed, needle in observed)

    mutated_manifest = json.loads(json.dumps(manifest))
    mutated_manifest["engine"]["bc_version"] = 6
    refused("mutated-copy-manifest-bc_version-6-detected",
            lambda: build.check_engine_pin(source, mutated_manifest, host), "manifest bc_version")
    refused("mutated-copy-engine-source-BC_VERSION-6-detected",
            lambda: build.check_engine_pin(source.replace("#define BC_VERSION 5", "#define BC_VERSION 6"), manifest, host),
            "engine BC_VERSION mismatch")
    refused("mutated-copy-host-pin-6-detected",
            lambda: build.check_engine_pin(source, manifest, host.replace("KQ_PINNED_BC_VERSION 5", "KQ_PINNED_BC_VERSION 6")),
            "host KQ_PINNED_BC_VERSION")
    # The real build.py, run from private copies of the tree, must refuse each mutation.
    for name, mutate, needle in (
            ("archive-with-BC_VERSION-6", "archive", "engine BC_VERSION mismatch"),
            ("manifest-bc_version-6", "manifest", "manifest bc_version differs"),
            ("host-pin-6", "host", "host KQ_PINNED_BC_VERSION differs")):
        staged = work / f"mutate-{mutate}"
        shutil.copytree(ROOT, staged / "khan/quickjs", ignore=shutil.ignore_patterns("__pycache__"))
        shutil.copytree(REPO / "khan/runtime", staged / "khan/runtime")
        copy = staged / "khan/quickjs"
        if mutate == "archive":
            archive_path = copy / f"quickjs-{build.VERSION}.tar.xz"
            members = []
            with tarfile.open(archive_path, "r:xz") as old:
                for member in old.getmembers():
                    data = old.extractfile(member).read() if member.isfile() else None
                    if member.name.endswith("/quickjs.c"):
                        assert data.count(b"#define BC_VERSION 5") == 1
                        data = data.replace(b"#define BC_VERSION 5", b"#define BC_VERSION 6")
                        member.size = len(data)
                    members.append((member, data))
            with tarfile.open(archive_path, "w:xz") as new:
                for member, data in members:
                    new.addfile(member, io.BytesIO(data) if data is not None else None)
            script = (copy / "build.py").read_text().replace(build.SHA256, sha(archive_path))
            (copy / "build.py").write_text(script)
        elif mutate == "manifest":
            data = json.loads((copy / "manifest.json").read_text())
            data["engine"]["bc_version"] = 6
            (copy / "manifest.json").write_text(json.dumps(data, indent=2) + "\n")
        else:
            path = copy / "host.c"
            path.write_text(path.read_text().replace("KQ_PINNED_BC_VERSION 5", "KQ_PINNED_BC_VERSION 6"))
        result = run([sys.executable, copy / "build.py", "--khan", khan, "--cc", cc, "--out", staged / "out"], timeout=300)
        stderr = text(result.stderr)
        receipt.case(section, f"real-build.py-on-private-copy-refuses-{name}", f"nonzero exit, '{needle}', no manifest",
                     f"exit {result.returncode}, needle {'present' if needle in stderr else 'missing'}, "
                     f"manifest {'present' if (staged / 'out/manifest.json').exists() else 'absent'}",
                     result.returncode != 0 and needle in stderr and not (staged / "out/manifest.json").exists())
    # Link-time/runtime detection: a copy of the engine reporting BC_VERSION 6, and a copy of the host pinned to 6.
    engine = build_dir / "engine"
    flags = ["-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-I", build_dir / "inputs/bridge", "-I", build_dir, "-isystem", engine]
    objects = [build_dir / f"{stem}.o" for stem in ("dtoa", "libregexp", "libunicode", "cutils")]
    tail = [build_dir / "host.o", build_dir / "adapter.o", build_dir / "library.o", build_dir / "libkhan_runtime.a", "-ldl", "-lpthread", "-lm"]
    bc6 = work / "bc6"
    bc6.mkdir()
    patched = (engine / "quickjs.c").read_text()
    assert patched.count("#define BC_VERSION 5") == 1
    (bc6 / "quickjs.c").write_text(patched.replace("#define BC_VERSION 5", "#define BC_VERSION 6"))
    run([cc, "-std=gnu11", "-O2", "-fno-strict-aliasing", "-D_GNU_SOURCE", f'-DCONFIG_VERSION="{build.VERSION}"', "-w",
         "-I", engine, "-c", bc6 / "quickjs.c", "-o", bc6 / "quickjs6.o"], check=True)
    run([cc, *flags, build_dir / "inputs/bridge/stress.c", bc6 / "quickjs6.o", *objects, *tail, "-o", bc6 / "stress-engine6"], check=True)
    run([cc, *flags, build_dir / "inputs/bridge/bare_engine.c", bc6 / "quickjs6.o", *objects, "-ldl", "-lpthread", "-lm", "-o", bc6 / "bare-engine6"], check=True)
    result = run([bc6 / "stress-engine6", "pin"])
    line = json.loads(text(result.stdout).strip().splitlines()[0])
    receipt.case(section, "host-links-engine-with-BC_VERSION-6-kq_create-returns-NULL",
                 "host_pin 5, engine writes 6, kq_create NULL",
                 f"host_pin {line['host_pin']}, engine writes {line['engine_blob_version']}, kq_create {line['kq_create']}",
                 line["host_pin"] == 5 and line["engine_blob_version"] == 6 and line["kq_create"] == "NULL")
    (bc6 / "host6.c").write_text(host.replace("KQ_PINNED_BC_VERSION 5", "KQ_PINNED_BC_VERSION 6"))
    run([cc, *flags, "-c", bc6 / "host6.c", "-o", bc6 / "host6.o"], check=True)
    run([cc, *flags, build_dir / "inputs/bridge/stress.c", *[build_dir / f"{s}.o" for s in ("quickjs", "dtoa", "libregexp", "libunicode", "cutils")],
         bc6 / "host6.o", build_dir / "adapter.o", build_dir / "library.o", build_dir / "libkhan_runtime.a", "-ldl", "-lpthread", "-lm",
         "-o", bc6 / "stress-hostpin6"], check=True)
    result = run([bc6 / "stress-hostpin6", "pin"])
    line = json.loads(text(result.stdout).strip().splitlines()[0])
    receipt.case(section, "host-pinned-to-6-with-the-real-engine-kq_create-returns-NULL",
                 "host_pin 6, engine writes 5, kq_create NULL",
                 f"host_pin {line['host_pin']}, engine writes {line['engine_blob_version']}, kq_create {line['kq_create']}",
                 line["host_pin"] == 6 and line["engine_blob_version"] == 5 and line["kq_create"] == "NULL")
    result = run([build_dir / "stress", "pin"])
    line = json.loads(text(result.stdout).strip().splitlines()[0])
    receipt.case(section, "shipped-host-and-engine-agree-kq_create-succeeds",
                 "host_pin 5, engine writes 5, kq_create created",
                 f"host_pin {line['host_pin']}, engine writes {line['engine_blob_version']}, kq_create {line['kq_create']}",
                 line["host_pin"] == 5 and line["engine_blob_version"] == 5 and line["kq_create"] == "created")
    return bc6


# ------------------------------------------------------------ bytecode refusal
def bytecode_refusal(receipt, build_dir, bc6, work, cc):
    section = "bytecode-refusal"
    samples = work / "bytecode"
    samples.mkdir()
    script = samples / "script.js"
    script.write_text("globalThis.__bytecode_ran=1;'ran'")
    module = samples / "module.js"
    module.write_text("globalThis.__bytecode_ran=1;export default 'ran';")
    pinned = build_dir / "bare-engine"
    version = int(text(run([pinned, "version"], check=True).stdout).strip())
    receipt.case(section, "unrestricted-engine-version-byte-equals-pin", "5", str(version), version == 5)
    for kind, source, engine in (("script", script, pinned), ("module", module, pinned), ("script-engine-BC6", script, bc6 / "bare-engine6")):
        out = samples / f"{kind}.bin"
        mode = "module" if kind == "module" else "script"
        result = run([engine, "bc-write", mode, source, out], check=True)
        blob = out.read_bytes()
        want = 6 if kind.endswith("BC6") else 5
        receipt.case(section, f"engine-writes-{kind}-bytecode", f"genuine blob, leading byte {want}",
                     f"{len(blob)} bytes, leading byte {blob[0]}, sha256 {hashlib.sha256(blob).hexdigest()}",
                     blob[0] == want and len(blob) > 1)
        read = run([pinned, "bc-read", out])
        if want == 5:
            receipt.case(section, f"control-unrestricted-engine-reads-{kind}-blob", "exit 0",
                         f"exit {read.returncode}: {text(read.stdout).strip() or text(read.stderr).strip()}", read.returncode == 0)
        else:
            receipt.case(section, f"control-pinned-engine-rejects-{kind}-blob", "exit 1, invalid version (6 expected=5)",
                         f"exit {read.returncode}: {text(read.stderr).strip()}",
                         read.returncode == 1 and "invalid version (6 expected=5)" in text(read.stderr))
        host = run([build_dir / "stress", "bytecode-file", out])
        lines = [json.loads(l) for l in text(host.stdout).splitlines()]
        passed = host.returncode == 0 and lines and all(l["pass"] for l in lines)
        receipt.case(section, f"host-refuses-{kind}-bytecode-file", "KQ_SOURCE_ONLY refusal, no effect",
                     "; ".join(f"{l['case']}: {l['observed']}" for l in lines), passed)
    cli = run([build_dir / "khan-qjs", "--bytecode", script])
    receipt.case(section, "cli-bytecode-flag-refused", "exit 2, KQ_SOURCE_ONLY",
                 f"exit {cli.returncode}: {text(cli.stderr).strip()}", cli.returncode == 2 and b"KQ_SOURCE_ONLY" in cli.stderr)
    blob = (samples / "script.bin")
    cli = run([build_dir / "khan-qjs", blob])
    receipt.case(section, "cli-genuine-bytecode-file-refused", "exit 1, KQ_SOURCE_ONLY",
                 f"exit {cli.returncode}: {text(cli.stderr).strip()}", cli.returncode == 1 and b"KQ_SOURCE_ONLY" in cli.stderr)
    # Static audit: the shipped host/adapter/cli objects never reference deserialization, module loading or libc authorities.
    flags = ["-std=c11", "-O2", "-I", build_dir / "inputs/bridge", "-I", build_dir, "-isystem", build_dir / "engine"]
    run([cc, *flags, "-c", build_dir / "inputs/bridge/cli.c", "-o", work / "cli.o"], check=True)
    engine_forbidden = {"JS_ReadObject", "JS_EvalFunction", "JS_LoadModule", "JS_ResolveModule", "JS_SetModuleLoaderFunc",
                        "JS_SetModuleLoaderFunc2", "js_module_loader"}
    process_forbidden = {"dlopen", "dlsym", "system", "popen", "execve", "execvp", "fork", "socket", "connect", "getenv",
                         "fopen", "fopen64", "open", "openat"}
    for name, obj in (("host.o", build_dir / "host.o"), ("adapter.o", build_dir / "adapter.o"), ("cli.o", work / "cli.o")):
        undefined = sorted(l.split()[-1] for l in text(run(["nm", "-u", obj], check=True).stdout).splitlines() if l.strip())
        # The CLI alone opens the script file the operator names; library objects open nothing.
        banned = engine_forbidden | (process_forbidden - ({"fopen", "fopen64"} if name == "cli.o" else set()))
        hits = sorted(set(undefined) & banned)
        receipt.case(section, f"static-audit-{name}-has-no-bytecode-module-or-process-authority", "no forbidden undefined symbols",
                     f"forbidden: {hits}; undefined: {undefined}", not hits)
    defined = text(run(["nm", build_dir / "khan-qjs"], check=True).stdout)
    hits = sorted(set(re.findall(r"^\S+ [TDBRW] (js_std_\w+|js_os_\w+|js_module_loader|js_module_check_attributes|js_module_set_import_meta|js_init_module_\w+|js_load_file)$",
                                 defined, re.M)))
    receipt.case(section, "khan-qjs-links-no-quickjs-libc", "no global quickjs-libc.c symbols (js_std_*, js_os_*, js_module_loader, js_init_module_*, js_load_file)",
                 f"found: {hits}", not hits)


# ---------------------------------------------------------- bare-engine negative
SYNC_PROBE = r"""(()=>{
const g=globalThis, r={};
const own=o=>{try{return Object.getOwnPropertyNames(o).sort()}catch(e){return null}};
r.globals=own(g);
for(const n of ['Math','Object','Array','String','Number','Symbol','Function','Reflect','JSON','Promise','Error','BigInt','Boolean'])r['own:'+n]=g[n]===undefined?null:own(g[n]);
for(const [n,p] of [['Array.prototype',g.Array.prototype],['String.prototype',g.String.prototype],['Object.prototype',g.Object.prototype],['Function.prototype',g.Function.prototype],['Promise.prototype',g.Promise.prototype]])r['own:'+n]=own(p);
const t=f=>{try{return 'ok:'+String(f())}catch(e){return 'throws:'+(e&&e.name)}};
r.attempts={
 eval:t(()=>eval('1+2')),
 Function_constructor:t(()=>(new Function('return 7'))()),
 Function_constructor_reaches_global_eval:t(()=>(new Function('return typeof globalThis.eval'))()),
 Date_now_type:t(()=>typeof Date.now()),
 new_Date_time_type:t(()=>typeof new Date().getTime()),
 Math_random_in_unit_interval:t(()=>{const x=Math.random();return x>=0&&x<1}),
 Proxy:t(()=>typeof new Proxy({},{})),
 Map:t(()=>typeof new Map()),
 Set:t(()=>typeof new Set()),
 WeakMap:t(()=>typeof new WeakMap()),
 WeakRef:t(()=>typeof new WeakRef({})),
 Uint8Array:t(()=>new Uint8Array(4).length),
 ArrayBuffer:t(()=>new ArrayBuffer(8).byteLength),
 SharedArrayBuffer:t(()=>new SharedArrayBuffer(8).byteLength),
 Atomics:t(()=>typeof Atomics.add),
 RegExp:t(()=>new RegExp('a+').test('caat')),
 String_normalize:t(()=>'A\u030a'.normalize('NFC').length),
 JSON:t(()=>JSON.stringify({a:1})),
 Promise:t(()=>typeof Promise.resolve(1).then),
 Symbol:t(()=>typeof Symbol('x')),
 Reflect:t(()=>typeof Reflect.ownKeys),
 BigInt:t(()=>typeof BigInt(1)),
};
r.authority_globals={};
for(const n of ['std','os','require','module','process','Deno','Bun','fetch','XMLHttpRequest','WebSocket','navigator','window','document','self','setTimeout','setInterval','setImmediate','queueMicrotask','performance','crypto','WebAssembly','scriptArgs','console','print','gc','khan'])r.authority_globals[n]=typeof g[n];
return JSON.stringify(r);
})()"""
LIBC_PROBE = """import * as std from 'std';
import * as os from 'os';
const r={};
const t=f=>{try{return 'ok:'+String(f())}catch(e){return 'throws:'+(e&&e.name)}};
r.std_loadFile=t(()=>std.loadFile(%(txt)s).trim());
r.std_getenv_HOME_type=t(()=>typeof std.getenv('HOME'));
r.os_getcwd_is_string=t(()=>typeof os.getcwd()[0]);
r.os_setTimeout_type=t(()=>typeof os.setTimeout);
r.os_exec_type=t(()=>typeof os.exec);
r.Date_now_type=t(()=>typeof Date.now());
r.Math_random_in_unit_interval=t(()=>{const x=Math.random();return x>=0&&x<1});
r.dynamic_import_disk_module=await import(%(mod)s).then(m=>'imported:'+m.default,e=>'throws:'+e.name);
globalThis.__result=JSON.stringify(r);
"""
IMPORT_PROBE = """(async()=>{const out={};for(const spec of ['std','os',%(mod)s]){try{const m=await import(spec);out[spec]='imported:'+Object.keys(m).join(',')}catch(e){out[spec]='throws:'+(e&&e.name)+':'+(e&&e.message)}}return JSON.stringify(out)})()"""
# Denied authorities from manifest.json: how to reach each one in a script, and the identifiers probed.
DENIED_GLOBALS = {
    "filesystem": ["std", "os", "require", "module"],
    "network": ["fetch", "XMLHttpRequest", "WebSocket"],
    "process": ["process", "Deno", "Bun", "scriptArgs"],
    "wall-clock": ["performance"],
    "timers": ["setTimeout", "setInterval", "setImmediate"],
    "randomness": ["crypto"],
    "WebAssembly": ["WebAssembly"],
    "WebGPU": ["navigator"],
}


def bare_negative(receipt, manifest, build_dir, work, cc, archive_bytes):
    section = "bare-engine-negative"
    probe = work / "probe"
    probe.mkdir()
    secret_txt, secret_js = probe / "secret.txt", probe / "secret-module.js"
    secret_txt.write_text("secret-file-contents\n")
    secret_js.write_text('export default "module-loaded-from-disk";\n')
    (probe / "sync.js").write_text(SYNC_PROBE)
    (probe / "import.js").write_text(IMPORT_PROBE % {"mod": json.dumps(str(secret_js))})
    (probe / "libc.mjs").write_text(LIBC_PROBE % {"txt": json.dumps(str(secret_txt)), "mod": json.dumps(str(secret_js))})
    # Control engine that DOES link quickjs-libc.c (what a stock `qjs` is built from).
    libc = work / "libc-engine"
    libc.mkdir()
    with tarfile.open(fileobj=io.BytesIO(archive_bytes), mode="r:xz") as archive:
        for member in archive.getmembers():
            if member.isfile() and member.name.count("/") == 1 and member.name.endswith((".c", ".h")):
                (libc / Path(member.name).name).write_bytes(archive.extractfile(member).read())
    objects = []
    for stem in ("quickjs", "dtoa", "libregexp", "libunicode", "cutils", "quickjs-libc"):
        obj = libc / f"{stem}.o"
        run([cc, "-std=gnu11", "-O2", "-fno-strict-aliasing", "-D_GNU_SOURCE", f'-DCONFIG_VERSION="{build.VERSION}"', "-w",
             "-I", libc, "-c", libc / f"{stem}.c", "-o", obj], check=True, timeout=300)
        objects.append(obj)
    run([cc, "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-DKQ_BARE_WITH_LIBC", "-isystem", libc, build_dir / "inputs/bridge/bare_engine.c",
         *objects, "-ldl", "-lpthread", "-lm", "-o", libc / "bare-engine-libc"], check=True)
    configs = {
        "unrestricted-engine": [build_dir / "bare-engine", "probe"],
        "profile-without-khan-global": [build_dir / "khan-qjs", "--bare"],
        "profile": [build_dir / "khan-qjs"],
    }

    def report(config, script):
        argv = [*configs[config], probe / script]
        result = run(argv, timeout=30)
        if result.returncode:
            raise RuntimeError(f"{config} {script}: exit {result.returncode}: {text(result.stderr)}")
        return json.loads(text(result.stdout))

    sync = {name: report(name, "sync.js") for name in configs}
    imports = {name: report(name, "import.js") for name in configs}
    libc_run = run([libc / "bare-engine-libc", "probe", probe / "libc.mjs"], timeout=30)
    libc_report = json.loads(text(libc_run.stdout)) if libc_run.returncode == 0 else {"error": text(libc_run.stderr)}
    libc_symbols = sorted(set(re.findall(r"^\S+ T (js_std_loop|js_os_\w+|js_module_loader|js_init_module_std|js_init_module_os)$",
                                         text(run(["nm", libc / "bare-engine-libc"], check=True).stdout), re.M)))
    receipt.case(section, "control-nm-audit-pattern-finds-quickjs-libc-symbols-in-the-libc-engine", "js_std_loop, js_module_loader, js_init_module_os present",
                 f"found: {libc_symbols}", {"js_std_loop", "js_module_loader", "js_init_module_os"} <= set(libc_symbols))
    bare, shipped, bridge = sync["unrestricted-engine"], sync["profile-without-khan-global"], sync["profile"]
    # Positive control: an engine linked the way `qjs` is exposes fs/process/env/timers/module loading.
    expectations = {
        "std_loadFile": "ok:secret-file-contents", "std_getenv_HOME_type": "ok:string", "os_getcwd_is_string": "ok:string",
        "os_setTimeout_type": "ok:function", "os_exec_type": "ok:function", "Date_now_type": "ok:number",
        "Math_random_in_unit_interval": "ok:true", "dynamic_import_disk_module": "imported:module-loaded-from-disk"}
    for key, want in expectations.items():
        got = libc_report.get(key, libc_report.get("error"))
        receipt.case(section, f"control-engine-with-quickjs-libc-exposes-{key}", want, got, got == want)
    # Unrestricted engine without quickjs-libc: wall clock and randomness exist, host modules do not.
    for key, want in (("Date_now_type", "ok:number"), ("new_Date_time_type", "ok:number"), ("Math_random_in_unit_interval", "ok:true"),
                      ("eval", "ok:3"), ("Function_constructor", "ok:7")):
        receipt.case(section, f"unrestricted-engine-exposes-{key}", want, bare["attempts"][key], bare["attempts"][key] == want)
    for key in ("Date_now_type", "new_Date_time_type", "Math_random_in_unit_interval"):
        for config in ("profile-without-khan-global", "profile"):
            observed = sync[config]["attempts"][key]
            receipt.case(section, f"{config}-denies-{key}", "throws:*", observed, observed.startswith("throws:"))
    for authority, names in DENIED_GLOBALS.items():
        for name in names:
            for config in ("profile-without-khan-global", "profile"):
                observed = sync[config]["authority_globals"][name]
                receipt.case(section, f"{config}-has-no-{authority}-global-{name}", "undefined", observed, observed == "undefined")
    for config in configs:
        for spec, observed in imports[config].items():
            receipt.case(section, f"{config}-dynamic-import-{'disk-module' if spec.startswith('/') else spec}-denied",
                         "throws:ReferenceError:could not load module*", observed,
                         observed.startswith("throws:ReferenceError:could not load module"))
    receipt.case(section, "profile-retains-eval-and-Function-constructor-as-source-evaluation",
                 "eval ok:3, Function ok:7 (retained; source-only, no new authority)",
                 f"eval {bridge['attempts']['eval']}, Function {bridge['attempts']['Function_constructor']}",
                 bridge["attempts"]["eval"] == "ok:3" and bridge["attempts"]["Function_constructor"] == "ok:7")
    for key in ("JSON", "Promise", "Symbol", "Reflect", "BigInt"):
        receipt.case(section, f"profile-retains-{key}", bare["attempts"][key], bridge["attempts"][key], bridge["attempts"][key] == bare["attempts"][key])
    removed = sorted(set(bare["globals"]) - set(shipped["globals"]))
    added_bare = sorted(set(shipped["globals"]) - set(bare["globals"]))
    added_khan = sorted(set(bridge["globals"]) - set(shipped["globals"]))
    claimed = manifest["profile"]
    receipt.case(section, "global-names-removed-from-unrestricted-engine-match-manifest", json.dumps(claimed["removed_global_names"]),
                 json.dumps(removed), removed == claimed["removed_global_names"])
    receipt.case(section, "global-names-added-by-bare-profile", "[]", json.dumps(added_bare), added_bare == [])
    receipt.case(section, "global-names-added-by-bridge-match-manifest", json.dumps(claimed["added_global_names"]), json.dumps(added_khan),
                 added_khan == claimed["added_global_names"])
    removed_members = {}
    for key in bare:
        if key.startswith("own:"):
            gone = sorted(set(bare[key] or []) - set(shipped[key] or []))
            if gone:
                removed_members[key[4:]] = gone
    receipt.case(section, "builtin-members-removed-match-manifest", json.dumps(claimed["removed_builtin_members"], sort_keys=True),
                 json.dumps(removed_members, sort_keys=True), removed_members == claimed["removed_builtin_members"])
    receipt.case(section, "Math.random-is-defined-but-undefined-non-writable", "own property present, value undefined",
                 f"in unrestricted: {'random' in bare['own:Math']}, profile own property present: {'random' in shipped['own:Math']}, "
                 f"profile call: {shipped['attempts']['Math_random_in_unit_interval']}",
                 "random" in shipped["own:Math"] and shipped["attempts"]["Math_random_in_unit_interval"].startswith("throws:"))
    return {"configs": list(configs), "removed_global_names": removed, "added_global_names": added_khan,
            "removed_builtin_members": removed_members, "probe_files_sha256": {p.name: sha(p) for p in sorted(probe.iterdir())}}


# ------------------------------------------------------------------ stress runs
def stress_groups(receipt, build_dir, env=None):
    summary = {}
    for group in GROUPS:
        started = time.monotonic()
        result = run([build_dir / "stress", group], timeout=240, env=env)
        records = []
        for line in text(result.stdout).splitlines():
            try:
                records.append(json.loads(line))
            except ValueError:
                pass
        if not records:
            receipt.case("stress-" + group, "group-ran", "case records", f"exit {result.returncode}: {text(result.stderr)[-500:]}", False)
        for r in records:
            receipt.case("stress-" + group, r["case"], r["expected"], r["observed"], r["pass"])
        summary[group] = {"exit": result.returncode, "cases": len(records), "differed": sum(not r["pass"] for r in records),
                          "seconds": round(time.monotonic() - started, 2), "summary_line": text(result.stderr).strip().splitlines()[-1] if result.stderr else ""}
    return summary


def sanitizer_run(receipt, build_dir, work, cc):
    section = "sanitizers"
    san = work / "san"
    san.mkdir()
    engine = build_dir / "engine"
    asan = ["-fsanitize=address", "-fno-omit-frame-pointer", "-g", "-O1"]
    both = ["-fsanitize=address,undefined", "-fno-sanitize-recover=undefined", "-fno-omit-frame-pointer", "-g", "-O1"]
    includes = ["-I", build_dir / "inputs/bridge", "-I", build_dir, "-isystem", engine]
    objects = []
    try:
        for stem in ("quickjs", "dtoa", "libregexp", "libunicode", "cutils"):
            obj = san / f"{stem}.o"
            run([cc, "-std=gnu11", "-fno-strict-aliasing", "-D_GNU_SOURCE", f'-DCONFIG_VERSION="{build.VERSION}"', "-w", *asan, *includes,
                 "-c", engine / f"{stem}.c", "-o", obj], check=True, timeout=300)
            objects.append(obj)
        for name in ("host", "adapter", "stress"):
            source = build_dir / ("inputs/bridge/" + name + ".c") if name != "adapter" else build_dir / "adapter.c"
            obj = san / f"{name}.o"
            run([cc, "-std=c11", "-Wall", "-Wextra", "-Werror", "-DKQ_NO_ALLOC_COUNT", *both, *includes, "-c", source, "-o", obj], check=True, timeout=300)
            objects.append(obj)
        run([cc, "-c", "-O1", "-g", ROOT / "sanitizer_shim.c", "-o", san / "shim.o"], check=True)
        run([cc, *both, *objects, san / "shim.o", build_dir / "library.o", build_dir / "libkhan_runtime.a", "-Wl,--wrap=setrlimit",
             "-ldl", "-lpthread", "-lm", "-o", san / "stress-san"], check=True, timeout=300)
    except RuntimeError as error:
        receipt.case(section, "sanitizer-build", "built with -fsanitize=address,undefined", str(error)[-800:], False)
        return {"built": False}
    env = dict(os.environ, ASAN_OPTIONS="detect_leaks=1:abort_on_error=0:exitcode=23", UBSAN_OPTIONS="print_stacktrace=1:halt_on_error=1")
    control = run([san / "stress-san", "leak-control"], env=env, timeout=60)
    lsan_live = control.returncode == 23 and b"LeakSanitizer" in control.stderr
    receipt.case(section, "control-LeakSanitizer-reports-a-deliberate-77-byte-leak", "exit 23 with LeakSanitizer report",
                 f"exit {control.returncode}: " + next((l for l in text(control.stderr).splitlines() if "SUMMARY" in l or "ERROR" in l), "no sanitizer report"),
                 lsan_live)
    groups = {}
    for group in GROUPS:
        started = time.monotonic()
        result = run([san / "stress-san", group], env=env, timeout=600)
        records = [json.loads(l) for l in text(result.stdout).splitlines() if l.startswith("{")]
        reported = any(marker in result.stderr for marker in (b"ERROR: AddressSanitizer", b"LeakSanitizer", b"runtime error"))
        clean = result.returncode == 0 and not reported
        counted = [r for r in records if not r["observed"].startswith("unmeasured")]
        receipt.case(section, f"asan-ubsan-lsan-{group}", "exit 0, no sanitizer report, all cases pass",
                     f"exit {result.returncode}, {len(records)} cases ({len(counted)} behavioural), "
                     f"{sum(not r['pass'] for r in records)} differed, sanitizer report {'present' if reported else 'absent'}"
                     + ("" if clean else f": {text(result.stderr)[-600:]}"), clean and all(r["pass"] for r in records) and lsan_live)
        groups[group] = {"exit": result.returncode, "cases": len(records), "seconds": round(time.monotonic() - started, 2)}
    return {"built": True, "leak_sanitizer_live": lsan_live, "groups": groups,
            "setrlimit_wrapper": "RLIMIT_AS bound skipped in this evidence build only; CPU/core/stack limits applied unchanged"}


# ------------------------------------------------------------------------ main
def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--khan", type=Path, required=True)
    parser.add_argument("--receipt", type=Path, required=True)
    parser.add_argument("--work", type=Path, help="fresh work directory (default: new temporary directory, kept)")
    parser.add_argument("--cc", default="clang")
    parser.add_argument("--rustc", default="rustc")
    args = parser.parse_args()
    if args.receipt.exists():
        raise SystemExit(f"receipt already exists (receipts are never overwritten): {args.receipt}")
    work = args.work or Path(tempfile.mkdtemp(prefix="khan-quickjs-evidence-"))
    if args.work:
        work.mkdir(parents=True, exist_ok=False)
    work = work.resolve()
    khan = args.khan.resolve(strict=True)
    manifest = json.loads((ROOT / "manifest.json").read_text())
    archive_bytes = (ROOT / f"quickjs-{build.VERSION}.tar.xz").read_bytes()
    receipt = Receipt()
    cc = shutil.which(args.cc)
    toolchain = {"cc": which_record(args.cc, ["--version"]), "rustc": which_record(args.rustc, ["--version"]),
                 "python": {"path": sys.executable, "version": sys.version.split()[0]},
                 "nm": which_record("nm", ["--version"]), "khan": {"path": str(khan), "sha256": sha(khan), "version": version_line([khan, "--version"])},
                 "uname": text(run(["uname", "-srm"]).stdout).strip(), "valgrind": shutil.which("valgrind") or "unavailable"}
    source = engine_pin_section(receipt, manifest, archive_bytes)
    build_dir = work / "build"
    started = time.monotonic()
    built = run([sys.executable, ROOT / "build.py", "--khan", khan, "--cc", cc, "--rustc", toolchain["rustc"]["path"] or args.rustc, "--out", build_dir],
                timeout=900)
    receipt.case("build", "build.py-succeeds-and-seals-manifest", "exit 0, manifest.json written",
                 f"exit {built.returncode}, manifest {'present' if (build_dir / 'manifest.json').exists() else 'absent'}",
                 built.returncode == 0 and (build_dir / "manifest.json").exists())
    if built.returncode:
        sys.stderr.write(text(built.stderr)[-3000:])
        finish(args, receipt, toolchain, manifest, None, {}, work)
        raise SystemExit(1)
    build_seconds = round(time.monotonic() - started, 1)
    sealed = json.loads((build_dir / "manifest.json").read_text())
    suite_receipt = work / "suite-receipt.json"
    suite = run([sys.executable, ROOT / "run_suite.py", "--build", build_dir, "--receipt", suite_receipt], timeout=900)
    match = re.search(r"quickjs-native-suite-ok (\d+) cases", text(suite.stdout))
    suite_cases = json.loads(suite_receipt.read_text())["cases"] if suite_receipt.exists() else []
    receipt.case("baseline-suite", "run_suite.py-passes-every-case", "exit 0, quickjs-native-suite-ok N cases",
                 f"exit {suite.returncode}: {text(suite.stdout).strip() or text(suite.stderr)[-400:]}", suite.returncode == 0 and bool(match),
                 case_names=[c["case"] for c in suite_cases], receipt_sha256=sha(suite_receipt) if suite_receipt.exists() else None)
    example = run([build_dir / "khan-qjs", ROOT / "example.js"])
    expected_example = '{"label":"native Khan scalar map","squares":["81","0","49"],"mixed":["-2147483648","9223372036854775807","1.25","-2.5","true"],"boolean":false}\n'
    receipt.case("baseline-suite", "example.js-independent-expected-JSON", expected_example.strip(), text(example.stdout).strip(),
                 example.returncode == 0 and text(example.stdout) == expected_example)
    bc6 = mutation_cases(receipt, source, manifest, work, build_dir, khan, cc)
    bytecode_refusal(receipt, build_dir, bc6, work, cc)
    bare = bare_negative(receipt, manifest, build_dir, work, cc, archive_bytes)
    stress = stress_groups(receipt, build_dir)
    sanitizers = sanitizer_run(receipt, build_dir, work, cc)
    extra = {"build_seconds": build_seconds, "build_dir": str(build_dir), "sealed_manifest_sha256": sha(build_dir / "manifest.json"),
             "artifacts_sha256": sealed["artifacts_sha256"], "stress_groups": stress, "bare_engine": bare, "sanitizers": sanitizers}
    finish(args, receipt, toolchain, manifest, sealed, extra, work)


def finish(args, receipt, toolchain, manifest, sealed, extra, work):
    sections = {}
    for c in receipt.cases:
        s = sections.setdefault(c["section"], {"cases": 0, "passed": 0, "failed": 0})
        s["cases"] += 1
        s["passed" if c["pass"] else "failed"] += 1
    failed = [c for c in receipt.cases if not c["pass"]]
    document = {
        "schema": SCHEMA, "claim_class": "private-executed-embedding-profile-evidence",
        "qualification": "not-qualified", "publication_authorized": False,
        "note": "Local observations of the private native QuickJS route. Not a profile qualification, security sandbox claim, "
                "ADR acceptance or publication approval. Sanitizer runs skip only the RLIMIT_AS bound (see sanitizers).",
        "command": "python3 khan/quickjs/evidence.py --khan <khan> --receipt <new receipt>",
        "toolchain": toolchain,
        "inputs_sha256": {name: sha(ROOT / name) for name in INPUT_FILES},
        "engine": {"name": manifest["engine"]["name"], "version": manifest["engine"]["version"], "archive_sha256": manifest["engine"]["sha256"],
                   "bc_version": manifest["engine"]["bc_version"]},
        "summary": {"cases": len(receipt.cases), "passed": len(receipt.cases) - len(failed), "failed": len(failed), "sections": sections},
        "failing_cases": failed,
        "unmeasured": [
            {"item": "valgrind", "reason": "valgrind is not installed on this host; AddressSanitizer/UBSan/LeakSanitizer were used instead"
             if not toolchain["valgrind"] or toolchain["valgrind"] == "unavailable" else "not run"},
            {"item": "double kq_destroy of one host", "reason": "documented undefined (free each host once); the pointer cannot be validated after free, so no case exists"},
            {"item": "slot generation saturation at UINT64_MAX", "reason": "needs 2^64 open/dispose cycles on one slot; unreachable, retirement logic read but not executed"},
            {"item": "kq_eval_source after kq_destroy", "reason": "use-after-free by contract; not testable without invoking undefined behaviour"},
            {"item": "native Khan trap, infinite native loop and watchdog exit 124/125 under sanitizers", "reason": "process-terminal outcomes are covered by run_suite.py cases in separate processes, not repeated here"},
            {"item": "other platforms/compilers", "reason": "single Linux x86_64 clang build only"}],
        "build": extra,
        "work_dir": str(work),
        "cases": receipt.cases,
    }
    args.receipt.parent.mkdir(parents=True, exist_ok=True)
    with args.receipt.open("x") as output:
        output.write(json.dumps(document, indent=1) + "\n")
    print(f"quickjs-embedding-evidence: {len(receipt.cases)} cases, {len(failed)} differed; receipt {args.receipt} sha256 {sha(args.receipt)}")
    for c in failed:
        print(f"  DIFFERS [{c['section']}] {c['case']}: expected {c['expected']!r}, observed {c['observed']!r}"[:400])
    if failed:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
