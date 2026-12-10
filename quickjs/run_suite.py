#!/usr/bin/env python3
"""Exercise shipped native embedding, never a qjs CLI subprocess.

Run only after the owner builds the engine, generated Khan exports and bridge.
Each dangerous case uses a fresh dedicated process and hard outer timeout.
"""
import argparse
import json
from pathlib import Path
import shutil
import sys
import subprocess
import tempfile


def run(binary, directory, name, source, options=(), code=0, expected=None, contains=None):
    path = directory / (name + ".js")
    path.write_bytes(source.encode("utf-8") if isinstance(source, str) else source)
    result = subprocess.run([str(binary), *options, str(path)], capture_output=True, timeout=8)
    accepted = code if isinstance(code, tuple) else (code,)
    if result.returncode not in accepted:
        raise AssertionError(f"{name}: exit {result.returncode}, expected {accepted}: {result.stderr!r}")
    if expected is not None and result.stdout != expected.encode("utf-8") + b"\n":
        raise AssertionError(f"{name}: unexpected result {result.stdout!r}")
    if contains is not None and contains.encode() not in result.stderr:
        raise AssertionError(f"{name}: missing diagnostic {contains!r}: {result.stderr!r}")
    return {"case": name, "exit": result.returncode, "stdout": result.stdout.decode("utf-8", "replace"),
            "stderr": result.stderr.decode("utf-8", "replace")}

def rejected_builds(build, directory):
    manifest = json.loads((build / "manifest.json").read_text())
    root = Path(__file__).resolve().parent
    source = directory / "aliases.kh"
    source.write_text("fn fake()->i32{0i32} fn spin()->i64{while {true} {} 0}\n")
    common = ["--khan", manifest["compiler_input"]["path"],
              "--cc", manifest["tools"]["cc"]["path"],
              "--rustc", manifest["tools"]["rustc"]["path"]]
    receipts = []
    for symbol in ("setitimer", "setrlimit"):
        output = directory / ("rejected-" + symbol)
        result = subprocess.run([sys.executable, str(root / "build.py"), *common,
                                 "--source", str(source), "--export", "fake=" + symbol,
                                 "--export", "spin=api_spin", "--out", str(output)],
                                capture_output=True, timeout=180)
        if not result.returncode or b"KQ_EXPORT_NAMESPACE" not in result.stderr or (output / "manifest.json").exists() or (output / "khan-qjs").exists():
            raise AssertionError(f"native export collision admitted: {symbol}: {result!r}")
        receipts.append({"case": "deny-native-definition-" + symbol, "exit": result.returncode})
    # Mutate only a private fixture copy while a real Clang build consumes its
    # frozen host snapshot. A manifest must not attest the later source bytes.
    staged = directory / "identity-fixture"
    bridge = staged / "khan/quickjs"
    shutil.copytree(root, bridge, ignore=shutil.ignore_patterns("__pycache__"))
    shutil.copytree(root.parent / "runtime", staged / "khan/runtime")
    original = bridge / "host.c"
    marker = directory / "mutation-observed"
    wrapper = directory / "mutating-cc"
    real_cc = manifest["tools"]["cc"]["path"]
    wrapper.write_text("#!/usr/bin/env python3\nimport os,sys\nfrom pathlib import Path\n"
                       f"original=Path({str(original)!r})\nmarker=Path({str(marker)!r})\n"
                       "if not marker.exists() and any(Path(a).name=='host.c' for a in sys.argv[1:]):\n"
                       "    original.write_bytes(original.read_bytes()+b'\\n/* concurrent input revision */\\n')\n"
                       "    marker.write_text('changed')\n"
                       f"os.execv({real_cc!r},[{real_cc!r},*sys.argv[1:]])\n")
    wrapper.chmod(0o755)
    output = directory / "changed-input-build"
    result = subprocess.run([sys.executable, str(bridge / "build.py"),
                             "--khan", manifest["compiler_input"]["path"],
                             "--cc", str(wrapper), "--rustc", manifest["tools"]["rustc"]["path"],
                             "--out", str(output)], capture_output=True, timeout=180)
    if not marker.exists() or not result.returncode or b"KQ_BUILD_INPUT_CHANGED" not in result.stderr or (output / "manifest.json").exists():
        raise AssertionError(f"changed input received a sealed manifest: {result!r}")
    receipts.append({"case": "reject-build-input-revision-race", "exit": result.returncode})
    return receipts



