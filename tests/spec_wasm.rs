//! Executable assertions for the Wasm, web-doctor, buffer-resource and common-VM
//! rules of the specification (slice GapWasmWeb). Every test drives production
//! code: the `khan` CLI, the shipped web modules under Node, or the separate
//! `khan/vm` crate through its own cargo commands. A missing tool (node, clang,
//! cargo) fails the test loudly; nothing is skipped.
#[path = "common/exec_fixture.rs"]
mod exec_fixture;
use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}
fn repo() -> PathBuf {
    root().parent().unwrap().to_path_buf()
}

/// Unique temporary directory, removed on drop.
struct Scratch(PathBuf);
impl Scratch {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "khan-spec-wasm-{}-{tag}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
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

fn khan<I, S>(args: I) -> Output
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    Command::new(env!("CARGO_BIN_EXE_khan"))
        .args(args)
        .output()
        .unwrap()
}
fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}
fn node<I, S>(script: &str, args: I) -> Output
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    Command::new("node")
        .current_dir(root())
        .args(["--input-type=module", "-e", script])
        .args(args)
        .output()
        .expect("node must be on PATH for these tests")
}
/// Run a Node script that prints one JSON document and parse it.
fn node_json<I, S>(script: &str, args: I) -> Value
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let out = node(script, args);
    assert!(
        out.status.success(),
        "node failed: {}\n{}",
        text(&out.stdout),
        text(&out.stderr)
    );
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("node output is not JSON ({e}): {}", text(&out.stdout)))
}
fn cargo() -> Command {
    let mut command = Command::new(option_env!("CARGO").unwrap_or("cargo"));
    command.env_remove("CARGO_BUILD_TARGET");
    command
}
fn build_wasm(source: &Path, out: &Path, extra: &[&str]) -> Output {
    khan(
        [
            OsStr::new("build"),
            source.as_os_str(),
            OsStr::new("--target"),
            OsStr::new("wasm32-web"),
        ]
        .into_iter()
        .chain(extra.iter().map(OsStr::new))
        .chain([OsStr::new("-o"), out.as_os_str()]),
    )
}

// ---------------------------------------------------------------------------
// BUFFER-007 / BUFFER-010: resource-wasm-0 binding, ceilings, workers
// ---------------------------------------------------------------------------

const RESOURCE_EXTRAS: &str = "fn bounds(){1 buffer.new let b b 1 buffer.get println} fn negative_length(){-1 buffer.new drop} fn overflow_length(){9223372036854775807 buffer.new drop} fn trap_with_live(){7 println 1 buffer.new let b b -1 buffer.get println} fn passthrough(take b Buffer<i64>)->Buffer<i64>{b} fn ownership()->i64{1 buffer.new let b b 0 42 buffer.set b passthrough let c c 0 buffer.get} fn length(in b Buffer<i64>)->i64{b buffer.len} fn loop_cleanup(){100 while{dup 0 >}{1 buffer.new length drop 1 -} drop 2097152 buffer.new buffer.len println}";

const BUFFER_JS: &str = r#####"
import fs from 'node:fs';
import {createHash} from 'node:crypto';
import {instantiatePackage} from './web/wasm-runtime.mjs';
import {createBufferRuntime} from './web/buffer-runtime.mjs';
import {createWorkerScheduler} from './web/worker-runtime.mjs';
const [wasmPath, manifestPath] = process.argv.slice(1);
const bytes = new Uint8Array(fs.readFileSync(wasmPath));
const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
const out = {};
const u32 = (b, st) => { let v = 0, s = 0, x; do { x = b[st.at++]; v += (x & 127) * 2 ** s; s += 7; } while (x & 128); return v; };
function parse(b) {
  const st = {at: 8}, types = [], imports = [], dec = new TextDecoder();
  while (st.at < b.length) {
    const id = b[st.at++], size = u32(b, st), end = st.at + size;
    if (id === 1) {
      const n = u32(b, st);
      for (let i = 0; i < n; i++) { st.at++; const p = [], r = []; let c = u32(b, st); for (; c > 0; c--) p.push(b[st.at++]); c = u32(b, st); for (; c > 0; c--) r.push(b[st.at++]); types.push([p, r]); }
    } else if (id === 2) {
      const n = u32(b, st);
      for (let i = 0; i < n; i++) {
        let l = u32(b, st); const mod = dec.decode(b.subarray(st.at, st.at + l)); st.at += l;
        l = u32(b, st); const name = dec.decode(b.subarray(st.at, st.at + l)); st.at += l;
        const kind = b[st.at++], idxAt = st.at, type = u32(b, st); imports.push({mod, name, kind, type, idxAt});
      }
    }
    st.at = end;
  }
  return {types, imports};
}
const code = {0x7e: 'i64', 0x7f: 'i32'};
const sig = ([p, r]) => `(${p.map(t => code[t]).join(',')})->(${r.map(t => code[t]).join(',')})`;
const parsed = parse(bytes);
out.abi = [manifest.abi_version, manifest.max_resource_bytes, manifest.max_resource_handles, manifest.max_memory_bytes];
out.imports = Object.fromEntries(parsed.imports.filter(i => i.name.startsWith('khan_buffer')).map(i => [`${i.mod}.${i.name}`, sig(parsed.types[i.type])]).sort());
out.callable = Object.fromEntries(Object.entries(manifest.functions).map(([k, f]) => [k, f.callable]));
const errorOf = async work => { try { await work(); return null; } catch (e) { return {code: e.code ?? null, message: String(e.message)}; } };
async function open(overrides = {}, sink = {text: ''}, output = t => { sink.text += t; }) {
  return instantiatePackage({...manifest, ...overrides}, bytes, {output});
}
{
  const sink = {text: ''}, rt = await open({}, sink);
  rt.call('main');
  out.main = [sink.text, String(rt.call('ownership'))];
  const s = rt.snapshot(); out.afterClean = [s.state, s.resource_bytes, s.resource_handles];
  out.bufferCall = await errorOf(() => rt.call('passthrough', [1n]));
  out.stateAfterRejectedCall = rt.snapshot().state;
  rt.dispose();
}
{
  const forged = structuredClone(manifest); forged.functions.passthrough.callable = true;
  out.forged = await errorOf(() => open({functions: forged.functions}));
  const scalarAbi = {...manifest, abi_version: 'scalar-wasm-0'}; delete scalarAbi.max_resource_bytes; delete scalarAbi.max_resource_handles;
  out.scalarAbi = await errorOf(() => instantiatePackage(scalarAbi, bytes, {output() {}}));
}
out.failures = {};
for (const name of ['bounds', 'negative_length', 'overflow_length', 'trap_with_live']) {
  const sink = {text: ''}, rt = await open({}, sink);
  const e = await errorOf(() => rt.call(name));
  out.failures[name] = [e?.code, sink.text, rt.snapshot().state];
}
{
  const sink = {text: ''}, rt = await open({max_resource_bytes: 1048576}, sink);
  const e = await errorOf(() => rt.call('loop_cleanup'));
  out.reducedBytes = [e?.code, sink.text];
  const rt2 = await open({max_resource_bytes: 16777216}, sink); rt2.call('loop_cleanup'); out.fullBytes = sink.text; rt2.dispose();
}
{
  const rt = await open({}, {text: ''}, () => { throw new Error('sink failure'); });
  const e = await errorOf(() => rt.call('main'));
  out.outputFailure = [e?.code, rt.snapshot().state, (await errorOf(() => rt.call('main')))?.message];
  rt.dispose();
}
{
  const mutated = new Uint8Array(bytes);
  const len = parsed.imports.find(i => i.name === 'khan_buffer_len'), get = parsed.imports.find(i => i.name === 'khan_buffer_get');
  mutated[len.idxAt] = get.type;
  const m = {...manifest, module: {...manifest.module, sha256: createHash('sha256').update(mutated).digest('hex')}};
  out.wrongHostSignature = (await errorOf(() => instantiatePackage(m, mutated, {output() {}})))?.message ?? null;
}
{
  const a = createBufferRuntime({maxResourceBytes: 64, maxResourceHandles: 2}), b = createBufferRuntime({maxResourceBytes: 64, maxResourceHandles: 2});
  const t = a.imports.khan_buffer_new(1n), u = b.imports.khan_buffer_new(1n);
  out.tokens = [typeof t, t > 0n, t < (1n << 63n), t !== u];
  out.foreignToken = (await errorOf(() => b.imports.khan_buffer_len(t + 4096n)))?.code;
  const z = a.imports.khan_buffer_new(0n);
  out.zeroLengthCountsAsHandle = (await errorOf(() => a.imports.khan_buffer_new(0n)))?.code;
  a.imports.khan_buffer_drop(z, 0);
  out.handleSnapshot = a.snapshot();
}
{
  const scheduler = createWorkerScheduler({platform: 'node'});
  const results = {};
  try {
    for (const [name, over] of [['main', {}], ['ownership', {}], ['bounds', {}], ['passthrough', {}], ['loop_cleanup', {max_resource_bytes: 1048576}]]) {
      let text = '';
      const r = await scheduler.submit({manifest: {...manifest, ...over}, bytes, name, args: name === 'passthrough' ? [1n] : [], output: t => { text += t; }}).result;
      results[name] = [r.status, r.error?.code ?? null, text, typeof r.value === 'bigint' ? String(r.value) : r.value ?? null];
    }
  } finally { await scheduler.dispose(); }
  out.worker = results;
}
process.stdout.write(JSON.stringify(out));
"#####;

