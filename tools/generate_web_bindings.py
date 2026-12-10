#!/usr/bin/env python3
"""Generate the typed JavaScript/TypeScript binding of a scalar Khan web package (P009-T03, ADR-K020).

Input : a `khan-web-package` manifest (schema 1, abi `scalar-wasm-0`, produced by `khan build`),
        `khan/web/bindings/abi-schema.json` and `khan/web/bindings/error-table.json`.
Output: <name>.mjs / <name>.d.mts (public API), <name>.unsafe.mjs / <name>.unsafe.d.mts (raw memory and
        exports), <name>.internal.mjs (registry shared by the two, not exported by package.json) and package.json.

The binding covers the scalar ABI only: i32, i64 (BigInt), bool, f32 and f64 parameters and results. Strings,
resources, handles and records are not generated here and are rejected rather than approximated.
"""
import argparse
import hashlib
import json
import re
import sys
from pathlib import Path

WEB = Path(__file__).resolve().parent.parent / "web"
DEFAULT_SCHEMA = WEB / "bindings" / "abi-schema.json"
DEFAULT_ERRORS = WEB / "bindings" / "error-table.json"
NAME = re.compile(r"^[a-z][a-z0-9-]{0,63}$")
IDENT = re.compile(r"^[A-Za-z_$][A-Za-z0-9_$]*$")
JS_RESERVED = {
    "break", "case", "catch", "class", "const", "continue", "debugger", "default", "delete", "do", "else", "enum",
    "export", "extends", "false", "finally", "for", "function", "if", "import", "in", "instanceof", "new", "null",
    "return", "super", "switch", "this", "throw", "true", "try", "typeof", "var", "void", "while", "with", "yield",
}
HEX64 = re.compile(r"^[a-f0-9]{64}$")


class BindingError(Exception):
    """The manifest, schema or error table cannot be turned into a binding."""


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=True)


def need(condition, message):
    if not condition:
        raise BindingError(message)


def exact_keys(value, keys, what):
    need(isinstance(value, dict), f"{what} must be an object")
    need(set(value) == set(keys), f"{what} keys must be exactly {sorted(keys)}, found {sorted(value)}")


def load_json(path):
    raw = Path(path).read_bytes()
    return json.loads(raw), raw


def validate_schema(schema):
    exact_keys(schema, ["schema_version", "kind", "binding_abi_version", "note", "package", "types", "config", "module_members", "states", "unsafe"], "binding schema")
    need(schema["schema_version"] == 1 and schema["kind"] == "khan-web-binding-schema", "unknown binding schema version")
    package = schema["package"]
    exact_keys(package, ["schema_version", "kind", "abi_version", "feature_sets", "experimental", "max_memory_bytes", "export_pattern", "function_name_pattern", "max_functions"], "binding schema package")
    for name, spec in schema["types"].items():
        need(spec.get("check") in {"integer", "bigint", "boolean", "f32", "f64"}, f"type {name} has an unknown check")
        need(spec.get("typescript") in {"number", "bigint", "boolean"}, f"type {name} has an unknown TypeScript type")
    need(set(schema["types"]) == {"i32", "i64", "bool", "f32", "f64"}, "binding schema must define exactly the scalar types")
    need(schema["states"] == ["ready", "executing", "poisoned", "disposed"], "unsupported module state set")
    need(isinstance(schema["unsafe"], dict) and schema["unsafe"].get("subpath") == "./unsafe", "unsafe subpath must be ./unsafe")


def validate_errors(table):
    need(isinstance(table, dict) and table.get("kind") == "khan-web-error-table" and table.get("schema_version") == 1, "unknown error table")
    kinds = table["kinds"]
    need(kinds == sorted(set(kinds)), "error kinds must be sorted and unique")
    seen = set()
    for row in table["errors"]:
        exact_keys(row, ["code", "diagnostic", "kind", "message", "origin", "recoverable", "partial_effects"], "error row")
        need(isinstance(row["code"], int) and not isinstance(row["code"], bool) and 0 < row["code"] < 2**32, "error code must be a u32")
        need(row["code"] not in seen, f"duplicate error code {row['code']}")
        seen.add(row["code"])
        need(row["kind"] in kinds, f"error {row['code']} has an unlisted kind")
        need(row["origin"] in {"abi", "wasm", "binding"} and (row["origin"] == "binding") == (row["code"] >= 4096), "abi/wasm codes are below 4096, binding codes from 4096")
        need(isinstance(row["recoverable"], bool) and isinstance(row["partial_effects"], bool) and isinstance(row["message"], str) and row["message"], "error flags/message malformed")
        need(row["diagnostic"] is None or isinstance(row["diagnostic"], str), "diagnostic must be a string or null")
    for code in (4096, 4097, 4098, 4099, 4100, 4101, 4102, 4103):
        need(code in seen, f"error table lacks binding code {code}")
    return table