def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build", type=Path, required=True)
    parser.add_argument("--receipt", type=Path)
    args = parser.parse_args()
    build = args.build.resolve(strict=True)
    binary = build / "khan-qjs"
    cases = []
    consumer = subprocess.run([str(build / "consumer")], capture_output=True, timeout=12)
    if consumer.returncode or consumer.stdout != b"quickjs-native-consumer-ok\n":
        raise AssertionError(f"native consumer: {consumer!r}")
    cases.append({"case": "native-consumer", "exit": consumer.returncode, "stdout": consumer.stdout.decode()})
    with tempfile.TemporaryDirectory(prefix="khan-quickjs-consumer-") as temporary:
        directory = Path(temporary)
        def case(name, source, **kwargs):
            cases.append(run(binary, directory, name, source, **kwargs))
        case("bare-missing-authorities", "JSON.stringify(['khan','WebAssembly','navigator','fetch','Date','performance','std','os','setTimeout'].map(n=>[n,typeof globalThis[n]]).concat([['Math.random',typeof Math.random]]))",
             options=("--bare",), expected='[["khan","undefined"],["WebAssembly","undefined"],["navigator","undefined"],["fetch","undefined"],["Date","undefined"],["performance","undefined"],["std","undefined"],["os","undefined"],["setTimeout","undefined"],["Math.random","undefined"]]')
        case("source-engine-no-module-authority", "(async()=>{try{await import('./unauthorized.js');return 'bad'}catch(e){return 'denied'}})()", expected="denied")
        case("native-independent-result", "String(khan.functions.api_square(-12n))", expected="144")
        case("array-budget", "(()=>{try{khan.open('large',Array(4097).fill(0n))}catch(e){return e.message}return 'bad'})()", expected="KQ_ARRAY_LIMIT")
        case("label-budget", "(()=>{try{khan.open('x'.repeat(65537),[])}catch(e){return e.message}return 'bad'})()", expected="KQ_LABEL_LIMIT")
        case("resource-total-budget", "(()=>{const t=khan.open('full',Array(4096).fill(1n));try{khan.open('more',[1n]);return 'bad'}catch(e){return e.message}finally{khan.dispose(t)}})()", expected="KQ_ARRAY_LIMIT")
        case("resource-slot-budget-and-reuse", "(()=>{const tokens=Array.from({length:32},()=>khan.open('x',[]));let message;try{khan.open('overflow',[])}catch(e){message=e.message}tokens.forEach(t=>khan.dispose(t));const t=khan.open('reused',[8n]);const values=khan.map(t,'api_square');khan.dispose(t);return message+'|'+values.map(String).join(',')})()", expected="KQ_RESOURCE_LIMIT: admission changed during array getters|64")
        case("reentrant-owned-admission", "(()=>{const tokens=[];const a=[0n];Object.defineProperty(a,0,{get(){for(let i=0;i<32;i++)tokens.push(khan.open('inner',[]));return 9n}});let message;try{khan.open('outer',a)}catch(e){message=e.message}tokens.forEach(t=>khan.dispose(t));const t=khan.open('after',[3n]);const mapped=khan.map(t,'api_square');khan.dispose(t);return message+'|'+mapped.map(String).join(',')})()", expected="KQ_RESOURCE_LIMIT: admission changed during array getters|9")
        case("owned-output-bypasses-prototype-setter", "(()=>{const t=khan.open('x',[1n,2n]);let calls=0;Object.defineProperty(Array.prototype,'0',{configurable:true,set(){calls++;khan.dispose(t)}});try{const values=khan.values(t);const mapped=khan.map(t,'api_square');const tuple=khan.functions.api_mix(3,4n,1.25,-2.5);return calls+'|'+values.map(String).join(',')+'|'+mapped.map(String).join(',')+'|'+tuple.map(String).join(',')+'|'+khan.label(t)}finally{delete Array.prototype[0];khan.dispose(t)}})()", expected="0|1,2|1,4|3,4,1.25,-2.5,true|x")
        case("label-rejects-high-surrogate", r"(()=>{try{khan.open('\ud800',[])}catch(e){return e.message}return 'bad'})()", expected="KQ_UTF8: label contains a lone surrogate")
        case("label-rejects-low-surrogate", r"(()=>{try{khan.open('\udfff',[])}catch(e){return e.message}return 'bad'})()", expected="KQ_UTF8: label contains a lone surrogate")
        case("copied-result-rejects-surrogate", r"'\ud800'", code=1, contains="KQ_UTF8")
        case("copied-error-rejects-surrogate", r"throw '\udfff'", code=1, contains="KQ_UTF8")
        case("copied-result-preserves-nul", r"'a\0b'", expected="a\0b")
        case("scalar-i32-bounds", "(()=>{try{khan.functions.api_mix(2147483648,0n,1,1)}catch(e){return e.message}return 'bad'})()", expected="KQ_I32: exact signed i32 Number required")
        case("scalar-f32-bounds", "(()=>{try{khan.functions.api_mix(0,0n,1e100,1)}catch(e){return e.message}return 'bad'})()", expected="KQ_FLOAT: finite representable Number required")
        case("scalar-no-coercion", "(()=>{try{khan.functions.api_both(1,true)}catch(e){return e.message}return 'bad'})()", expected="KQ_BOOL: Boolean required")
        case("native-trap-process-terminal", "try{khan.functions.api_divide(1n,0n)}catch(e){'pretend recovery'}", code=1, contains="R001: division or remainder by zero")
        case("native-callback-hard-watchdog", "khan.functions.api_spin();'unreachable'", code=124)
        case("script-deadline", "while(true){}", code=(1, 124))
        case("cancel-before-start", "'unreachable'", options=("--cancel",), code=1, contains="KQ_CANCELLED")
        case("callback-budget", "khan.functions.api_square(1n);khan.functions.api_square(2n);khan.functions.api_square(3n);'bad'", options=("--tiny-callbacks",), code=1, contains="KQ_CALLBACK_LIMIT")
        case("job-budget", "Promise.resolve().then(()=>1).then(()=>2).then(()=>3).then(()=>4).then(()=>5).then(()=> 'bad')", options=("--tiny-jobs",), code=1, contains="KQ_JOB_LIMIT_OR_CANCELLED")
        case("heap-budget", "Array(1000000).fill('large')", options=("--tiny-heap",), code=1)
        case("stack-budget", "function recurse(){return 1+recurse()}recurse()", code=1)
        case("uncaught-async-error", "(async()=>{throw new Error('real async failure')})()", code=1, contains="real async failure")
        case("unhandled-promise-rejection", "Promise.reject(new Error('unhandled real rejection'));'done'", code=1, contains="unhandled real rejection")
        case("pending-without-authority", "new Promise(()=>{})", code=1, contains="KQ_PENDING")
        case("bytecode-mode-not-exposed", "'ignored'", options=("--bytecode",), code=2, contains="KQ_SOURCE_ONLY")
        case("non-source-bytes", bytes([5, 0, 255, 1]), code=1, contains="KQ_SOURCE_ONLY")
        case("invalid-utf8", b"'\xed\xa0\x80'", code=1, contains="KQ_SOURCE_ONLY")
        case("source-budget", b" " * (1048576+1), code=1, contains="KQ_SOURCE_ONLY")
        cases.extend(rejected_builds(build,directory))
    receipt = {"schema": "khan-quickjs-consumer-evidence-v1", "claim_class": "private-executed-consumer-cases",
               "build_manifest": json.loads((build / "manifest.json").read_text()), "cases": cases}
    if args.receipt:
        with args.receipt.open("x") as output:
            output.write(json.dumps(receipt, indent=2) + "\n")
    print(f"quickjs-native-suite-ok {len(cases)} cases")


if __name__ == "__main__":
    main()
