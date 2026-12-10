use khan::{Limits, check::LanguageProfile, eval::RunLimits};
use std::{fs, path::PathBuf, process::Command};

const PLAIN: &str = "record Empty {} record Point { x i32, y f64 } record Box { empty Empty, point Point } record R { n i64 } record Flag { b bool } record Small { n f32 } fn make() -> Box effects [] { record.new Empty 17i32 2.5 record.new Point record.new Box } fn pick(test bool) -> R effects [] { test if { 12 record.new R } else { 29 record.new R } } word duplicate generic [T] where [T Copy] [T -- T T] effects [] { dup } fn answer() -> i64 effects [] { true pick generic.call duplicate [R] field.get R n swap field.get R n + } fn scalar_fields() -> f64 effects [] { make field.get Box point field.get Point y } fn scalar_i32() -> i32 effects [] { make field.get Box point field.get Point x } fn scalar_f32(x f32) -> f32 effects [] { x record.new Small field.get Small n } fn scalar_bool(x bool) -> bool effects [] { x record.new Flag field.get Flag b } fn truth() -> bool effects [] { true record.new Flag field.get Flag b } fn spin() effects [host-io trap nontermination-possible] { 1 println 0 record.new R while { true } { field.get R n 1 + record.new R } drop } fn counted() -> i64 effects [nontermination-possible] { 0 record.new R while { dup field.get R n 5 < } { field.get R n 1 + record.new R } field.get R n } fn main() effects [host-io trap] { answer println scalar_fields println }";
const RESOURCE: &str = "record R { n i64 } fn passthrough(take b Buffer<i64>) -> Buffer<i64> effects [] { b } fn answer() -> i64 effects [allocation trap] { 1 buffer.new let b b 0 42 record.new R field.get R n buffer.set b passthrough let c c 0 buffer.get } fn main() effects [allocation host-io trap] { answer println }";

fn directory() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/wasm-record-tests");
    fs::create_dir_all(&dir).unwrap();
    dir
}
fn build(name: &str, source: &str, options: &[&str]) -> (PathBuf, std::process::Output) {
    let dir = directory();
    let input = dir.join(format!("{name}.kh"));
    let output = dir.join(format!("{name}.wasm"));
    fs::write(&input, source).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(input)
        .args([
            "--language-profile",
            "data-types-experiment-0",
            "--target",
            "wasm32-web",
        ])
        .args(options)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    (output, result)
}
fn successful(name: &str, source: &str, expected: &str) -> (PathBuf, serde_json::Value) {
    let checked = khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap();
    assert_eq!(
        khan::eval::execute(&checked, "main", vec![], &RunLimits::default())
            .unwrap()
            .output,
        expected
    );
    let (wasm, result) = build(name, source, &[]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(wasm.with_extension("web.json")).unwrap()).unwrap();
    assert_eq!(manifest["schema_version"], 2);
    assert_eq!(manifest["abi_version"], "copy-records-wasm-0");
    assert_eq!(manifest["language_profile"], "data-types-experiment-0");
    assert!(
        manifest["types"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["kind"] == "record")
    );
    (wasm, manifest)
}

