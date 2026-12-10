"""Tests for khan/tools/generate_web_bindings.py (P009-T03): determinism, drift detection, refusal of unsupported ABIs
and agreement of the shared error table with the compiler's runtime diagnostics."""
import copy
import io
import json
import re
import tempfile
import unittest
from contextlib import redirect_stderr
from pathlib import Path

import generate_web_bindings as gen

KHAN = Path(__file__).resolve().parent.parent
BINDINGS = KHAN / "web" / "bindings"
MANIFEST = json.loads((BINDINGS / "fixtures" / "scalar.web.json").read_text())
SCHEMA_BYTES = (BINDINGS / "abi-schema.json").read_bytes()
TABLE_BYTES = (BINDINGS / "error-table.json").read_bytes()
SCHEMA = json.loads(SCHEMA_BYTES)
TABLE = json.loads(TABLE_BYTES)
RUNTIME = "../../../wasm-runtime.mjs"


def make(manifest=MANIFEST, name="scalar", runtime=RUNTIME, schema=SCHEMA, table=TABLE):
    return gen.generate(manifest, name, runtime, schema, SCHEMA_BYTES, table, TABLE_BYTES)


def mutated(edit):
    manifest = copy.deepcopy(MANIFEST)
    edit(manifest)
    return manifest


class GeneratorTest(unittest.TestCase):
    def test_output_is_deterministic_and_complete(self):
        first, second = make(), make()
        self.assertEqual(first, second)
        self.assertEqual(sorted(first), ["package.json", "scalar.d.mts", "scalar.internal.mjs", "scalar.mjs", "scalar.unsafe.d.mts", "scalar.unsafe.mjs"])

    def test_committed_outputs_are_current(self):
        files = make()
        out = BINDINGS / "generated" / "scalar"
        self.assertEqual(gen.write_or_check(files, out, True), [])

    def test_drift_in_a_generated_file_or_an_extra_file_is_reported(self):
        files = make()
        with tempfile.TemporaryDirectory() as tmp:
            self.assertEqual(gen.write_or_check(files, tmp, False), [])
            self.assertEqual(gen.write_or_check(files, tmp, True), [])
            (Path(tmp) / "scalar.mjs").write_text(files["scalar.mjs"] + "// edited\n")
            (Path(tmp) / "stray.txt").write_text("x")
            self.assertEqual(gen.write_or_check(files, tmp, True), ["scalar.mjs", "unexpected stray.txt"])

    def test_cli_check_mode_exit_codes(self):
        args = ["--manifest", str(BINDINGS / "fixtures" / "scalar.web.json"), "--name", "scalar", "--out", str(BINDINGS / "generated" / "scalar"), "--check"]
        self.assertEqual(gen.main(args), 0)
        with tempfile.TemporaryDirectory() as tmp:
            err = io.StringIO()
            with redirect_stderr(err):
                self.assertEqual(gen.main(args[:5] + [tmp, "--check"]), 1)
            self.assertIn("stale or unexpected", err.getvalue())

    def test_embedded_identities_follow_the_inputs(self):
        text = make()["scalar.mjs"]
        info = gen.sha256(SCHEMA_BYTES), gen.sha256(TABLE_BYTES), MANIFEST["module"]["sha256"]
        for digest in info:
            self.assertIn(digest, text)
        changed = gen.generate(MANIFEST, "scalar", RUNTIME, SCHEMA, SCHEMA_BYTES + b" ", TABLE, TABLE_BYTES)["scalar.mjs"]
        self.assertNotEqual(changed, text)

    def test_declarations_have_no_any_and_loader_has_no_optional_call(self):
        files = make()
        for name, text in files.items():
            if name.endswith(".d.mts"):
                self.assertIsNone(re.search(r"\bany\b", re.sub(r"/\*\*.*?\*/", "", text, flags=re.S)), name)
            if name.endswith(".mjs"):
                self.assertIsNone(re.search(r"\?\.\(|\?\.\[", text), name)

    def test_member_types_follow_the_scalar_schema(self):
        declarations = make()["scalar.d.mts"]
        for line in ("square(arg0: bigint): bigint;", "both(arg0: boolean, arg1: boolean): boolean;", "main(): void;"):
            self.assertIn(line, declarations)

    def test_non_callable_functions_are_omitted_and_recorded(self):
        def edit(m):
            m["functions"]["pair"] = {"export": "khan_70616972", "inputs": [], "outputs": ["i64", "i64"], "callable": False}
        files = make(mutated(edit))
        self.assertIn('"omitted_functions": [\n  "pair"\n ]', files["scalar.mjs"])
        self.assertNotIn("pair(", files["scalar.d.mts"])

    def test_dotted_names_become_quoted_members(self):
        def edit(m):
            m["functions"]["a.b"] = m["functions"].pop("square")
        self.assertIn('"a.b"(arg0: bigint): bigint;', make(mutated(edit))["scalar.d.mts"])