def validate_manifest(manifest, schema):
    package = schema["package"]
    exact_keys(manifest, ["schema_version", "kind", "abi_version", "experimental", "module", "feature_set", "max_memory_bytes", "functions"], "web package manifest")
    need(manifest["schema_version"] == package["schema_version"] and manifest["kind"] == package["kind"], "manifest is not a schema 1 khan-web-package")
    need(manifest["abi_version"] == package["abi_version"], f"unsupported ABI {manifest['abi_version']!r}: only {package['abi_version']} has a generated binding")
    need(manifest["experimental"] is package["experimental"], "manifest experimental flag differs from the binding schema")
    need(manifest["feature_set"] in package["feature_sets"], f"feature set {manifest['feature_set']!r} has no generated binding")
    memory = manifest["max_memory_bytes"]
    need(isinstance(memory, int) and not isinstance(memory, bool) and 0 < memory <= package["max_memory_bytes"], "memory ceiling outside the binding schema")
    exact_keys(manifest["module"], ["path", "sha256"], "manifest module")
    need(isinstance(manifest["module"]["path"], str) and re.fullmatch(r"[A-Za-z0-9_.-]+", manifest["module"]["path"]) and manifest["module"]["path"] not in {".", ".."}, "unsafe module path")
    need(isinstance(manifest["module"]["sha256"], str) and HEX64.fullmatch(manifest["module"]["sha256"]), "invalid module digest")
    functions = manifest["functions"]
    need(isinstance(functions, dict) and len(functions) <= package["max_functions"], "invalid function table")
    exports, callable_names = set(), []
    reserved = set(schema["module_members"]["reserved"])
    for name, f in functions.items():
        need(re.fullmatch(package["function_name_pattern"], name) is not None, f"invalid function name {name!r}")
        need(name not in reserved, f"function name {name!r} collides with a reserved module member")
        exact_keys(f, ["export", "inputs", "outputs", "callable"], f"function {name}")
        need(isinstance(f["export"], str) and re.fullmatch(package["export_pattern"], f["export"]) and f["export"] not in exports, f"invalid or duplicate export for {name}")
        exports.add(f["export"])
        for side in ("inputs", "outputs"):
            need(isinstance(f[side], list) and all(isinstance(t, str) and t in schema["types"] for t in f[side]), f"function {name} uses a type outside the scalar binding schema ({side}); strings, resources and handles are not generated here")
        need(isinstance(f["callable"], bool) and f["callable"] == (len(f["outputs"]) <= 1), f"function {name} callable flag disagrees with its outputs")
        if f["callable"]:
            callable_names.append(name)
    return callable_names


def js_string(text):
    return json.dumps(text, ensure_ascii=True)


def check_expression(spec, variable):
    check = spec["check"]
    if check == "integer":
        return f"typeof {variable} === 'number' && Number.isInteger({variable}) && {variable} >= {spec['minimum']} && {variable} <= {spec['maximum']}", f"an integer number within [{spec['minimum']}, {spec['maximum']}]"
    if check == "bigint":
        return f"typeof {variable} === 'bigint' && {variable} >= {spec['minimum']}n && {variable} <= {spec['maximum']}n", f"a bigint within [{spec['minimum']}, {spec['maximum']}]"
    if check == "boolean":
        return f"typeof {variable} === 'boolean'", "a boolean"
    if check == "f32":
        return f"typeof {variable} === 'number' && (!Number.isFinite({variable}) || Math.abs({variable}) <= 3.4028234663852886e38)", "a number representable as f32 (finite values within the f32 range)"
    return f"typeof {variable} === 'number'", "a number"


def pascal(name):
    return "".join(part.capitalize() for part in name.split("-"))


def member_key(name):
    return name if IDENT.fullmatch(name) and name not in JS_RESERVED else js_string(name)


def ts_params(inputs, schema):
    return ", ".join(f"arg{i}: {schema['types'][t]['typescript']}" for i, t in enumerate(inputs))


def ts_result(outputs, schema):
    return schema["types"][outputs[0]]["typescript"] if outputs else "void"