#[test]
fn actual_wasm_records_cross_calls_generics_phis_and_loops() {
    let (wasm, manifest) = successful("plain", PLAIN, "24\n2.5\n");
    assert_eq!(manifest["resource_mode"], "none");
    assert!(manifest["functions"].get("make").is_none());
    assert!(manifest["functions"].get("pick").is_none());
    let node = Command::new("node").args(["--input-type=module", "-e", "import{readFile}from'node:fs/promises';const b=await readFile(process.argv[1]);const m=JSON.parse(await readFile(process.argv[2]));let out='';const{instance}=await WebAssembly.instantiate(b,{env:{khan_print_i64:(x,n)=>out+=String(x)+(n?'\\n':''),khan_print_f64:(x,n)=>out+=String(x)+(n?'\\n':''),khan_fail:x=>{throw Error(String(x))}}});for(const n of ['make','pick']){const symbol='khan_'+Buffer.from(n).toString('hex');if(symbol in instance.exports)throw Error('aggregate helper exported');}for(const[n,v]of [['answer',24n],['scalar_fields',2.5],['counted',5n],['scalar_i32',17]])if(instance.exports[m.functions[n].export]()!==v)throw Error(n);if(instance.exports[m.functions.scalar_f32.export](1.25)!==1.25)throw Error('f32');for(const b of[0,1])if(instance.exports[m.functions.scalar_bool.export](b)!==b)throw Error('bool');instance.exports[m.functions.main.export]();if(out!=='24\\n2.5\\n')throw Error(out);const abi=JSON.parse(new TextDecoder().decode(WebAssembly.Module.customSections(new WebAssembly.Module(b),'khan.abi')[0]));for(const k of ['types','functions','resource_mode','language_profile'])if(JSON.stringify(abi[k])!==JSON.stringify(m[k]))throw Error(k);"])
        .arg(&wasm).arg(wasm.with_extension("web.json")).output().unwrap();
    assert!(
        node.status.success(),
        "{}",
        String::from_utf8_lossy(&node.stderr)
    );
}

#[test]
fn wasm_record_resource_combination_has_bounded_resource_metadata() {
    let (_, manifest) = successful("resource", RESOURCE, "42\n");
    assert_eq!(manifest["resource_mode"], "buffer-i64-v0");
    assert_eq!(manifest["max_resource_bytes"], 16_777_216);
    assert_eq!(manifest["max_resource_handles"], 4096);
    assert!(manifest["functions"].get("passthrough").is_none());
}

#[test]
fn explicit_aggregate_export_rejects_before_replacing_artifact() {
    let dir = directory();
    let output = dir.join("aggregate-export.wasm");
    fs::write(&output, b"preserved").unwrap();
    let (_, result) = build(
        "aggregate-export",
        "record R { n i64 } fn make() -> R effects [] { 1 record.new R } fn main() effects [] {}",
        &["--export", "make=public_make"],
    );
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("B008"),
        "{result:?}"
    );
    assert_eq!(fs::read(output).unwrap(), b"preserved");
}