class RefusalTest(unittest.TestCase):
    def refuses(self, edit, message):
        with self.assertRaisesRegex(gen.BindingError, message):
            make(mutated(edit))

    def test_unsupported_abi_and_schema(self):
        self.refuses(lambda m: m.update(abi_version="resource-wasm-0"), "only scalar-wasm-0")
        self.refuses(lambda m: m.update(schema_version=2), "schema 1")
        self.refuses(lambda m: m.update(kind="other"), "schema 1")
        self.refuses(lambda m: m.update(feature_set="simd128"), "no generated binding")
        self.refuses(lambda m: m.update(experimental=False), "experimental")

    def test_unknown_or_missing_fields(self):
        self.refuses(lambda m: m.update(extra=1), "keys must be exactly")
        self.refuses(lambda m: m.pop("functions"), "keys must be exactly")
        self.refuses(lambda m: m["module"].update(extra=1), "keys must be exactly")
        self.refuses(lambda m: m["functions"]["square"].update(extra=1), "keys must be exactly")

    def test_types_outside_the_scalar_schema(self):
        for kind in ("Buffer<i64>", "string", "u8", "any"):
            self.refuses(lambda m, k=kind: m["functions"]["square"].update(inputs=[k]), "outside the scalar binding schema")
            self.refuses(lambda m, k=kind: m["functions"]["square"].update(outputs=[k]), "outside the scalar binding schema")

    def test_function_and_export_rules(self):
        self.refuses(lambda m: m["functions"].update(dispose=m["functions"]["main"]), "reserved module member")
        self.refuses(lambda m: m["functions"].update(**{"__proto__": m["functions"]["main"]}), "reserved module member")
        self.refuses(lambda m: m["functions"].update(**{"bad name": m["functions"]["main"]}), "invalid function name")
        self.refuses(lambda m: m["functions"]["main"].update(export=m["functions"]["square"]["export"]), "duplicate export")
        self.refuses(lambda m: m["functions"]["main"].update(export="not_khan"), "invalid or duplicate export")
        self.refuses(lambda m: m["functions"]["square"].update(callable=False), "callable flag")
        self.refuses(lambda m: m["functions"]["main"].update(outputs=["i64", "i64"]), "callable flag")

    def test_module_and_memory_rules(self):
        self.refuses(lambda m: m["module"].update(sha256="xyz"), "invalid module digest")
        self.refuses(lambda m: m["module"].update(path="../x.wasm"), "unsafe module path")
        self.refuses(lambda m: m.update(max_memory_bytes=16777217), "memory ceiling")
        self.refuses(lambda m: m.update(max_memory_bytes=0), "memory ceiling")

    def test_names_and_runtime_specifier(self):
        for name in ("Scalar", "1x", "a b", "", "a" * 65, "../x"):
            with self.assertRaisesRegex(gen.BindingError, "binding name"):
                make(name=name)
        for runtime in ("wasm-runtime.js", "../x y.mjs", "../x';evil.mjs", ""):
            with self.assertRaisesRegex(gen.BindingError, "runtime import"):
                make(runtime=runtime)

    def test_schema_and_table_validation(self):
        broken = copy.deepcopy(SCHEMA)
        del broken["types"]["i64"]
        with self.assertRaisesRegex(gen.BindingError, "exactly the scalar types"):
            make(schema=broken)
        broken = copy.deepcopy(TABLE)
        broken["errors"].append(copy.deepcopy(broken["errors"][0]))
        with self.assertRaisesRegex(gen.BindingError, "duplicate error code"):
            make(table=broken)
        broken = copy.deepcopy(TABLE)
        broken["errors"] = [e for e in broken["errors"] if e["code"] != 4100]
        with self.assertRaisesRegex(gen.BindingError, "lacks binding code 4100"):
            make(table=broken)
        broken = copy.deepcopy(TABLE)
        broken["errors"][0]["kind"] = "made-up"
        with self.assertRaisesRegex(gen.BindingError, "unlisted kind"):
            make(table=broken)


class ErrorTableTest(unittest.TestCase):
    def test_every_row_equals_the_compiler_table_source_and_the_runtime_has_no_copy(self):
        source = (KHAN / "src" / "abi_errors.rs").read_text()
        runtime_rows = {int(c): (o, d, k, m) for o, c, d, k, m in re.findall(r'^\s+(abi|wasm)\((\d+), "([A-Z]+\d+)", "([a-z-]+)", "([^"]+)"\),$', source, flags=re.M)}
        binding_rows = {int(c): (k, m, r == "true", p == "true") for c, k, m, r, p in re.findall(r'^\s+binding\((\d+), "([a-z-]+)", "([^"]+)", (true|false), (true|false)\),$', source, flags=re.M)}
        json_runtime = {row["code"]: (row["origin"], row["diagnostic"], row["kind"], row["message"]) for row in TABLE["errors"] if row["origin"] != "binding"}
        json_binding = {row["code"]: (row["kind"], row["message"], row["recoverable"], row["partial_effects"]) for row in TABLE["errors"] if row["origin"] == "binding"}
        self.assertEqual(json_runtime, runtime_rows)
        self.assertEqual(json_binding, binding_rows)
        runtime = (KHAN / "src" / "jit_runtime.rs").read_text()
        self.assertIn("abi_errors::lookup", runtime)
        self.assertNotIn('=> ("R00', runtime, "jit_runtime.rs must not keep its own copy of the table")

    def test_wasm_rows_are_codes_the_backend_emits_but_the_native_runtimes_did_not_name_before(self):
        wasm = {row["code"]: row for row in TABLE["errors"] if row["origin"] == "wasm"}
        self.assertEqual(sorted(wasm), [103])
        self.assertEqual(wasm[103]["diagnostic"], "R103")
        self.assertIn("fill", wasm[103]["message"])
        native = (KHAN / "src" / "native.rs").read_text()
        self.assertIn("call void @khan_fail(i32 103)", native)

    def test_codes_are_unique_u32_and_binding_codes_start_at_4096(self):
        codes = [row["code"] for row in TABLE["errors"]]
        self.assertEqual(len(codes), len(set(codes)))
        self.assertTrue(all(0 < c < 2**32 for c in codes))
        self.assertTrue(all((row["origin"] == "binding") == (row["code"] >= 4096) for row in TABLE["errors"]))
        self.assertEqual(TABLE["kinds"], sorted({row["kind"] for row in TABLE["errors"]}))


if __name__ == "__main__":
    unittest.main()