def generate(manifest, name, runtime_import, schema, schema_bytes, table, table_bytes):
    """Return {file name: text}. Pure: the same inputs always give the same bytes."""
    need(NAME.fullmatch(name) is not None, "binding name must match ^[a-z][a-z0-9-]{0,63}$")
    need(isinstance(runtime_import, str) and re.fullmatch(r"[A-Za-z0-9_./:@-]+\.mjs", runtime_import), "runtime import must be a plain .mjs specifier")
    validate_schema(schema)
    validate_errors(table)
    callable_names = validate_manifest(manifest, schema)
    omitted = sorted(set(manifest["functions"]) - set(callable_names))
    module_type = f"{pascal(name)}Module"
    digests = {
        "package": sha256(canonical(manifest).encode()),
        "module": manifest["module"]["sha256"],
        "schema": sha256(schema_bytes),
        "error_table": sha256(table_bytes),
    }
    header = f"// Generated by khan/tools/generate_web_bindings.py from package {digests['package']} (module {digests['module']}); do not edit.\n"
    states = schema["states"]
    state_union = " | ".join(js_string(s).replace('"', "'") for s in states)
    kind_union = " | ".join("'" + k + "'" for k in table["kinds"])
    functions = []
    for fname in callable_names:
        f = manifest["functions"][fname]
        functions.append({"name": fname, "inputs": f["inputs"], "output": f["outputs"][0] if f["outputs"] else None})
    types_js = []
    for tname, spec in schema["types"].items():
        expression, expected = check_expression(spec, "v")
        types_js.append(f"  {tname}: Object.freeze({{expected: {js_string(expected)}, accepts: (v) => {expression}}}),")
    rows = [{"code": r["code"], "diagnostic": r["diagnostic"], "kind": r["kind"], "message": r["message"], "origin": r["origin"], "partial_effects": r["partial_effects"], "recoverable": r["recoverable"]} for r in table["errors"]]
    rows_js = ",\n".join("  " + json.dumps(r, sort_keys=True) for r in rows)
    function_js = ",\n".join("  " + json.dumps(f, sort_keys=True) for f in functions)
    info = {
        "binding_abi_version": schema["binding_abi_version"],
        "error_table_sha256": digests["error_table"],
        "exports": sorted(manifest["functions"][f]["export"] for f in callable_names),
        "module_sha256": digests["module"],
        "omitted_functions": omitted,
        "package_abi_version": manifest["abi_version"],
        "package_sha256": digests["package"],
        "schema_sha256": digests["schema"],
    }
    max_output = schema["config"]["max_output_bytes"]
    main = MAIN_TEMPLATE
    for key, value in {
        "@@HEADER@@": header,
        "@@RUNTIME_IMPORT@@": js_string(runtime_import),
        "@@INTERNAL_IMPORT@@": js_string(f"./{name}.internal.mjs"),
        "@@PACKAGE@@": js_string(canonical(manifest)),
        "@@INFO@@": json.dumps(info, sort_keys=True, indent=1),
        "@@ROWS@@": rows_js,
        "@@TYPES@@": "\n".join(types_js),
        "@@FUNCTIONS@@": function_js,
        "@@MAX_OUTPUT@@": str(max_output),
    }.items():
        main = main.replace(key, value)

    members = []
    for f in functions:
        members.append(f"  {member_key(f['name'])}({ts_params(f['inputs'], schema)}): {ts_result([f['output']] if f['output'] else [], schema)};")
    declarations = DECLARATION_TEMPLATE
    for key, value in {
        "@@HEADER@@": header,
        "@@KIND_UNION@@": kind_union,
        "@@STATE_UNION@@": state_union,
        "@@MODULE_TYPE@@": module_type,
        "@@MEMBERS@@": "\n".join(members),
        "@@MAX_OUTPUT@@": str(max_output),
        "@@INFO_TYPE@@": "{\n" + "\n".join(f"  readonly {k}: {'readonly string[]' if isinstance(v, list) else 'string'};" for k, v in info.items()) + "\n}",
    }.items():
        declarations = declarations.replace(key, value)

    unsafe = UNSAFE_TEMPLATE.replace("@@HEADER@@", header).replace("@@RUNTIME_IMPORT@@", js_string(runtime_import)).replace("@@NAME@@", name)
    unsafe_declarations = UNSAFE_DECLARATION_TEMPLATE.replace("@@HEADER@@", header).replace("@@NAME@@", name).replace("@@MODULE_TYPE@@", module_type)
    internal = INTERNAL_TEMPLATE.replace("@@HEADER@@", header)
    package_json = {
        "name": f"khan-web-binding-{name}",
        "version": "0.0.0",
        "private": True,
        "type": "module",
        "sideEffects": False,
        "exports": {
            ".": {"types": f"./{name}.d.mts", "default": f"./{name}.mjs"},
            "./unsafe": {"types": f"./{name}.unsafe.d.mts", "default": f"./{name}.unsafe.mjs"},
        },
    }
    return {
        f"{name}.mjs": main,
        f"{name}.d.mts": declarations,
        f"{name}.unsafe.mjs": unsafe,
        f"{name}.unsafe.d.mts": unsafe_declarations,
        f"{name}.internal.mjs": internal,
        "package.json": json.dumps(package_json, indent=1) + "\n",
    }