#[test]
fn resource_wasm_pins_host_signatures_ceilings_token_ownership_failures_and_workers() {
    let dir = Scratch::new("buffer-wasm");
    let source = dir.path("resource.kh");
    let wasm = dir.path("resource.wasm");
    fs::write(
        &source,
        format!(
            "{}\n{RESOURCE_EXTRAS}",
            include_str!("../examples/buffers.kh")
        ),
    )
    .unwrap();
    let build = build_wasm(&source, &wasm, &[]);
    assert!(build.status.success(), "{build:?}");
    let got = node_json(
        BUFFER_JS,
        [
            wasm.as_os_str(),
            wasm.with_extension("web.json").as_os_str(),
        ],
    );
    // Separate resource-wasm-0 profile with explicit byte/handle ceilings.
    assert_eq!(
        got["abi"],
        json!(["resource-wasm-0", 16777216, 4096, 16777216])
    );
    // Exact host import signatures, read from the real binary's type/import sections.
    assert_eq!(
        got["imports"],
        json!({
            "env.khan_buffer_drop": "(i64,i32)->()",
            "env.khan_buffer_get": "(i64,i64)->(i64)",
            "env.khan_buffer_len": "(i64)->(i64)",
            "env.khan_buffer_move": "(i64)->(i64)",
            "env.khan_buffer_new": "(i64)->(i64)",
            "env.khan_buffer_set": "(i64,i64,i64)->()"
        })
    );
    assert_eq!(
        got["wrongHostSignature"], "Wasm host signature mismatch",
        "a module importing khan_buffer_len with another physical signature must be rejected"
    );
    // JS cannot call exports whose source inputs/outputs contain Buffer<i64>.
    assert_eq!(
        got["callable"],
        json!({
            "bounds": true, "fill": false, "length": false, "loop_cleanup": true, "main": true,
            "negative_length": true, "overflow_length": true, "ownership": true,
            "passthrough": false, "sum": false, "transfer": false, "trap_with_live": true
        })
    );
    assert_eq!(
        got["bufferCall"]["message"],
        "unknown or unsupported function result ABI"
    );
    assert_eq!(got["stateAfterRejectedCall"], "ready");
    assert_eq!(
        got["forged"]["message"],
        "invalid scalar/resource callable ABI"
    );
    assert_eq!(
        got["scalarAbi"]["message"],
        "invalid scalar/resource signature"
    );
    // Scalar entries reach internal resource functions; cleanup leaves nothing live.
    assert_eq!(got["main"], json!(["10\n4\n4\n", "42"]));
    assert_eq!(got["afterClean"], json!(["ready", 0, 0]));
    // Module table owns positive instance-specific BigInt tokens.
    assert_eq!(got["tokens"], json!(["bigint", true, true, true]));
    assert_eq!(got["foreignToken"], "R106");
    assert_eq!(got["zeroLengthCountsAsHandle"], "R105");
    assert_eq!(
        got["handleSnapshot"],
        json!({"state": "ready", "liveBytes": 8, "liveHandles": 1})
    );
    // Defined failures: R005 bounds, R105 lengths/ceilings; earlier output survives; trap poisons.
    assert_eq!(
        got["failures"],
        json!({
            "bounds": ["R005", "", "poisoned"],
            "negative_length": ["R105", "", "poisoned"],
            "overflow_length": ["R105", "", "poisoned"],
            "trap_with_live": ["R005", "7\n", "poisoned"]
        })
    );
    // Reduced ceiling rejects the 16 MiB allocation that the default admits after cleanup.
    assert_eq!(got["reducedBytes"], json!(["R105", ""]));
    assert_eq!(got["fullBytes"], "2097152\n");
    // Output-callback failure poisons the instance (R104); later calls stay refused.
    assert_eq!(
        got["outputFailure"],
        json!(["R104", "poisoned", "Wasm instance is poisoned"])
    );
    // The same fixture through real Node workers.
    assert_eq!(
        got["worker"],
        json!({
            "main": ["success", null, "10\n4\n4\n", null],
            "ownership": ["success", null, "", "42"],
            "bounds": ["failed", "R005", "", null],
            "passthrough": ["failed", null, "", null],
            "loop_cleanup": ["failed", "R105", "", null]
        })
    );
}

// ---------------------------------------------------------------------------
// BUFFER-009: native/source/reference agreement and runtime slot/generation facts
// ---------------------------------------------------------------------------

const SLOTS_C: &str = r#"
#include <stdint.h>
#include <stdio.h>
extern int64_t khan_buffer_new(int64_t);
extern int64_t khan_buffer_len(int64_t);
extern void khan_buffer_drop(int64_t,uint8_t);
int main(int argc, char **argv) {
  if (argc > 1) {
    int64_t a = khan_buffer_new(2097152);
    printf("%lld\n", (long long)khan_buffer_len(a));
    khan_buffer_drop(a, 0);
    int64_t b = khan_buffer_new(2097152);
    printf("%lld\n", (long long)khan_buffer_len(b));
    khan_buffer_drop(b, 0);
    fflush(stdout);
    khan_buffer_new(2097153);
    return 0;
  }
  static int64_t tok[4096], again[4096], gen[4096];
  static int seen[4096];
  int distinct = 0, positive = 1, nonzero_gen = 1;
  for (int i = 0; i < 4096; i++) {
    tok[i] = khan_buffer_new(0);
    int s = (int)(tok[i] & 4095);
    if (!seen[s]) { seen[s] = 1; distinct++; }
    gen[s] = tok[i] >> 12;
    if (tok[i] <= 0) positive = 0;
    if ((tok[i] >> 12) == 0) nonzero_gen = 0;
  }
  printf("distinct=%d positive=%d nonzero_gen=%d\n", distinct, positive, nonzero_gen);
  for (int i = 0; i < 4096; i++) khan_buffer_drop(tok[i], 0);
  int gap_free = 1, fresh = 1;
  for (int i = 0; i < 4096; i++) {
    again[i] = khan_buffer_new(0);
    int s = (int)(again[i] & 4095);
    if ((again[i] >> 12) != gen[s] + 1) gap_free = 0;
    if (again[i] == tok[s]) fresh = 0;
  }
  printf("gap_free=%d fresh=%d\n", gap_free, fresh);
  fflush(stdout);
  khan_buffer_new(0);
  return 0;
}
"#;

#[test]
fn buffer_example_agrees_across_reference_and_native_and_runtime_uses_all_slots_with_exact_quotas()
{
    let dir = Scratch::new("buffer-native");
    let example = root().join("examples/buffers.kh");
    let reference = khan([OsStr::new("run"), example.as_os_str()]);
    assert!(reference.status.success(), "{reference:?}");
    assert_eq!(reference.stdout, b"10\n4\n4\n");
    let exe = dir.path("buffers-native");
    let built = khan([
        OsStr::new("build"),
        example.as_os_str(),
        OsStr::new("--experimental-llvm"),
        OsStr::new("-o"),
        exe.as_os_str(),
    ]);
    assert!(built.status.success(), "{built:?}");
    let native = Command::new(&exe).output().unwrap();
    assert!(native.status.success(), "{native:?}");
    assert_eq!(
        native.stdout, reference.stdout,
        "native output differs from reference"
    );

    // Real runtime library + C caller: 4,096 slots, generations, 16 MiB payload.
    let lib = dir.path("libkhan_runtime.a");
    let rustc = Command::new("rustc")
        .arg(root().join("runtime/native.rs"))
        .args([
            "--crate-type=staticlib",
            "--edition=2024",
            "-C",
            "panic=abort",
            "-O",
            "-o",
        ])
        .arg(&lib)
        .output()
        .unwrap();
    assert!(rustc.status.success(), "{}", text(&rustc.stderr));
    fs::write(dir.path("slots.c"), SLOTS_C).unwrap();
    let probe = dir.path("slots");
    let clang = Command::new("clang")
        .args(["-O2", "-std=c11"])
        .arg(dir.path("slots.c"))
        .arg(&lib)
        .args(["-ldl", "-lpthread", "-lm", "-o"])
        .arg(&probe)
        .output()
        .unwrap();
    assert!(clang.status.success(), "{}", text(&clang.stderr));
    let slots = Command::new(&probe).output().unwrap();
    assert_eq!(
        text(&slots.stdout),
        "distinct=4096 positive=1 nonzero_gen=1\ngap_free=1 fresh=1\n",
        "all 4,096 slot indices must be issued; reuse increments the generation by exactly one"
    );
    assert!(!slots.status.success(), "the 4,097th live handle must fail");
    assert!(
        text(&slots.stderr).contains("R105"),
        "{}",
        text(&slots.stderr)
    );
    let payload = Command::new(&probe).arg("payload").output().unwrap();
    assert_eq!(
        text(&payload.stdout),
        "2097152\n2097152\n",
        "a full 16 MiB payload is allocatable again after cleanup"
    );
    assert!(!payload.status.success(), "one word past 16 MiB must fail");
    assert!(
        text(&payload.stderr).contains("R105"),
        "{}",
        text(&payload.stderr)
    );
}

// ---------------------------------------------------------------------------
// WASMCOPY-015: Copy-record Wasm basename budget and sidecar envelope
// ---------------------------------------------------------------------------

const COPY_RECORD_SOURCE: &str = "record Point {x i64,y i64} fn main() effects [trap host-io]{2 3 record.new Point field.get Point x println}\n";

/// Length in bytes of the custom `khan.abi` section payload (the ABI text).
fn embedded_abi_len(wasm: &[u8]) -> usize {
    fn leb(bytes: &[u8], at: &mut usize) -> usize {
        let (mut value, mut shift) = (0usize, 0);
        loop {
            let byte = bytes[*at];
            *at += 1;
            value |= ((byte & 127) as usize) << shift;
            shift += 7;
            if byte & 128 == 0 {
                return value;
            }
        }
    }
    let mut at = 8;
    while at < wasm.len() {
        let id = wasm[at];
        at += 1;
        let size = leb(wasm, &mut at);
        let end = at + size;
        if id == 0 {
            let mut inner = at;
            let name = leb(wasm, &mut inner);
            if &wasm[inner..inner + name] == b"khan.abi" {
                return end - (inner + name);
            }
        }
        at = end;
    }
    panic!("no khan.abi section");
}

#[test]
fn copy_record_wasm_basename_budget_charset_and_sidecar_envelope_fit_the_one_mebibyte_reserve() {
    let dir = Scratch::new("copy-name");
    let source = dir.path("record.kh");
    fs::write(&source, COPY_RECORD_SOURCE).unwrap();
    let profile = ["--language-profile", "data-types-experiment-0"];
    // 255-byte basename: accepted; the sidecar envelope stays within the 512 B reserve.
    let accepted_name = format!("{}.wasm1234", "a".repeat(246));
    assert_eq!(accepted_name.len(), 255);
    let accepted = dir.path(&accepted_name);
    let ok = build_wasm(&source, &accepted, &profile);
    assert!(ok.status.success(), "{ok:?}");
    let sidecar = fs::read(accepted.with_extension("web.json")).unwrap();
    let abi = embedded_abi_len(&fs::read(&accepted).unwrap());
    let envelope = sidecar.len() - abi;
    assert!(
        envelope <= 512,
        "sidecar envelope {envelope} B exceeds the 512 B reserved from 1 MiB"
    );
    assert_eq!(
        envelope,
        255 + 121,
        "envelope is the fixed text plus the basename"
    );
    let manifest: Value = serde_json::from_slice(&sidecar).unwrap();
    assert_eq!(manifest["module"]["path"], accepted_name.as_str());
    assert_eq!(manifest["max_memory_bytes"], 16777216);
    // 256 bytes: rejected with B003 and nothing installed.
    let long_name = format!("{}.wasm12345", "b".repeat(246));
    assert_eq!(long_name.len(), 256);
    let long = dir.path(&long_name);
    let refused = build_wasm(&source, &long, &profile);
    assert!(!refused.status.success());
    assert!(
        text(&refused.stderr)
            .contains("B003: Copy record Wasm artifact basename byte budget exceeded"),
        "{refused:?}"
    );
    assert!(!long.exists() && !long.with_extension("web.json").exists());
    // Path rule: ASCII letters, digits, underscore, dot, hyphen only.
    for bad in [
        "bad name.wasm",
        "caf\u{e9}.wasm",
        "semi;colon.wasm",
        "dollar$.wasm",
    ] {
        let out = dir.path(bad);
        let refused = build_wasm(&source, &out, &profile);
        assert!(!refused.status.success(), "{bad}");
        assert!(
            text(&refused.stderr).contains(
                "Wasm artifact basename allows only ASCII letters, digits, underscore, dot and hyphen"
            ),
            "{bad}: {refused:?}"
        );
        assert!(!out.exists() && !out.with_extension("web.json").exists());
    }
    for good in ["under_score-1.wasm", "dots.in.name.wasm"] {
        let out = dir.path(good);
        let ok = build_wasm(&source, &out, &profile);
        assert!(ok.status.success(), "{good}: {ok:?}");
    }
}