#[test]
fn schema_two_ids_are_canonical_context_hashes_without_arena_indices() {
    let source = "record R { n i64 } fn answer() -> i64 effects [] { 42 record.new R field.get R n } fn main() effects [] {}";
    let (_, manifest) = successful("canonical", source, "");
    let checked = khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap();
    let context = checked.type_context();
    let descriptors = manifest["types"].as_array().unwrap();
    assert_eq!(descriptors.len(), context.len());
    let mut ids = Vec::new();
    for index in 0..context.len() {
        let id = context
            .canonical_hash(&context.type_id(index).unwrap())
            .unwrap()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        ids.push(id);
    }
    ids.sort();
    assert_eq!(
        descriptors
            .iter()
            .map(|d| d["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>(),
        ids
    );
    let record = descriptors.iter().find(|d| d["kind"] == "record").unwrap();
    assert_eq!(record["identity"]["declaration"], "R");
    assert_eq!(record["fields"][0]["name"], "n");
    assert_eq!(record["fields"][0]["type"].as_str().unwrap().len(), 64);
}

#[test]
fn selected_scalar_alias_exports_only_the_requested_wrapper() {
    let (wasm, result) = build(
        "selected",
        "record R { n i64 } fn answer() -> i64 effects [] { 42 record.new R field.get R n } fn extra() -> i64 effects [] { 7 } fn main() effects [] {}",
        &["--export", "answer=public_answer"],
    );
    assert!(result.status.success(), "{result:?}");
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(wasm.with_extension("web.json")).unwrap()).unwrap();
    assert_eq!(manifest["functions"].as_object().unwrap().len(), 1);
    assert!(manifest["functions"].get("public_answer").is_some());
    let node = Command::new("node").args(["--input-type=module", "-e", "import{readFile}from'node:fs/promises';const m=new WebAssembly.Module(await readFile(process.argv[1]));const names=WebAssembly.Module.exports(m).map(x=>x.name);if(names.includes('khan_6578747261')||names.includes('khan_6d61696e'))throw Error('unselected function exported');"])
        .arg(wasm).output().unwrap();
    assert!(node.status.success(), "{node:?}");
}

#[test]
fn wasm_records_reject_foreign_calls_and_oversized_unused_layouts() {
    let (_, foreign) = build(
        "foreign",
        "record R { n i64 } extern c fn foreign() -> i64; fn main() effects [] {}",
        &[],
    );
    assert!(!foreign.status.success());
    assert!(
        String::from_utf8_lossy(&foreign.stderr).contains("B004"),
        "{foreign:?}"
    );
    let mut source = "record R0 { n i64 }".to_owned();
    for index in 1..25 {
        source.push_str(&format!(
            " record R{index} {{ left R{}, right R{} }}",
            index - 1,
            index - 1
        ));
    }
    source.push_str(" fn main() effects [] {}");
    let (_, huge) = build("huge", &source, &[]);
    assert!(!huge.status.success());
    assert!(
        String::from_utf8_lossy(&huge.stderr).contains("physical expansion"),
        "{huge:?}"
    );
}

#[test]
fn record_wasm_main_and_explicit_export_interface_gates_preserve_outputs() {
    let cases = [
        (
            "main-result",
            "record R { n i64 } fn main() -> i64 effects [] { 1 }",
            vec![],
            "B008",
        ),
        (
            "unknown-export",
            "record R { n i64 } fn main() effects [] {}",
            vec!["--export", "missing=missing"],
            "B008",
        ),
        (
            "duplicate-physical",
            "record R { n i64 } fn answer() -> i64 effects [] { 42 } fn main() effects [] {}",
            vec!["--export", "answer=first", "--export", "answer=second"],
            "B008",
        ),
        (
            "duplicate-public",
            "record R { n i64 } fn answer() -> i64 effects [] { 42 } fn main() effects [] {}",
            vec!["--export", "answer=first", "--export", "main=first"],
            "B008",
        ),
        (
            "missing-declaration",
            "record R { n i64 } fn answer() -> i64 { 42 } fn main() effects [] {}",
            vec!["--export", "answer=answer"],
            "F006",
        ),
        (
            "resource-interface",
            "record R { n i64 } fn helper(take b Buffer<i64>) -> Buffer<i64> effects [] { b } fn main() effects [] {}",
            vec!["--export", "helper=helper"],
            "B008",
        ),
        (
            "multi-result",
            "record R { n i64 } fn helper() -> (i64, i64) effects [] { 1 2 } fn main() effects [] {}",
            vec!["--export", "helper=helper"],
            "B008",
        ),
    ];
    for (name, source, options, code) in cases {
        let output = directory().join(format!("{name}.wasm"));
        let manifest = output.with_extension("web.json");
        fs::write(&output, b"existing wasm").unwrap();
        fs::write(&manifest, b"existing manifest").unwrap();
        let (_, result) = build(name, source, &options);
        assert!(!result.status.success(), "{name}: {result:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(code),
            "{name}: {result:?}"
        );
        assert_eq!(fs::read(output).unwrap(), b"existing wasm");
        assert_eq!(fs::read(manifest).unwrap(), b"existing manifest");
    }
}

#[test]
fn data_profile_with_only_primitives_still_binds_new_profile() {
    let (wasm, result) = build(
        "primitives-only",
        "fn answer() -> i64 effects [] { 42 } fn main() effects [] {}",
        &[],
    );
    assert!(result.status.success(), "{result:?}");
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(wasm.with_extension("web.json")).unwrap()).unwrap();
    assert_eq!(manifest["schema_version"], 2);
    assert_eq!(manifest["types"].as_array().unwrap().len(), 6);
    assert_eq!(manifest["language_profile"], "data-types-experiment-0");
}

#[test]
fn dotted_source_field_names_remain_valid_record_descriptors() {
    let (_, manifest) = successful(
        "dotted-field",
        "record R { a.b i64 } fn answer() -> i64 effects [] { 42 record.new R field.get R a.b } fn main() effects [] {}",
        "",
    );
    let record = manifest["types"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["kind"] == "record")
        .unwrap();
    assert_eq!(record["fields"][0]["name"], "a.b");
}