MAIN_TEMPLATE = r"""@@HEADER@@import {instantiatePackage} from @@RUNTIME_IMPORT@@;
import {register} from @@INTERNAL_IMPORT@@;

const PACKAGE = Object.freeze(JSON.parse(@@PACKAGE@@));
const MAX_OUTPUT_BYTES = @@MAX_OUTPUT@@;

/** Identity of this binding: the package, module, binding schema and error table it was generated from. */
export const BINDING_INFO = Object.freeze(@@INFO@@);

const ERROR_ROWS = [
@@ROWS@@
];
/** The one generated error table: `{code, kind, message, recoverable, partial_effects}` plus the compiler diagnostic id. */
export const ERROR_TABLE = Object.freeze(ERROR_ROWS.map((row) => Object.freeze({...row})));
const BY_CODE = new Map(ERROR_TABLE.map((row) => [row.code, row]));

/** Every failure crossing this API is a KhanError whose fields come from ERROR_TABLE; no code is parsed from message text. */
export class KhanError extends Error {
  constructor(code, detail = '', cause = undefined) {
    const row = BY_CODE.get(code);
    if (row === undefined) throw new TypeError(`unlisted Khan error code ${code}`);
    super(row.message, cause === undefined ? undefined : {cause});
    Object.defineProperties(this, {
      name: {value: 'KhanError'},
      code: {value: row.code, enumerable: true},
      kind: {value: row.kind, enumerable: true},
      recoverable: {value: row.recoverable, enumerable: true},
      partial_effects: {value: row.partial_effects, enumerable: true},
      diagnostic: {value: row.diagnostic, enumerable: true},
      detail: {value: String(detail), enumerable: true},
    });
  }
}

const TYPES = Object.freeze({
@@TYPES@@
});
const FUNCTIONS = Object.freeze([
@@FUNCTIONS@@
].map((spec) => Object.freeze({...spec, inputs: Object.freeze([...spec.inputs])})));

let live = 0;
let memo = null;
/** Number of modules that were initialised and not yet disposed. A dropped, undisposed module stays counted: leaks are reported, never finalized away. */
export function liveHandleCount() {
  return live;
}

function translate(error) {
  if (error instanceof KhanError) return error;
  if (error instanceof WebAssembly.RuntimeError || error instanceof RangeError) return new KhanError(4102, error.message, error);
  if (typeof error === 'object' && error !== null && Object.hasOwn(error, 'abiCode') && typeof error.abiCode === 'number') {
    const row = BY_CODE.get(error.abiCode);
    if (row !== undefined && row.origin !== 'binding') return new KhanError(row.code, '', error);
    return new KhanError(4103, `Wasm reported the unlisted ABI code ${String(error.abiCode)}`, error);
  }
  return new KhanError(4103, error instanceof Error ? error.message : 'non-Error thrown across the Wasm boundary', error);
}

function build(runtime) {
  let state = 'ready';
  const api = Object.create(null);
  function invoke(spec, args) {
    if (state === 'disposed') throw new KhanError(4097, spec.name);
    if (state === 'poisoned') throw new KhanError(4098, spec.name);
    if (state === 'executing') throw new KhanError(4099, spec.name);
    if (args.length !== spec.inputs.length) throw new KhanError(4096, `${spec.name}: expected ${spec.inputs.length} argument(s), received ${args.length}`);
    const encoded = [];
    for (let i = 0; i < spec.inputs.length; i += 1) {
      const type = TYPES[spec.inputs[i]];
      if (!type.accepts(args[i])) throw new KhanError(4096, `${spec.name}[${i}]: expected ${type.expected}`);
      encoded.push(args[i]);
    }
    state = 'executing';
    let result;
    try {
      result = runtime.call(spec.name, encoded);
    } catch (error) {
      state = runtime.snapshot().state === 'poisoned' ? 'poisoned' : 'ready';
      throw translate(error);
    }
    state = 'ready';
    if (spec.output === null) {
      if (result !== undefined) throw new KhanError(4103, `${spec.name}: unexpected result`);
      return undefined;
    }
    if (!TYPES[spec.output].accepts(result)) throw new KhanError(4103, `${spec.name}: result is not ${TYPES[spec.output].expected}`);
    return result;
  }
  for (const spec of FUNCTIONS) {
    Object.defineProperty(api, spec.name, {enumerable: true, value: (...args) => invoke(spec, args)});
  }
  function dispose() {
    if (state === 'disposed') return;
    if (state === 'executing') throw new KhanError(4099, 'dispose');
    state = 'disposed';
    try {
      runtime.dispose();
    } finally {
      live -= 1;
      if (memo !== null && memo.api === api) memo = null;
    }
  }
  Object.defineProperties(api, {
    dispose: {enumerable: true, value: dispose},
    ...(typeof Symbol.dispose === 'symbol' ? {[Symbol.dispose]: {value: dispose}} : {}),
    state: {enumerable: true, get: () => state},
    disposed: {enumerable: true, get: () => state === 'disposed'},
  });
  Object.freeze(api);
  live += 1;
  register(api, runtime, () => state);
  return api;
}

function normalize(config) {
  if (typeof config !== 'object' || config === null) throw new KhanError(4096, 'init: configuration must be an object');
  for (const key of Object.keys(config)) {
    if (key !== 'bytes' && key !== 'output' && key !== 'maxOutputBytes') throw new KhanError(4096, `init: unknown configuration field ${key}`);
  }
  const {bytes, output, maxOutputBytes = MAX_OUTPUT_BYTES} = config;
  if (!(bytes instanceof Uint8Array)) throw new KhanError(4096, 'init: bytes must be a Uint8Array');
  if (output !== undefined && typeof output !== 'function') throw new KhanError(4096, 'init: output must be a function');
  if (!Number.isSafeInteger(maxOutputBytes) || maxOutputBytes < 0 || maxOutputBytes > MAX_OUTPUT_BYTES) throw new KhanError(4096, `init: maxOutputBytes must be an integer in [0, ${MAX_OUTPUT_BYTES}]`);
  return {bytes: new Uint8Array(bytes), output, maxOutputBytes};
}

function sameBytes(a, b) {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) if (a[i] !== b[i]) return false;
  return true;
}

/**
 * Single-flight initialisation per (module, configuration): while an instance is pending or live, a call with an identical
 * configuration (same bytes, same output callback, same maxOutputBytes) returns the same promise and a differing one rejects
 * with the configuration error. A failed or disposed instance clears the memo.
 */
export function init(config) {
  let key;
  try {
    key = normalize(config);
  } catch (error) {
    return Promise.reject(error);
  }
  if (memo !== null) {
    const same = memo.key.output === key.output && memo.key.maxOutputBytes === key.maxOutputBytes && sameBytes(memo.key.bytes, key.bytes);
    return same ? memo.promise : Promise.reject(new KhanError(4100, 'init'));
  }
  const entry = {key, api: null, promise: null};
  entry.promise = instantiatePackage(PACKAGE, key.bytes, {output: key.output, maxOutputBytes: key.maxOutputBytes}).then(
    (runtime) => {
      entry.api = build(runtime);
      return entry.api;
    },
    (cause) => {
      if (memo === entry) memo = null;
      throw new KhanError(4101, cause instanceof Error ? cause.message : 'package rejected', cause);
    },
  );
  memo = entry;
  return entry.promise;
}
"""