// ---------------------------------------------------------------------------
// WASMCOPY-016: frozen conformance corpora and the 20-case Copy-record corpus
// ---------------------------------------------------------------------------

fn corpus(name: &str) -> Value {
    serde_json::from_slice(&fs::read(root().join("conformance").join(name)).unwrap()).unwrap()
}
fn sha256_hex(path: &Path) -> String {
    let out = Command::new("sha256sum").arg(path).output().unwrap();
    assert!(out.status.success());
    text(&out.stdout)
        .split_whitespace()
        .next()
        .unwrap()
        .to_string()
}
fn diagnostic_codes(stderr: &str) -> Vec<String> {
    let mut codes = Vec::new();
    for token in stderr.split(|c: char| !c.is_ascii_alphanumeric()) {
        let letters = token.chars().take_while(char::is_ascii_uppercase).count();
        let digits = token.len() - letters;
        let numeric = token[letters..].bytes().all(|b| b.is_ascii_digit());
        let known = match &token[..letters] {
            "E" => digits == 4,
            "DT" | "EF" | "TX" | "NV" => digits == 3,
            "A" | "R" | "O" | "B" | "K" | "I" | "G" | "F" | "S" | "P" | "M" | "J" | "Q" | "C" => {
                digits == 3
            }
            _ => false,
        };
        if numeric && known && !codes.iter().any(|seen| seen == token) {
            codes.push(token.to_string());
        }
    }
    codes
}

const WASM_BRIDGE: &str = r#"
import {readFile} from 'node:fs/promises';
import {pathToFileURL} from 'node:url';
try {
  const {instantiatePackage} = await import(pathToFileURL(process.argv[1]).href);
  const manifest = JSON.parse(await readFile(process.argv[2], 'utf8'));
  const bytes = await readFile(process.argv[3]);
  const runtime = await instantiatePackage(manifest, bytes, {output: t => process.stdout.write(t)});
  runtime.call('main', []);
} catch (error) {
  process.stderr.write(String(error.code ?? 'HOST_ERROR') + ': ' + String(error.message) + '\n');
  process.exitCode = 1;
}
"#;

fn check_cell(case: &Value, environment: &str, observed: &Output, extra_stdout: Option<&str>) {
    let id = case["id"].as_str().unwrap();
    let expected = &case["environments"][environment]["expected"];
    let stdout = extra_stdout.map_or_else(|| text(&observed.stdout), str::to_string);
    let stderr = text(&observed.stderr);
    match expected["exit"].as_str().unwrap() {
        "zero" => assert!(
            observed.status.success(),
            "{id}/{environment}: {observed:?}"
        ),
        _ => assert!(
            !observed.status.success() && observed.status.code().is_some(),
            "{id}/{environment}: expected a diagnostic exit: {observed:?}"
        ),
    }
    assert_eq!(
        stdout,
        expected["stdout"].as_str().unwrap(),
        "{id}/{environment} stdout"
    );
    let wanted: Vec<String> = expected["diagnostic_codes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        diagnostic_codes(&stderr),
        wanted,
        "{id}/{environment} diagnostics: {stderr}"
    );
    if wanted.is_empty() {
        assert_eq!(stderr, "", "{id}/{environment} unexpected stderr");
    }
}