DECLARATION_TEMPLATE = r"""@@HEADER@@export type ErrorKind = @@KIND_UNION@@;
export type ModuleState = @@STATE_UNION@@;

export interface ErrorTableEntry {
  readonly code: number;
  readonly diagnostic: string | null;
  readonly kind: ErrorKind;
  readonly message: string;
  readonly origin: 'abi' | 'wasm' | 'binding';
  readonly partial_effects: boolean;
  readonly recoverable: boolean;
}

export declare const BINDING_INFO: Readonly<@@INFO_TYPE@@>;
export declare const ERROR_TABLE: readonly ErrorTableEntry[];

export declare class KhanError extends Error {
  private constructor();
  readonly code: number;
  readonly kind: ErrorKind;
  readonly recoverable: boolean;
  readonly partial_effects: boolean;
  readonly diagnostic: string | null;
  readonly detail: string;
}

export interface InitConfig {
  /** The Wasm module bytes; their SHA-256 must equal the pinned digest or init rejects before execution. */
  readonly bytes: Uint8Array;
  /** Explicit output authority; required when the module prints. Identity is part of the configuration. */
  readonly output?: (text: string) => void;
  /** Output byte budget, 0..@@MAX_OUTPUT@@ (default @@MAX_OUTPUT@@). */
  readonly maxOutputBytes?: number;
}

export interface @@MODULE_TYPE@@ {
@@MEMBERS@@
  /** Idempotent. Rejects with a reentrancy error while a call is running. */
  dispose(): void;
  [Symbol.dispose](): void;
  readonly state: ModuleState;
  readonly disposed: boolean;
}

export declare function init(config: InitConfig): Promise<@@MODULE_TYPE@@>;
export declare function liveHandleCount(): number;
"""

UNSAFE_TEMPLATE = r"""@@HEADER@@import {unsafeInternals} from @@RUNTIME_IMPORT@@;
import {lookup} from './@@NAME@@.internal.mjs';
import {KhanError} from './@@NAME@@.mjs';

export * from './@@NAME@@.mjs';

/** Raw WebAssembly.Memory and exports of a ready module. Callers own every consequence of using them. */
export function unsafeAccess(module) {
  const found = lookup(module);
  if (found === undefined) throw new KhanError(4096, 'unsafeAccess: not a module created by this binding');
  const state = found.state();
  if (state === 'disposed') throw new KhanError(4097, 'unsafeAccess');
  if (state === 'poisoned') throw new KhanError(4098, 'unsafeAccess');
  if (state === 'executing') throw new KhanError(4099, 'unsafeAccess');
  return unsafeInternals(found.runtime);
}
"""

UNSAFE_DECLARATION_TEMPLATE = r"""@@HEADER@@import type {@@MODULE_TYPE@@} from './@@NAME@@.mjs';

export * from './@@NAME@@.mjs';

/** Structural view of the instance's WebAssembly.Memory. */
export interface UnsafeMemory {
  readonly buffer: ArrayBuffer;
  grow(delta: number): number;
}

export interface UnsafeAccess {
  readonly memory: UnsafeMemory | null;
  readonly exports: Readonly<Record<string, unknown>>;
}

export declare function unsafeAccess(module: @@MODULE_TYPE@@): UnsafeAccess;
"""

INTERNAL_TEMPLATE = r"""@@HEADER@@const registry = new WeakMap();

export function register(api, runtime, state) {
  registry.set(api, Object.freeze({runtime, state}));
}

export function lookup(api) {
  return registry.get(api);
}
"""


def write_or_check(files, out, check):
    out = Path(out)
    drift = []
    for file_name, text in files.items():
        path = out / file_name
        if check:
            if not path.is_file() or path.read_text() != text:
                drift.append(file_name)
        else:
            out.mkdir(parents=True, exist_ok=True)
            path.write_text(text)
    if check:
        extra = sorted(p.name for p in out.glob("*") if p.is_file() and p.name not in files) if out.is_dir() else []
        drift += [f"unexpected {n}" for n in extra]
    return drift


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--manifest", required=True, help="khan-web-package manifest (.web.json)")
    parser.add_argument("--name", required=True, help="binding name, ^[a-z][a-z0-9-]*$")
    parser.add_argument("--out", required=True, help="output directory")
    parser.add_argument("--runtime-import", default="../../../wasm-runtime.mjs", help="specifier of wasm-runtime.mjs as seen from the output directory")
    parser.add_argument("--schema", default=str(DEFAULT_SCHEMA))
    parser.add_argument("--error-table", default=str(DEFAULT_ERRORS))
    parser.add_argument("--check", action="store_true", help="fail if the output directory differs from what would be generated")
    args = parser.parse_args(argv)
    try:
        manifest, _ = load_json(args.manifest)
        schema, schema_bytes = load_json(args.schema)
        table, table_bytes = load_json(args.error_table)
        files = generate(manifest, args.name, args.runtime_import, schema, schema_bytes, table, table_bytes)
    except (BindingError, json.JSONDecodeError, OSError) as error:
        print(f"generate_web_bindings: {error}", file=sys.stderr)
        return 1
    drift = write_or_check(files, args.out, args.check)
    if drift:
        print("generate_web_bindings: stale or unexpected files: " + ", ".join(drift), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