/// Run one shard (`part` of `parts`) of the runnable cells of `environment`.
fn run_copy_corpus(environment: &str, part: usize, parts: usize) {
    let dir = Scratch::new(&format!("copy-corpus-{environment}-{part}"));
    let corpus = corpus("copy-records-v2.json");
    let cases = corpus["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 20);
    let (mut runnable, mut executed) = (0, 0);
    for case in cases {
        let id = case["id"].as_str().unwrap();
        let cell = &case["environments"][environment];
        if cell["support"] == "not_applicable" {
            assert_eq!(case["category"], "copy-record-negative", "{id}");
            continue;
        }
        runnable += 1;
        if (runnable - 1) % parts != part {
            assert_eq!(cell["support"], "required", "{id}/{environment}");
            continue;
        }
        assert_eq!(cell["support"], "required", "{id}/{environment}");
        let source = dir.path(&format!("{id}.kh"));
        fs::write(&source, case["source"].as_str().unwrap()).unwrap();
        let profile = case["language_profile"].as_str().unwrap();
        let observed = match environment {
            "check" => khan([
                OsStr::new("check"),
                source.as_os_str(),
                OsStr::new("--language-profile"),
                OsStr::new(profile),
            ]),
            "reference" => khan([
                OsStr::new("run"),
                source.as_os_str(),
                OsStr::new("--language-profile"),
                OsStr::new(profile),
            ]),
            "native" => {
                let exe = dir.path(&format!("{id}.native"));
                let built = khan([
                    OsStr::new("build"),
                    source.as_os_str(),
                    OsStr::new("--experimental-llvm"),
                    OsStr::new("--language-profile"),
                    OsStr::new(profile),
                    OsStr::new("-o"),
                    exe.as_os_str(),
                ]);
                assert!(built.status.success(), "{id}/native build: {built:?}");
                assert_eq!(
                    text(&built.stdout),
                    format!("built {}\n", exe.display()),
                    "{id}"
                );
                Command::new(&exe).output().unwrap()
            }
            "wasm" => {
                let wasm = dir.path(&format!("{id}.wasm"));
                let built = build_wasm(&source, &wasm, &["--language-profile", profile]);
                assert!(built.status.success(), "{id}/wasm build: {built:?}");
                assert_eq!(
                    text(&built.stdout),
                    format!("built {}\n", wasm.display()),
                    "{id}"
                );
                node(
                    WASM_BRIDGE,
                    [
                        root().join("web/wasm-runtime.mjs").into_os_string(),
                        wasm.with_extension("web.json").into_os_string(),
                        wasm.into_os_string(),
                    ],
                )
            }
            _ => unreachable!(),
        };
        check_cell(case, environment, &observed, None);
        executed += 1;
    }
    // 13 positive/transition cases run in every runtime environment; all 20 are checked.
    assert_eq!(runnable, if environment == "check" { 20 } else { 13 });
    assert_eq!(
        executed,
        (runnable + parts - 1 - part) / parts,
        "shard coverage"
    );
}

#[test]
fn copy_record_corpus_check_cells_match_frozen_stdout_and_diagnostic_codes() {
    run_copy_corpus("check", 0, 1);
}
#[test]
fn copy_record_corpus_reference_cells_match_frozen_outputs() {
    run_copy_corpus("reference", 0, 1);
}
#[test]
fn copy_record_corpus_native_cells_match_frozen_outputs_first_half() {
    run_copy_corpus("native", 0, 2);
}
#[test]
fn copy_record_corpus_native_cells_match_frozen_outputs_second_half() {
    run_copy_corpus("native", 1, 2);
}
#[test]
fn copy_record_corpus_wasm_cells_match_frozen_outputs() {
    run_copy_corpus("wasm", 0, 1);
}

#[test]
fn conformance_corpora_keep_43_original_cases_and_one_changed_copy_record_case() {
    // The original 43-case corpus is frozen: exact count plus the SHA-256 the README pins.
    let original = corpus("fixtures.json");
    assert_eq!(original["cases"].as_array().unwrap().len(), 43);
    let digest = sha256_hex(&root().join("conformance/fixtures.json"));
    assert_eq!(
        digest,
        "c49e4ddf4b1d8a7e95c45b167758c0ba4892c6d1c2f833168461842cccc2d89a"
    );
    let readme = fs::read_to_string(root().join("conformance/README.md")).unwrap();
    assert!(
        readme.contains(&format!("Corpus SHA-256: `{digest}`")),
        "README must record the frozen corpus digest"
    );
    // The Copy-record corpus: 20 cases; v2 differs from v1 only in owned-record-field.
    let v1 = corpus("copy-records-v1.json");
    let v2 = corpus("copy-records-v2.json");
    let (c1, c2) = (
        v1["cases"].as_array().unwrap(),
        v2["cases"].as_array().unwrap(),
    );
    assert_eq!((c1.len(), c2.len()), (20, 20));
    let mut changed = Vec::new();
    for (a, b) in c1.iter().zip(c2) {
        assert_eq!(a["id"], b["id"]);
        if a["source"] != b["source"] || a["oracle"] != b["oracle"] {
            changed.push(a["id"].as_str().unwrap().to_string());
        }
    }
    assert_eq!(changed, ["owned-record-field"]);
    // Invalid sources have reject-only check cells; no runtime cell is simulated.
    let mut negative = 0;
    for case in c2 {
        if case["category"] != "copy-record-negative" {
            continue;
        }
        negative += 1;
        let environments = &case["environments"];
        assert_eq!(environments["check"]["support"], "required");
        assert_eq!(environments["check"]["expected"]["exit"], "nonzero");
        assert!(
            !environments["check"]["expected"]["diagnostic_codes"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        for runtime in ["reference", "native", "wasm"] {
            assert_eq!(
                environments[runtime]["support"], "not_applicable",
                "{}",
                case["id"]
            );
            assert_eq!(
                environments[runtime]["reason"],
                "Invalid source must be rejected at the compiler; it cannot produce a runnable artifact."
            );
            assert!(environments[runtime].get("expected").is_none());
        }
    }
    assert_eq!(negative, 7);
}

// ---------------------------------------------------------------------------
// WEBDOCTOR-018 / WEBDOCTOR-022
// ---------------------------------------------------------------------------

const DOCTOR_JS: &str = r#####"
import path from 'node:path'; import {pathToFileURL} from 'node:url';
const [root, fake] = process.argv.slice(1);
const timers = []; const realSet = globalThis.setTimeout;
globalThis.setTimeout = (fn, ms, ...rest) => { timers.push(ms); return realSet(fn, ms === 10000 || ms === 3000 ? 0 : ms, ...rest); };
const sent = [];
let reply = null;
globalThis.WebSocket = class {
  constructor(url) { this.url = url; this.handlers = {}; }
  addEventListener(type, callback) { (this.handlers[type] ??= []).push(callback); if (type === 'open') queueMicrotask(() => callback({})); }
  send(text) {
    const {id, method} = JSON.parse(text); sent.push(method);
    if (reply !== null) {
      const head = `{"id":${id},"error":{"message":"WD_SPEC_STOP"},"pad":"`, tail = '"}';
      const data = reply === 'huge' ? 'x'.repeat(1048577) : head + 'x'.repeat(reply - head.length - tail.length) + tail;
      queueMicrotask(() => this.handlers.message?.forEach(cb => cb({data})));
    }
  }
  close() {}
};
const {runDoctor} = await import(pathToFileURL(path.join(root, 'web/doctor.mjs')).href);
let failure;
try { await runDoctor({url: 'http://127.0.0.1:1/', browser: fake}); } catch (error) { failure = error.message; }
const count = ms => timers.filter(value => value === ms).length;
const first = {failure, sent: [...sent], browserDeadline: count(30000), cdpDeadline: count(10000)};
const budget = {};
for (const size of [1048576, 'huge']) {
  reply = size; let message;
  try { await runDoctor({url: 'http://127.0.0.1:1/', browser: fake}); } catch (error) { message = error.name + ': ' + error.message; }
  budget[size] = message;
}
reply = null;
const {probeBrowser} = await import(pathToFileURL(path.join(root, 'web/doctor-browser.mjs')).href);
const abortTimeouts = []; const realTimeout = AbortSignal.timeout.bind(AbortSignal);
AbortSignal.timeout = ms => { abortTimeouts.push(ms); return realTimeout(ms); };
globalThis.location = {href: 'http://127.0.0.1:1/'}; globalThis.document = {addEventListener() {}, removeEventListener() {}};
globalThis.self = globalThis; globalThis.top = globalThis; globalThis.isSecureContext = true;
globalThis.fetch = async () => { throw new Error('offline'); };
globalThis.Worker = class { postMessage() {} terminate() {} };
timers.length = 0;
const report = await probeBrowser({wasmUrl: 'http://127.0.0.1:1/p.wasm', workerUrl: 'http://127.0.0.1:1/w.mjs'});
const denied = await probeBrowser({wasmUrl: 'http://example.com/p.wasm', workerUrl: 'http://127.0.0.1:1/w.mjs'}).catch(error => error.message);
process.stdout.write(JSON.stringify({first, budget, abortTimeouts, workerDeadlines: timers.filter(ms => ms === 3000).length, worker: report.checks.worker, denied, exports: [typeof runDoctor, typeof probeBrowser, probeBrowser.length, runDoctor.length]}));
"#####;

/// Write an executable fake browser.
fn fake_browser(dir: &Scratch, name: &str, body: &str) -> PathBuf {
    let path = dir.path(name);
    exec_fixture::install_executable(&path, format!("#!/bin/sh\n{body}\n").as_bytes(), 0o755);
    path
}
fn doctor_reply(out: &Output) -> Value {
    serde_json::from_str(text(&out.stdout).lines().next().expect("doctor JSON line"))
        .unwrap_or_else(|e| panic!("doctor output is not JSON ({e}): {out:?}"))
}

#[test]
fn web_doctor_launcher_applies_documented_deadlines_and_one_mebibyte_budgets() {
    let dir = Scratch::new("doctor-limits");
    let devtools = fake_browser(
        &dir,
        "cdp.sh",
        "echo 'DevTools listening on ws://127.0.0.1:9/devtools/browser/spec-fake' >&2\nexec sleep 60",
    );
    let got = node_json(
        DOCTOR_JS,
        [root().into_os_string(), devtools.into_os_string()],
    );
    // Browser run 30 s and protocol requests 10 s (the first CDP call times out immediately under the spy).
    assert_eq!(
        got["first"],
        json!({
            "failure": "WD_CDP_TIMEOUT: Browser.getVersion",
            "sent": ["Browser.getVersion"],
            "browserDeadline": 1,
            "cdpDeadline": 1
        })
    );
    // Protocol message budget: exactly 1 MiB is accepted, one character more is WD_OUTPUT_LIMIT.
    assert_eq!(got["budget"]["1048576"], "Error: WD_SPEC_STOP");
    assert_eq!(
        got["budget"]["huge"],
        "Error: WD_OUTPUT_LIMIT: CDP message budget exceeded"
    );
    // Fetch and Worker operations: 3 s each.
    assert_eq!(got["abortTimeouts"], json!([3000]));
    assert_eq!(got["workerDeadlines"], 1);
    assert_eq!(
        got["worker"],
        json!({"status": "blocked", "code": "WD_WORKER_TIMEOUT", "detail": "Worker did not execute and reply within 3 seconds."})
    );
    assert_eq!(
        got["denied"],
        "WD_TARGET_DENIED: browser diagnostics require credential-free synthetic loopback HTTP fixtures"
    );
    // WEBDOCTOR-022: documented exports.
    assert_eq!(got["exports"], json!(["function", "function", 1, 1]));

    // Browser output budget through the real CLI: 1 MiB passes, 1 MiB + 1 byte is WD_OUTPUT_LIMIT.
    for (bytes, tail, code) in [
        (1_048_576, "exit 0", "WD_BROWSER_START"),
        (1_048_577, "exec sleep 60", "WD_OUTPUT_LIMIT"),
    ] {
        let browser = fake_browser(
            &dir,
            &format!("noisy-{bytes}.sh"),
            &format!("head -c {bytes} /dev/zero >&2\n{tail}"),
        );
        let out = khan([
            OsStr::new("web"),
            OsStr::new("doctor"),
            OsStr::new("--allow-loopback"),
            OsStr::new("--url"),
            OsStr::new("http://127.0.0.1:1/"),
            OsStr::new("--browser"),
            browser.as_os_str(),
        ]);
        let reply = doctor_reply(&out);
        assert_eq!(reply["schema"], "khan-web-doctor-v1");
        assert_eq!(reply["status"], "unmeasured");
        assert_eq!(reply["code"], code, "{bytes}: {out:?}");
        assert!(!out.status.success());
        assert!(
            text(&out.stderr).contains("WD_DIAGNOSTIC_FAILED"),
            "{out:?}"
        );
    }
}

#[test]
fn web_doctor_rust_command_embeds_both_javascript_modules_and_runs_without_the_source_tree() {
    let dir = Scratch::new("doctor-embed");
    let help = khan(["web", "doctor", "--help"]);
    assert!(help.status.success(), "{help:?}");
    assert!(text(&help.stdout).starts_with("khan web doctor --allow-loopback --url <http://127.0.0.1:port/> --browser <absolute-chromium-path>"));
    // Running from an empty directory proves doctor.mjs + doctor-browser.mjs come from the binary.
    let out = Command::new(env!("CARGO_BIN_EXE_khan"))
        .current_dir(&dir.0)
        .args([
            "web",
            "doctor",
            "--allow-loopback",
            "--url",
            "http://127.0.0.1:1/",
            "--browser",
            "/nonexistent/spec-browser",
        ])
        .output()
        .unwrap();
    let reply = doctor_reply(&out);
    assert_eq!(reply["code"], "WD_BROWSER_MISSING", "{out:?}");
    assert_eq!(reply["detail"], "WD_BROWSER_MISSING: ENOENT");
    // Argument validation is the launcher's, not Rust's: relative browser paths are refused.
    let relative = khan([
        "web",
        "doctor",
        "--allow-loopback",
        "--url",
        "http://127.0.0.1:1/",
        "--browser",
        "relative-browser",
    ]);
    assert_eq!(doctor_reply(&relative)["code"], "WD_ARGUMENT");
    // Anything but `doctor` is refused before Node starts.
    let wrong = khan(["web", "frobnicate"]);
    assert!(!wrong.status.success());
    assert!(
        text(&wrong.stderr).contains("WD_ARGUMENT: expected web doctor"),
        "{wrong:?}"
    );
}

// ---------------------------------------------------------------------------
// ADR-K026-003 / ADR-K026-011: support ledger vocabulary and qualified entries
// ---------------------------------------------------------------------------

#[test]
fn support_ledger_never_marks_an_environment_qualified_without_complete_identity() {
    let ledger: Value = serde_json::from_slice(
        &fs::read(root().join("evidence/web/environments-v1.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(ledger["kind"], "khan-private-browser-environment-matrix");
    assert_eq!(ledger["qualification"], "not-evaluated");
    assert_eq!(ledger["publication_authorized"], false);
    let profiles = ledger["profiles"].as_array().unwrap();
    assert_eq!(profiles.len(), 7);
    let mut states = std::collections::BTreeMap::<String, usize>::new();
    for profile in profiles {
        let id = profile["id"].as_str().unwrap();
        let status = profile["status"].as_str().unwrap();
        *states.entry(status.to_string()).or_default() += 1;
        // Support belongs to an environment profile (browser build + host), not to a brand.
        assert!(id.contains("common32") || id.contains("lexical"), "{id}");
        match status {
            // Untested profiles are explicit and carry the reason, never a result.
            "not-run" => {
                assert!(
                    profile["reason"].as_str().unwrap().starts_with("No "),
                    "{id}"
                );
                assert!(
                    profile.get("module_sha256").is_none()
                        && profile.get("observed_cases").is_none(),
                    "{id}"
                );
            }
            // Observed profiles remain experimental/unqualified and identify build, OS and limits.
            "experimental-unqualified" => {
                assert!(
                    profile["browser"]
                        .as_str()
                        .unwrap()
                        .starts_with("Google Chrome 155."),
                    "{id}"
                );
                assert_eq!(profile["host"], "Linux x86_64", "{id}");
                assert!(
                    !profile["limitations"].as_array().unwrap().is_empty(),
                    "{id}"
                );
                assert!(
                    profile["observed_cases"].as_u64().is_some_and(|n| n > 0)
                        || profile.get("actual").is_some(),
                    "{id} records no observation"
                );
            }
            // ADR-K026-AC03: a qualified entry must carry every identity field.
            "qualified" => {
                for field in ["browser", "host", "module_sha256", "observed_cases"] {
                    assert!(profile.get(field).is_some(), "{id} lacks {field}");
                }
                assert!(
                    profile.get("adapter").is_some() || profile["flags"].is_array(),
                    "{id}"
                );
            }
            other => panic!(
                "{id}: status {other} is outside unsupported/experimental/qualified or an explicit not-run"
            ),
        }
    }
    assert_eq!(
        states.get("qualified"),
        None,
        "no environment may be qualified yet"
    );
    assert_eq!(states.get("not-run"), Some(&3));
    assert_eq!(states.get("experimental-unqualified"), Some(&4));
    // Artifact identities of the CPU/lexical rows are 64-hex SHA-256 values.
    for profile in profiles.iter().filter(|p| p.get("module_sha256").is_some()) {
        let hash = profile["module_sha256"].as_str().unwrap();
        assert!(
            hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
            "{hash}"
        );
    }
    // The ADR names the same three states and reserves the word "tier".
    // The ADR lives in the private design repository: cross-check it only when a workspace provides it
    // (the parent directory of this checkout, or KHAN_WORKSPACE_ROOT).
    let workspace = std::env::var_os("KHAN_WORKSPACE_ROOT").map_or_else(repo, PathBuf::from);
    let adr_path = workspace.join(
        "docs/Khan_Plans_and_ADRs/adrs/ADR-K026-capability-driven-selection-portable-cpu-fallback-and-honest-support-tiers.md",
    );
    match fs::read_to_string(&adr_path) {
        Ok(adr) => {
            assert!(
                adr.contains("Support states are `unsupported`, `experimental` and `qualified`.")
            );
            assert!(adr.contains(
                "Support is a state of an environment profile, not asserted from a browser brand."
            ));
        }
        Err(_) => eprintln!(
            "ADR-K026 text not checked: {} is not present (private design repository not in this workspace)",
            adr_path.display()
        ),
    }
}

// ---------------------------------------------------------------------------
// COMMONVM-002 / COMMONVM-017: schema profile, limits, generated constants
// ---------------------------------------------------------------------------

fn vm() -> PathBuf {
    root().join("vm")
}
fn schema() -> Value {
    serde_json::from_slice(&fs::read(vm().join("schema/instructions.json")).unwrap()).unwrap()
}

const VM_LIMITS: [(&str, u64); 12] = [
    ("instructions", 4096),
    ("registers", 64),
    ("stack", 64),
    ("constants", 256),
    ("regions", 16),
    ("lanes", 4096),
    ("guest_words", 1_048_576),
    ("image_bytes", 131_072),
    ("verifier_work", 65_536),
    ("quantum", 65_536),
    ("dispatch_work", 16_777_216),
    ("session_work", 67_108_864),
];

#[test]
fn common_vm_profile_name_and_resource_limits_agree_across_doc_schema_and_generated_code() {
    let schema = schema();
    assert_eq!(schema["profile_name"], "common-vm-32-experiment-0");
    for (name, value) in VM_LIMITS {
        assert_eq!(schema["limits"][name], value, "schema limit {name}");
    }
    assert_eq!(schema["limits"].as_object().unwrap().len(), VM_LIMITS.len());
    // The specification table lists the same numbers.
    let doc = fs::read_to_string(root().join("docs/spec/common-vm.md")).unwrap();
    for (label, value) in [
        ("Instructions", 4096u64),
        ("Registers", 64),
        ("Stack entries", 64),
        ("Constants", 256),
        ("Regions", 16),
        ("Lanes", 4096),
        ("Workgroup size", 256),
        ("Aggregate guest words", 1_048_576),
        ("Image bytes", 131_072),
        ("Verifier work units", 65_536),
        ("Quantum", 65_536),
        ("Dispatch work units", 16_777_216),
        ("Cumulative session work units", 67_108_864),
    ] {
        let grouped = value
            .to_string()
            .as_bytes()
            .rchunks(3)
            .rev()
            .map(|c| std::str::from_utf8(c).unwrap())
            .collect::<Vec<_>>()
            .join(",");
        assert!(
            doc.contains(&format!("| {label} | {grouped} |")),
            "doc row {label}"
        );
    }
    // Generated Rust verifier constants and the browser GPU contract mirror the schema.
    let opcodes = fs::read_to_string(vm().join("generated/opcodes.rs")).unwrap();
    for (name, value) in VM_LIMITS.iter().filter(|(n, _)| *n != "stack") {
        let constant = format!("pub const MAX_{}:u32={value};", name.to_uppercase());
        assert!(opcodes.contains(&constant), "generated constant {constant}");
    }
    assert!(opcodes.contains("pub const MAX_STACK:u32=64;"));
    let gpu = fs::read_to_string(vm().join("generated/gpu-contract.mjs")).unwrap();
    for (name, value) in VM_LIMITS {
        assert!(
            gpu.contains(&format!("\"{name}\":{value}")),
            "GPU contract {name}"
        );
    }
    // The CPU runtime admits workgroup sizes only up to 256.
    let runtime = fs::read_to_string(vm().join("src/runtime.rs")).unwrap();
    assert!(
        runtime.contains("launch.workgroup_size > 0")
            && runtime.contains("launch.workgroup_size <= 256")
    );
}

// ---------------------------------------------------------------------------
// COMMONVM-017 (declaration limits through the real verifier in the Wasm host)
// ---------------------------------------------------------------------------

/// Build the private CPU module exactly as `vm/build_wasm.py` does, into `target`.
fn build_vm_wasm(target: &Path) -> PathBuf {
    let out = cargo()
        .current_dir(vm())
        .args([
            "rustc",
            "--manifest-path",
            "Cargo.toml",
            "--locked",
            "--offline",
            "--release",
            "--lib",
            "--no-default-features",
            "--features",
            "wasm-host",
            "--target",
            "wasm32-unknown-unknown",
            "--target-dir",
        ])
        .arg(target)
        .args([
            "--",
            "-C",
            "panic=abort",
            "-C",
            "link-arg=--max-memory=67108864",
            "-C",
            "link-arg=--stack-first",
            "-C",
            "link-arg=-zstack-size=1048576",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    target.join("wasm32-unknown-unknown/release/khan_common_vm.wasm")
}

const VM_LIMIT_JS: &str = r#####"
import fs from 'node:fs'; import path from 'node:path'; import {pathToFileURL} from 'node:url'; import {createHash} from 'node:crypto';
const [wasmPath, root] = process.argv.slice(1);
const imp = p => import(pathToFileURL(path.join(root, p)).href);
const {createSession} = await imp('vm/web/loader.mjs');
const {GPU_SCHEMA} = await imp('vm/generated/gpu-contract.mjs');
const schema = JSON.parse(fs.readFileSync(path.join(root, 'vm/schema/instructions.json'), 'utf8'));
const moduleBytes = new Uint8Array(fs.readFileSync(wasmPath));
const sha = b => createHash('sha256').update(b).digest();
const moduleSha256 = sha(moduleBytes).toString('hex');
const words = [schema.magic, schema.format_version, schema.profile_id];
const schemaDigest = new Uint32Array(Uint8Array.from(GPU_SCHEMA.schemaSha256.match(/../g), h => parseInt(h, 16)).buffer);
// Independent image assembler: 32 header words, then instructions, constants, registers, regions.
function image({instructions, constants = [], registers = [], regions = [], stack = 0, output = 0xffffffff}) {
  const h = new Uint32Array(32);
  h[0] = schema.magic; h[1] = schema.format_version; h[2] = schema.profile_id; h[3] = instructions.length * 4; h[4] = 0;
  h[5] = constants.length; h[6] = registers.length; h[7] = stack; h[8] = regions.length; h[9] = schema.limits.quantum;
  h[10] = 16; h[11] = 128; h[12] = 32; h[14] = output; h.set(schemaDigest, 24);
  const bytes = new Uint8Array(new Uint32Array([...h, ...instructions.flat(), ...constants.flat(), ...registers, ...regions.flat()]).buffer);
  bytes.fill(0, 64, 96); bytes.set(sha(bytes), 64);
  return {bytes, trusted: sha(bytes).toString('hex')};
}
const I32 = schema.type_tags.I32 ?? 2;
async function admit(spec, memory = {read_only: [], lane_partitioned: [], atomic: []}) {
  const {bytes, trusted} = image(spec);
  try {
    const session = await createSession({moduleBytes: moduleBytes.slice(), moduleSha256, bytecode: bytes, trustedBytecodeSha256: trusted,
      launch: {lanes: 1, workgroup_size: 1, workgroups: [1, 1, 1], quantum: 1, fuel: 1, generation: 1}, memory, initial: null});
    session.dispose(); return 'admitted';
  } catch (e) { return String(e.message); }
}
const HALT = [1, 0, 0, 0], NOP = [0, 0, 0, 0];
const res = {imports: WebAssembly.Module.imports(await WebAssembly.compile(moduleBytes)).length};
res.minimal = await admit({instructions: [HALT]});
for (const n of [4096, 4097]) res['instructions' + n] = await admit({instructions: [...Array(n - 1).fill(NOP), HALT]});
for (const n of [64, 65]) res['registers' + n] = await admit({instructions: [HALT], registers: Array(n).fill(I32)});
for (const n of [256, 257]) res['constants' + n] = await admit({instructions: [HALT], constants: Array.from({length: n}, (_, i) => [I32, i])});
for (const n of [16, 17]) res['regions' + n] = await admit({instructions: [HALT], regions: Array.from({length: n}, (_, i) => [1, 2, i, 1, 0, 0, 1, 0])}, {read_only: Array(n).fill(0), lane_partitioned: [], atomic: []});
const stackProgram = n => ({instructions: [[2, 0, 0, 0], ...Array(n).fill([4, 0, 0, 0]), ...Array(n).fill([5, 0, 0, 0]), HALT], constants: [[I32, 1]], registers: [I32], stack: 64});
for (const n of [64, 65]) res['stack' + n] = await admit(stackProgram(n));
res.stackDeclaration65 = await admit({...stackProgram(1), stack: 65});
process.stdout.write(JSON.stringify(res));
"#####;

#[test]
fn common_vm_wasm_host_admits_boundary_images_and_rejects_one_past_every_declaration_limit() {
    let dir = Scratch::new("vm-limits");
    let wasm = build_vm_wasm(&dir.path("target"));
    let got = node_json(
        VM_LIMIT_JS,
        [wasm.into_os_string(), root().into_os_string()],
    );
    let rejected = "declaration_limits: resource declaration limit";
    assert_eq!(
        got["imports"], 0,
        "the CPU Wasm host has no imports (no GPU/DOM/network)"
    );
    assert_eq!(got["minimal"], "admitted");
    for (name, ok, bad) in [
        ("instructions", 4096, 4097),
        ("registers", 64, 65),
        ("constants", 256, 257),
        ("regions", 16, 17),
    ] {
        assert_eq!(
            got[format!("{name}{ok}")],
            "admitted",
            "{name} at its maximum"
        );
        assert_eq!(
            got[format!("{name}{bad}")],
            rejected,
            "{name} one past its maximum"
        );
    }
    assert_eq!(got["stack64"], "admitted");
    assert_eq!(got["stack65"], "stack_overflow: reachable stack overflow");
    assert_eq!(got["stackDeclaration65"], rejected);
}

// ---------------------------------------------------------------------------
// COMMONVM-017 / COMMONVM-034 / COMMONVM-002: GPU VM host admission and quotas
// ---------------------------------------------------------------------------

const GPU_JS: &str = r#####"
import fs from 'node:fs'; import path from 'node:path'; import {pathToFileURL} from 'node:url'; import {createHash} from 'node:crypto';
const [corpus, root] = process.argv.slice(1);
const imp = p => import(pathToFileURL(path.join(root, p)).href);
const {loadGpuVmPackage, createGpuVmSession} = await imp('vm/web/gpu-host.mjs');
const {gpuVmPackageData} = await imp('vm/web/gpu-package.mjs');
const {GpuRuntime} = await imp('web/runtime.mjs');
const {createFakeGpu} = await imp('web/test/fake-gpu.mjs');
const manifest = JSON.parse(fs.readFileSync(path.join(corpus, 'gpu-corpus.json'), 'utf8'));
const entry = manifest.cases.find(c => c.name === 'ADD_I32');
const info = entry.packages[0];
const bytes = new Uint8Array(fs.readFileSync(path.join(corpus, info.artifact)));
const pkg = await loadGpuVmPackage(bytes, {sha256: info.sha256});
const data = gpuVmPackageData(pkg);
const stride = data.reflection.controlLaneWords;
const mappedHook = descriptor => {
  if (!descriptor.mappedAtCreation) return undefined;
  return {...descriptor, bytes: new Uint8Array(descriptor.size), state: 'mapped', destroyed: false,
    getMappedRange() { return new ArrayBuffer(descriptor.size); }, unmap() { this.state = 'unmapped'; }, destroy() { this.destroyed = true; this.state = 'destroyed'; },
    async mapAsync() { throw new Error('unexpected map'); }};
};
const BIG = {limits: {maxBufferSize: 1 << 30, maxStorageBufferBindingSize: 1 << 30}, bufferHook: mappedHook};
async function open(change = {}) {
  const fake = createFakeGpu(BIG);
  const runtime = await GpuRuntime.create({gpu: fake.gpu, vmPackage: pkg, budgetBytes: 1 << 30});
  const options = structuredClone(entry.options);
  Object.assign(options.launch, change.launch ?? {}); if (change.memory) Object.assign(options.memory, change.memory);
  const session = await createGpuVmSession({vmPackage: pkg, runtime, ...options});
  return {fake, runtime, session};
}
const codeOf = async work => { try { await work(); return 'ok'; } catch (e) { return e.code ?? String(e.message).slice(0, 80); } };
const res = {claimClass: manifest.claimClass};
res.lanes = {};
for (const lanes of [4096, 4097]) res.lanes[lanes] = await codeOf(() => open({launch: {lanes, workgroups: [lanes, 1, 1]}}));
res.quantum = {};
for (const quantum of [0, 65536, 65537]) res.quantum[quantum] = await codeOf(() => open({launch: {quantum}}));
res.words = {};
for (const words of [1048576, 1048577]) res.words[words] = await codeOf(() => open({memory: {read_only: new Array(words).fill(0)}}));
res.splitWords = await codeOf(() => open({memory: {read_only: new Array(524289).fill(0), atomic: new Array(524288).fill(0)}}));
const DISPATCH = data.limits.dispatchWork, SESSION = data.limits.sessionWork;
const L = 4096, QUANTUM = 65536;
const wide = {lanes: L, workgroups: [L, 1, 1], quantum: QUANTUM, fuel: QUANTUM};
// Host reservations named by the specification: slots*lanes, control upload/readback (x6), mutable readbacks,
// observation copy, checkpoint copy. No mutable or read-only guest words in this program.
const costOf = fuel => Math.min(fuel, QUANTUM) * L + L * stride * 6 + 1 + 3 * (L + 1) + (4 * L * stride + L) + (4 * L * stride + 15);
async function admitted(fuel) {
  const {session} = await open({launch: {...wide, fuel}});
  try { const p = session.run(); p.catch(() => {}); await p.catch(() => {}); return true; } catch (e) { if (e.code === 'VM_QUOTA') return false; throw e; }
}
let lo = 1, hi = QUANTUM;
while (lo < hi) { const mid = Math.ceil((lo + hi) / 2); if (await admitted(mid)) lo = mid; else hi = mid - 1; }
res.dispatch = {costAtThreshold: costOf(lo), costPastThreshold: costOf(lo + 1), ceiling: DISPATCH, acceptsAt: await admitted(lo), rejectsPast: !(await admitted(lo + 1))};
const work0 = L * 128 + data.imageWords.length * 2;
for (const kind of ['snapshot', 'observation']) {
  const {session, fake} = await open({launch: {...wide, fuel: 0}});
  let ok = 0, err = null;
  for (let i = 0; i < 200; i++) { try { session[kind](); ok++; } catch (e) { err = e.code; break; } }
  const unit = kind === 'snapshot' ? 4 * L * stride + 15 : 4 * L * stride + L;
  const inspected = session.inspect();
  res[kind] = {ok, err, predicted: Math.floor((SESSION - work0) / unit), state: inspected.state, revision: inspected.revision, fuel: inspected.fuel, submitted: fake.calls.some(c => c.name === 'submit')};
}
const raw = JSON.parse(new TextDecoder().decode(bytes));
const loadWith = async mutate => {
  const d = structuredClone(raw); mutate(d); const b = new TextEncoder().encode(JSON.stringify(d));
  try { await loadGpuVmPackage(b, {sha256: createHash('sha256').update(b).digest('hex')}); return 'loaded'; } catch (e) { return e.code ?? e.message; }
};
res.pkg = {};
for (const n of [4096, 4097]) res.pkg['instructions' + n] = await loadWith(d => { d.verified.instructions = Array(n).fill(d.verified.instructions[0]); d.pcFacts = Array(n).fill(d.pcFacts[0]); });
for (const n of [64, 65]) res.pkg['registers' + n] = await loadWith(d => { d.verified.register_types = Array(n).fill(2); });
for (const n of [256, 257]) res.pkg['constants' + n] = await loadWith(d => { d.verified.constants = Array(n).fill([2, 0]); });
for (const n of [16, 17]) res.pkg['regions' + n] = await loadWith(d => { d.verified.regions = Array(n).fill([1, 2, 0, 1, 0, 0, 1, 0]); });
for (const n of [131072, 131073]) res.pkg['image' + n] = await loadWith(d => { d.imageHex = '00'.repeat(n); d.verified.image_hex = d.imageHex; });
for (const q of [0, 65536, 65537]) res.pkg['quantum' + q] = await loadWith(d => { d.limits.quantum = q; });
res.pkg.dispatchWork = await loadWith(d => { d.limits.dispatchWork = 16777217; });
res.pkg.sessionWork = await loadWith(d => { d.limits.sessionWork = 67108865; });
res.pkg.lanes = await loadWith(d => { d.limits.lanes = 4097; });
res.pkg.guestWords = await loadWith(d => { d.limits.guestWords = 1048577; });
res.reflection = [data.reflection.entryPoint, data.reflection.workgroupSize, data.reflection.collectives, data.reflection.outputValidity];
process.stdout.write(JSON.stringify(res));
"#####;

#[test]
fn common_vm_gpu_host_enforces_package_dimensions_launch_bounds_and_cumulative_work_quota() {
    let dir = Scratch::new("vm-gpu");
    let corpus_dir = dir.path("gpu");
    let generated = cargo()
        .current_dir(vm())
        .args([
            "run",
            "-q",
            "--locked",
            "--offline",
            "--manifest-path",
            "Cargo.toml",
            "--no-default-features",
            "--example",
            "gpu_corpus",
            "--target-dir",
        ])
        .arg(dir.path("target"))
        .arg("--")
        .arg(&corpus_dir)
        .output()
        .unwrap();
    assert!(generated.status.success(), "{}", text(&generated.stderr));
    let got = node_json(
        GPU_JS,
        [corpus_dir.into_os_string(), root().into_os_string()],
    );

    // COMMONVM-002: translation output is explicitly not device evidence.
    assert_eq!(
        got["claimClass"],
        "production-cpu-independent-reference-oracle-not-device-evidence"
    );
    assert_eq!(
        got["reflection"],
        json!([
            "khan_vm",
            [1, 1, 1],
            false,
            "all-lanes-halted-no-fault-queue-and-error-scopes-complete"
        ])
    );

    // COMMONVM-017: launch and memory limits at and one past the boundary.
    assert_eq!(got["lanes"], json!({"4096": "ok", "4097": "VM_LAUNCH"}));
    assert_eq!(
        got["quantum"],
        json!({"0": "VM_LAUNCH", "65536": "ok", "65537": "VM_LAUNCH"})
    );
    assert_eq!(
        got["words"],
        json!({"1048576": "ok", "1048577": "VM_QUOTA"})
    );
    assert_eq!(
        got["splitWords"], "VM_QUOTA",
        "aggregate (not per-region) guest words are capped"
    );
    // Package dimensions: maximum loads, one past is VM_PACKAGE; image bytes pass the size check at 131,072.
    assert_eq!(
        got["pkg"],
        json!({
            "instructions4096": "loaded", "instructions4097": "VM_PACKAGE",
            "registers64": "loaded", "registers65": "VM_PACKAGE",
            "constants256": "loaded", "constants257": "VM_PACKAGE",
            "regions16": "loaded", "regions17": "VM_PACKAGE",
            "image131072": "VM_IDENTITY", "image131073": "VM_PACKAGE",
            "quantum0": "VM_QUOTA", "quantum65536": "loaded", "quantum65537": "VM_QUOTA",
            "dispatchWork": "VM_QUOTA", "sessionWork": "VM_QUOTA", "lanes": "VM_QUOTA", "guestWords": "VM_QUOTA"
        })
    );

    // COMMONVM-034: the dispatch quota is 16,777,216 work units, reserved before any submission.
    let dispatch = &got["dispatch"];
    assert_eq!(dispatch["ceiling"], 16_777_216);
    assert_eq!(dispatch["acceptsAt"], true);
    assert_eq!(dispatch["rejectsPast"], true);
    assert!(
        dispatch["costAtThreshold"].as_u64().unwrap() <= 16_777_216,
        "{dispatch}"
    );
    assert!(
        dispatch["costPastThreshold"].as_u64().unwrap() > 16_777_216,
        "{dispatch}"
    );
    // snapshot()/observation() charge cumulative work (67,108,864) even with zero fuel and no dispatch.
    for kind in ["snapshot", "observation"] {
        let row = &got[kind];
        assert_eq!(row["err"], "VM_QUOTA", "{kind}: {row}");
        assert_eq!(
            row["ok"], row["predicted"],
            "{kind}: copies are charged before the quota stops them"
        );
        assert!(row["ok"].as_u64().unwrap() >= 1);
        assert_eq!(row["state"], "Ready", "{kind}");
        assert_eq!(row["revision"], 0, "{kind}");
        assert_eq!(row["fuel"], 0, "{kind}");
        assert_eq!(
            row["submitted"], false,
            "{kind}: nothing may reach the device"
        );
    }
}

// ---------------------------------------------------------------------------
// COMMONVMWASM-012 / -014 / -017: loader inspection and byte/word ceilings
// ---------------------------------------------------------------------------

const VM_CONTRACT_JS: &str = r#####"
import path from 'node:path'; import {pathToFileURL} from 'node:url'; import {createHash} from 'node:crypto';
const root = process.argv[1];
const imp = p => import(pathToFileURL(path.join(root, p)).href);
const {LIMITS, ABI, capture, inspectModule} = await imp('vm/web/contract.mjs');
const {createSession} = await imp('vm/web/loader.mjs');
const leb = n => { const o = []; do { let b = n & 127; n >>>= 7; if (n) b |= 128; o.push(b); } while (n); return o; };
const str = s => [...leb(s.length), ...new TextEncoder().encode(s)];
const sec = (id, payload) => [id, ...leb(payload.length), ...payload];
const arity = {cm_version: [0, 1], cm_begin: [1, 1], cm_write: [2, 1], cm_commit: [0, 1], cm_command: [3, 1], cm_result_len: [0, 1], cm_result_byte: [1, 1], cm_dispose: [0, 0]};
const names = Object.keys(arity);
const goodTypes = () => names.map(n => [0x60, arity[n][0], ...Array(arity[n][0]).fill(0x7f), arity[n][1], ...Array(arity[n][1]).fill(0x7f)]);
function build({types, memory = [1, 1, 1, 1024], extra = [], imports = false, exportsList}) {
  const typeBytes = types ?? goodTypes();
  const memSection = sec(5, [memory[0], ...memory.slice(1).flatMap((v, i) => i < 1 ? [v] : leb(v))]);
  const exps = exportsList ?? [['memory', 2, 0], ...names.map((n, i) => [n, 0, i])];
  const bodies = names.map(n => arity[n][1] ? [4, 0, 0x41, 0, 0x0b] : [2, 0, 0x0b]);
  return new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0,
    ...sec(1, [typeBytes.length, ...typeBytes.flat()]),
    ...(imports ? sec(2, [1, ...str('env'), ...str('f'), 0, 0]) : sec(2, [0])),
    ...sec(3, [names.length, ...names.map((_, i) => i)]),
    ...memSection,
    ...sec(7, [exps.length, ...exps.flatMap(([n, k, i]) => [...str(n), k, i])]),
    ...extra,
    ...sec(10, [names.length, ...bodies.flat()])]);
}
const msg = f => { try { return `ok:${[...f()].length}`; } catch (e) { return e.message; } };
const res = {limits: LIMITS, abi: ABI};
const good = build({});
res.base = msg(() => inspectModule(good));
await WebAssembly.compile(good); // positive control is an engine-valid module
res.start = msg(() => inspectModule(build({extra: sec(8, [0])})));
res.twoMemories = msg(() => inspectModule(build({memory: [2, 1, 1, 1024, 1, 1, 1024]})));
res.sharedMemory = msg(() => inspectModule(build({memory: [1, 3, 1, 1024]})));
res.unboundedMemory = msg(() => inspectModule(build({memory: [1, 0, 1]})));
res.max1023 = msg(() => inspectModule(build({memory: [1, 1, 1, 1023]})));
res.max1025 = msg(() => inspectModule(build({memory: [1, 1, 1, 1025]})));
res.initial0 = msg(() => inspectModule(build({memory: [1, 1, 0, 1024]})));
res.initial1025 = msg(() => inspectModule(build({memory: [1, 1, 1025, 1024]})));
res.imports = msg(() => inspectModule(build({imports: true})));
{
  const wrong = goodTypes(); wrong[0] = [0x60, 1, 0x7f, 1, 0x7f]; // cm_version(i32)->i32
  res.wrongArity = msg(() => inspectModule(build({types: wrong})));
  const wide = goodTypes(); wide[1] = [0x60, 1, 0x7e, 1, 0x7f]; // cm_begin(i64)->i32
  res.wrongType = msg(() => inspectModule(build({types: wide})));
}
res.unknownExport = msg(() => inspectModule(build({exportsList: [['memory', 2, 0], ...names.map((n, i) => [n, 0, i]), ['extra', 0, 0]]})));
res.missingExport = msg(() => inspectModule(build({exportsList: [['memory', 2, 0], ...names.slice(1).map((n, i) => [n, 0, i + 1])]})));
// Loader order: structural rejections happen before the engine compiles or instantiates anything.
const realCompile = WebAssembly.compile, realInstantiate = WebAssembly.instantiate; let compiles = 0, instantiates = 0;
WebAssembly.compile = (...a) => { compiles++; return realCompile.apply(WebAssembly, a); };
WebAssembly.instantiate = (...a) => { instantiates++; return realInstantiate.apply(WebAssembly, a); };
const sha = b => createHash('sha256').update(b).digest('hex');
const opts = (moduleBytes, extra = {}) => ({moduleBytes, moduleSha256: sha(moduleBytes), bytecode: new Uint8Array(8), trustedBytecodeSha256: 'a'.repeat(64),
  launch: {lanes: 1, workgroup_size: 1, workgroups: [1, 1, 1], quantum: 1, fuel: 1, generation: 1}, memory: {read_only: [], lane_partitioned: [], atomic: []}, initial: null, ...extra});
res.loaderOrder = {};
{
  const wrong = goodTypes(); wrong[0] = [0x60, 1, 0x7f, 1, 0x7f];
  for (const [label, bytes] of [['start', build({extra: sec(8, [0])})], ['shared', build({memory: [1, 3, 1, 1024]})],
    ['twoMemories', build({memory: [2, 1, 1, 1024, 1, 1, 1024]})], ['signature', build({types: wrong})]]) {
    compiles = instantiates = 0;
    let message; try { await createSession(opts(bytes)); } catch (e) { message = e.message; }
    res.loaderOrder[label] = [message, compiles, instantiates];
  }
}
// Byte ceilings.
const attempt = f => { try { f(); return 'accepted'; } catch (e) { return `${e.constructor.name}: ${e.message}`; } };
res.byteCeilings = {
  module: [attempt(() => capture(opts(new Uint8Array(16777216)))), attempt(() => capture(opts(new Uint8Array(16777217))))],
  image: [attempt(() => capture({...opts(good), bytecode: new Uint8Array(131072)})), attempt(() => capture({...opts(good), bytecode: new Uint8Array(131073)}))],
};
{
  const full = capture({...opts(good), bytecode: new Uint8Array(131072), launch: {lanes: 64, workgroup_size: 1, workgroups: [64, 1, 1], quantum: 1, fuel: 1, generation: 1},
    memory: {read_only: new Array(8192).fill(1), lane_partitioned: new Array(8192).fill(2), atomic: []}, initial: Array.from({length: 64}, () => new Array(64).fill(3))});
  res.maxTransfer = [full.transfer.length, 88 + 131072 + 4 * (16384 + 64 * 64), full.transfer.length <= LIMITS.transferBytes];
}
const mem = (a, b, c) => ({read_only: new Array(a).fill(0), lane_partitioned: new Array(b).fill(0), atomic: new Array(c).fill(0)});
res.guestWords = {
  exact: attempt(() => capture({...opts(good), memory: mem(16384, 0, 0)})),
  split: attempt(() => capture({...opts(good), memory: mem(8192, 4096, 4096)})),
  over: attempt(() => capture({...opts(good), memory: mem(8192, 4096, 4097)})),
  single: attempt(() => capture({...opts(good), memory: mem(16385, 0, 0)})),
};
res.lanes = [attempt(() => capture({...opts(good), launch: {lanes: 64, workgroup_size: 1, workgroups: [64, 1, 1], quantum: 1, fuel: 1, generation: 1}})),
  attempt(() => capture({...opts(good), launch: {lanes: 65, workgroup_size: 1, workgroups: [65, 1, 1], quantum: 1, fuel: 1, generation: 1}}))];
res.registerRow = [attempt(() => capture({...opts(good), initial: [new Array(64).fill(0)]})), attempt(() => capture({...opts(good), initial: [new Array(65).fill(0)]}))];
// Observation ceiling through the real loader with a scripted engine instance.
async function observation(size) {
  const json = new TextEncoder().encode(`{"observation":"${'x'.repeat(size - 18)}"}`);
  if (json.length !== size) throw new Error('bad observation fixture');
  const exports = {cm_version: () => 1, cm_begin: () => 0, cm_write: () => 0, cm_commit: () => 0, cm_result_len: () => size, cm_result_byte: i => json[i] ?? 120, cm_dispose() {}, cm_command: () => 0};
  WebAssembly.instantiate = async () => ({exports});
  try { const s = await createSession(opts(good)); s.dispose(); return 'accepted'; } catch (e) { return e.message; }
}
res.observation = [await observation(1048576), await observation(1048577)];
process.stdout.write(JSON.stringify(res));
"#####;

#[test]
fn common_vm_wasm_loader_rejects_structural_violations_and_enforces_exact_byte_and_word_ceilings() {
    let got = node_json(VM_CONTRACT_JS, [root().into_os_string()]);
    assert_eq!(
        got["limits"],
        json!({
            "moduleBytes": 16_777_216, "imageBytes": 131_072, "transferBytes": 1_048_576,
            "outputBytes": 1_048_576, "lanes": 64, "guestWords": 16_384, "memoryPages": 1024,
            "queue": 8, "deadlineMs": 30_000
        })
    );
    assert_eq!(got["abi"], "common32-wasm-v1");
    // COMMONVMWASM-012: positive control, then each structural violation.
    assert_eq!(got["base"], "ok:9");
    assert_eq!(got["start"], "module start forbidden");
    for key in ["twoMemories", "sharedMemory", "unboundedMemory"] {
        assert_eq!(got[key], "one bounded nonshared memory required", "{key}");
    }
    for key in ["max1023", "max1025", "initial0", "initial1025"] {
        assert_eq!(got[key], "linear memory ceiling", "{key}");
    }
    assert_eq!(got["imports"], "module imports forbidden");
    assert_eq!(got["wrongArity"], "unexpected export/signature: cm_version");
    assert_eq!(got["wrongType"], "unexpected export/signature: cm_begin");
    assert_eq!(got["unknownExport"], "unexpected export/signature: extra");
    assert_eq!(got["missingExport"], "missing export: cm_version");
    assert_eq!(
        got["loaderOrder"],
        json!({
            "start": ["module start forbidden", 0, 0],
            "shared": ["one bounded nonshared memory required", 0, 0],
            "twoMemories": ["one bounded nonshared memory required", 0, 0],
            "signature": ["unexpected export/signature: cm_version", 0, 0]
        }),
        "rejection must precede WebAssembly.compile and instantiate"
    );
    // COMMONVMWASM-014: byte ceilings.
    assert_eq!(
        got["byteCeilings"]["module"],
        json!(["accepted", "RangeError: module: byte ceiling"])
    );
    assert_eq!(
        got["byteCeilings"]["image"],
        json!(["accepted", "RangeError: bytecode: byte ceiling"])
    );
    assert_eq!(got["maxTransfer"], json!([213_080, 213_080, true]));
    assert_eq!(got["observation"], json!(["accepted", "output ceiling"]));
    // COMMONVMWASM-017: aggregate guest memory 16,384 words, 64 lanes, 64-word rows.
    assert_eq!(
        got["guestWords"],
        json!({
            "exact": "accepted",
            "split": "accepted",
            "over": "RangeError: aggregate guest memory",
            "single": "RangeError: read_only: length ceiling"
        })
    );
    assert_eq!(
        got["lanes"],
        json!(["accepted", "RangeError: launch bounds"])
    );
    assert_eq!(
        got["registerRow"],
        json!(["accepted", "RangeError: register row: length ceiling"])
    );
}

// ---------------------------------------------------------------------------
// COMMONVMWASM-020: Worker error messages are cut at 1,024 characters
// ---------------------------------------------------------------------------

const VM_WORKER_JS: &str = r#####"
import path from 'node:path'; import {pathToFileURL} from 'node:url'; import {Worker} from 'node:worker_threads';
const root = process.argv[1];
const workerUrl = pathToFileURL(path.join(root, 'vm/web/worker.mjs')).href;
// The unmodified Worker entry runs against a loader stub whose session creation throws a message of a chosen length.
const boot = `
const {registerHooks} = require('node:module');
registerHooks({resolve(specifier, context, next) {
  if (specifier === './loader.mjs') return {url: 'data:text/javascript,export async function createSession(options){throw new Error("a".repeat(options.n))}', format: 'module', shortCircuit: true};
  return next(specifier, context);
}});
import(${JSON.stringify(workerUrl)}).catch(error => { console.error(error); process.exit(3); });
`;
const lengths = {};
for (const n of [10, 1024, 1025, 5000]) {
  const worker = new Worker(boot, {eval: true, execArgv: []});
  const reply = await new Promise((resolve, reject) => {
    worker.once('message', resolve); worker.once('error', reject);
    worker.postMessage({abi: 'common32-wasm-v1', op: 'init', id: 1, generation: 1, options: {n}});
  });
  lengths[n] = [reply.error.length, reply.error === 'a'.repeat(Math.min(n, 1024)), reply.generation, reply.id];
  await worker.terminate();
}
process.stdout.write(JSON.stringify(lengths));
"#####;

#[test]
fn common_vm_wasm_worker_truncates_error_messages_at_1024_characters() {
    let got = node_json(VM_WORKER_JS, [root().into_os_string()]);
    assert_eq!(
        got,
        json!({
            "10": [10, true, 1, 1],
            "1024": [1024, true, 1, 1],
            "1025": [1024, true, 1, 1],
            "5000": [1024, true, 1, 1]
        })
    );
}

// ---------------------------------------------------------------------------
// COMMONVMWASM-004 / -006 / -008: build script arguments, Makefile recipe, unsafe policy
// ---------------------------------------------------------------------------

#[test]
fn common_vm_wasm_build_script_runs_the_documented_cargo_command_without_overrides() {
    let script = r#"
import importlib.util, json, pathlib, sys
path = pathlib.Path(sys.argv[1]).resolve()
spec = importlib.util.spec_from_file_location('build_wasm', path)
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
captured = {}
class Stop(Exception): pass
def fake_run(command, **kwargs):
    captured['command'] = [str(part) for part in command]
    captured['keywords'] = sorted(kwargs)
    captured['cwd'] = str(kwargs.get('cwd'))
    raise Stop
module.subprocess.run = fake_run
try:
    module.main()
except Stop:
    pass
root = str(module.ROOT)
print(json.dumps({'command': [part.replace(root, '<vm>') for part in captured['command']],
                  'keywords': captured['keywords'], 'cwd': captured['cwd'].replace(root, '<vm>'),
                  'artifact': str(module.ARTIFACT).replace(root, '<vm>')}))
"#;
    let out = Command::new("python3")
        .args(["-c", script])
        .arg(vm().join("build_wasm.py"))
        .output()
        .expect("python3 must be on PATH");
    assert!(out.status.success(), "{}", text(&out.stderr));
    let got: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        got["command"],
        json!([
            "cargo",
            "rustc",
            "--manifest-path",
            "<vm>/Cargo.toml",
            "--locked",
            "--offline",
            "--release",
            "--lib",
            "--no-default-features",
            "--features",
            "wasm-host",
            "--target",
            "wasm32-unknown-unknown",
            "--target-dir",
            "<vm>/target",
            "--",
            "-C",
            "panic=abort",
            "-C",
            "link-arg=--max-memory=67108864",
            "-C",
            "link-arg=--stack-first",
            "-C",
            "link-arg=-zstack-size=1048576"
        ])
    );
    // No environment override, no toolchain selector; the script installs no .cargo or toolchain file.
    assert_eq!(got["keywords"], json!(["check", "cwd", "timeout"]));
    assert_eq!(got["cwd"], "<vm>");
    assert_eq!(
        got["artifact"],
        "<vm>/target/wasm32-unknown-unknown/release/khan_common_vm.wasm"
    );
    for forbidden in [".cargo", "rust-toolchain", "rust-toolchain.toml"] {
        assert!(
            !vm().join(forbidden).exists(),
            "vm/{forbidden} must not exist"
        );
    }
    let source = fs::read_to_string(vm().join("build_wasm.py")).unwrap();
    assert!(
        !source.contains("RUSTFLAGS")
            && !source.contains("RUSTUP_TOOLCHAIN")
            && !source.contains("rust-toolchain")
    );
}

#[test]
fn make_vm_wasm_builds_runs_the_corpus_node_tests_and_strict_wasm_target_clippy() {
    let makefile = fs::read_to_string(root().join("Makefile")).unwrap();
    let start = makefile.find("\nvm-wasm:\n").expect("vm-wasm target");
    let recipe: Vec<&str> = makefile[start + "\nvm-wasm:\n".len()..]
        .lines()
        .take_while(|line| line.starts_with('\t'))
        .map(|line| line.trim_start_matches('\t'))
        .collect();
    assert_eq!(
        recipe,
        [
            "python3 vm/build_wasm.py",
            "cargo run --locked --offline --manifest-path vm/Cargo.toml --no-default-features --example wasm_corpus -- vm/target/wasm-corpus.json",
            "node --test vm/web/test-wasm.mjs",
            "cargo clippy --locked --offline --manifest-path vm/Cargo.toml --no-default-features --features wasm-host --target wasm32-unknown-unknown --lib -- -D warnings",
        ]
    );
}

#[test]
fn common_vm_wasm_unsafe_policy_confines_export_attributes_to_the_wasm_module() {
    let lib = fs::read_to_string(vm().join("src/lib.rs")).unwrap();
    assert!(lib.contains(
        "#![cfg_attr(\n    not(all(feature = \"wasm-host\", target_arch = \"wasm32\")),\n    forbid(unsafe_code)\n)]"
    ), "native builds keep forbid(unsafe_code)");
    assert!(lib.contains(
        "#![cfg_attr(all(feature = \"wasm-host\", target_arch = \"wasm32\"), deny(unsafe_code))]"
    ));
    assert!(lib.contains(
        "#[cfg(all(feature = \"wasm-host\", target_arch = \"wasm32\"))]\n#[allow(unsafe_code)]\nmod wasm;"
    ), "only the Wasm export module allows the unsafe-attribute lint");
    assert!(lib.contains(
        "#[cfg(all(feature = \"source\", feature = \"wasm-host\", target_arch = \"wasm32\"))]\ncompile_error!(\"common32-wasm-v1 must not contain the source compiler\");"
    ));
    // No other module opts out of the policy, and the Wasm module has no unsafe blocks or raw memory access.
    for entry in fs::read_dir(vm().join("src")).unwrap() {
        let path = entry.unwrap().path();
        let source = fs::read_to_string(&path).unwrap();
        let name = path.file_name().unwrap().to_str().unwrap().to_string();
        if name != "lib.rs" && name != "wasm.rs" {
            assert!(!source.contains("unsafe"), "{name} must not use unsafe");
        }
    }
    let wasm = fs::read_to_string(vm().join("src/wasm.rs")).unwrap();
    for line in wasm.lines().filter(|l| l.contains("unsafe")) {
        assert_eq!(
            line.trim(),
            "#[unsafe(no_mangle)]",
            "only export attributes may mention unsafe"
        );
    }
    assert_eq!(
        wasm.matches("#[unsafe(no_mangle)]").count(),
        8,
        "one attribute per exported function"
    );
    for needle in [
        "*const",
        "*mut",
        "from_raw_parts",
        "ptr::",
        "transmute",
        "get_unchecked",
    ] {
        assert!(!wasm.contains(needle), "wasm.rs must not contain {needle}");
    }
}
