use std::{fs, path::PathBuf, process::Command};
fn build(name: &str, source: &str, flags: &[&str]) -> (PathBuf, std::process::Output) {
    let dir = std::env::temp_dir().join(format!("khan-text-wasm-{}-{name}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("main.kh");
    let out = dir.join("main.wasm");
    fs::write(&input, source).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&input)
        .args([
            "--language-profile",
            "text-bytes-experiment-0",
            "--target",
            "wasm32-web",
        ])
        .args(flags)
        .arg("-o")
        .arg(&out)
        .output()
        .unwrap();
    (out, result)
}
fn artifact(name: &str, source: &str) -> (PathBuf, serde_json::Value) {
    let (out, result) = build(name, source, &[]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let sidecar: serde_json::Value =
        serde_json::from_slice(&fs::read(out.with_extension("web.json")).unwrap()).unwrap();
    assert_eq!(sidecar["schema_version"], 5);
    assert_eq!(sidecar["abi_version"], "text-bytes-wasm-0");
    assert_eq!(sidecar["language_profile"], "text-bytes-experiment-0");
    assert_eq!(
        sidecar["resource_mode"],
        "buffer-i64-octets-partial-records-v2"
    );
    assert_eq!(
        sidecar["ownership_contract"]["version"],
        "text-bytes-records-v2"
    );
    assert_eq!(sidecar["max_octet_work"], 8_388_608);
    assert_eq!(sidecar["max_output_bytes"], 1_048_576);
    let checked = khan::compile_with_profile(
        source,
        &khan::Limits::default(),
        khan::check::LanguageProfile::TextBytesExperiment0,
    )
    .unwrap();
    let context = checked.type_context();
    let mut hashes = (0..context.len())
        .map(|i| {
            context
                .canonical_hash(&context.type_id(i).unwrap())
                .unwrap()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        })
        .collect::<Vec<_>>();
    hashes.sort();
    assert_eq!(
        sidecar["types"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>(),
        hashes
    );
    let node=Command::new("node").args(["--input-type=module","-e",r#"import{readFile}from'node:fs/promises';import{createHash}from'node:crypto';const b=await readFile(process.argv[1]);const s=JSON.parse(await readFile(process.argv[2]));if(s.module.sha256!==createHash('sha256').update(b).digest('hex'))throw Error('checksum');const m=new WebAssembly.Module(b);const sections=WebAssembly.Module.customSections(m,'khan.abi');if(sections.length!==1)throw Error('section count');const c=JSON.parse(new TextDecoder('utf-8',{fatal:true,ignoreBOM:true}).decode(sections[0]));for(const[k,v]of Object.entries(c))if(k!=='kind'&&JSON.stringify(v)!==JSON.stringify(s[k]))throw Error(k);for(const i of WebAssembly.Module.imports(m)){if(i.module!=='env'||i.kind!=='function'||i.name.includes('register')||i.name==='khan_partial_owner_txn_v1'||i.name==='khan_octets_new_v1')throw Error(JSON.stringify(i));}console.log(JSON.stringify(WebAssembly.Module.imports(m)));"#])
        .arg(&out).arg(out.with_extension("web.json")).output().unwrap();
    assert!(
        node.status.success(),
        "{}",
        String::from_utf8_lossy(&node.stderr)
    );
    (out, sidecar)
}
#[test]
fn actual_cli_utf8_nul_and_typed_records_emit_original_schema_five() {
    let (_, m) = artifact(
        "typed",
        "record R {t Text,b Bytes,n Buffer<i64>} fn main() effects [allocation trap host-io] {\"İ😀\\0\" b\"\\xff\\0\" 1 buffer.new record.new R let r r field.with R t in {text.print} r field.take R b bytes.len println b\"x\" r field.init R b r field.take R t text.len println}",
    );
    let types = m["types"].as_array().unwrap();
    assert!(types.iter().any(|t| t["kind"] == "owned-text"));
    assert!(types.iter().any(|t| t["kind"] == "owned-bytes"));
}
#[test]
fn scalar_only_new_profile_still_emits_explicit_new_contract() {
    artifact("empty", "fn main() effects [] {}");
    artifact("scalar", "fn main()->i64 effects [] {42}");
}
#[test]
fn aggregate_export_is_rejected_before_artifact_mutation() {
    let source = "fn make()->Text effects [allocation trap] {\"x\"} fn main() effects [] {}";
    let (out, _) = build("aggregate", source, &["--export", "make=exposed"]);
    fs::write(&out, b"preserved").unwrap();
    let (_, result) = build("aggregate", source, &["--export", "make=exposed"]);
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("B008"),
        "{result:?}"
    );
    assert_eq!(fs::read(out).unwrap(), b"preserved");
}

#[test]
fn explicit_wasm_authority_rejects_old_profiles_and_legacy_routes() {
    for profile in [
        khan::check::LanguageProfile::Legacy,
        khan::check::LanguageProfile::DataTypesExperiment0,
    ] {
        let source = if profile == khan::check::LanguageProfile::Legacy {
            "fn main() {}"
        } else {
            "fn main() effects [] {}"
        };
        let checked =
            khan::compile_with_profile(source, &khan::Limits::default(), profile).unwrap();
        let kir = khan::kir::lower(&checked).unwrap();
        assert_eq!(
            khan::native::emit_text_wasm_llvm(&kir, &["main".into()])
                .err()
                .unwrap()
                .code,
            "TX900"
        );
        assert_eq!(
            khan::native::text_wasm_layout_sha256(&kir)
                .unwrap_err()
                .code,
            "TX900"
        );
    }
    let checked = khan::compile_with_profile(
        "fn main()->i64 effects [allocation trap] {\"İ😀\" text.len}",
        &khan::Limits::default(),
        khan::check::LanguageProfile::TextBytesExperiment0,
    )
    .unwrap();
    let kir = khan::kir::lower(&checked).unwrap();
    assert!(khan::native::emit_partial_wasm_llvm(&kir, &["main".into()]).is_err());
    assert!(khan::native::partial_wasm_layout_sha256(&kir).is_err());
    for exports in [vec!["missing".into()], vec!["main".into(), "main".into()]] {
        assert_eq!(
            khan::native::emit_text_wasm_llvm(&kir, &exports)
                .err()
                .unwrap()
                .code,
            "B008"
        );
    }
    let output = khan::native::emit_text_wasm_llvm(&kir, &["main".into()]).unwrap();
    assert!(
        output
            .llvm_ir
            .contains("declare i64 @khan_octets_new_wasm_v1(i32, i32, i32)")
    );
    assert!(!output.llvm_ir.contains("khan_octets_new_v1("));
    assert!(
        output
            .llvm_ir
            .contains("declare void @khan_partial_owner_txn_v2(ptr, i64)")
    );
    assert!(!output.llvm_ir.contains("types_register"));
    assert_eq!(
        output.layout_sha256,
        khan::native::text_wasm_layout_sha256(&kir).unwrap()
    );
    let mut raw = kir.program().clone();
    raw.profile = khan::check::LanguageProfile::DataTypesExperiment0;
    assert!(khan::kir::verify(raw, &Default::default()).is_err());
}
#[test]
fn all_octet_helpers_have_exact_original_mvp_import_signatures() {
    let (out, _) = artifact(
        "imports",
        "fn main() effects [allocation trap host-io] {\"İ😀\" let t t text.len println t 0 text.byte println t text.scalars println t 1 text.scalar println t text.copy text.print t 0 2 text.slice.copy text.print t text.copy text.encode bytes.decode text.print b\"abc\" let b b bytes.len println b 1 bytes.get println b bytes.copy bytes.decode text.print b 0 2 bytes.slice.copy bytes.decode text.print}",
    );
    let script = r#"import{readFile}from'node:fs/promises';const b=await readFile(process.argv[1]);let p=8;const u=()=>{let n=0,s=0;for(;;){let x=b[p++];n+=(x&127)*2**s;if(!(x&128))return n;s+=7;}};const str=()=>{let n=u();let s=new TextDecoder().decode(b.subarray(p,p+n));p+=n;return s;};let types=[],imports=[];while(p<b.length){let id=b[p++],n=u(),end=p+n;if(id===1){for(let c=u();c--;){if(b[p++]!==96)throw Error('type');let a=[],r=[];for(let z=u();z--;)a.push(b[p++]);for(let z=u();z--;)r.push(b[p++]);types.push([a,r]);}}if(id===2){for(let c=u();c--;){let module=str(),name=str(),kind=b[p++];if(kind!==0)throw Error('nonfunction');imports.push([module,name,types[u()]]);}}p=end;}const i32=127,i64=126;const expect={khan_octets_new_wasm_v1:[[i32,i32,i32],[i64]],khan_octets_move_v1:[[i64,i32],[i64]],khan_octets_drop_v1:[[i64,i32,i32],[]],khan_octets_len_v1:[[i64,i32],[i64]],khan_octets_byte_v1:[[i64,i32,i64],[i64]],khan_octets_scalars_v1:[[i64],[i64]],khan_octets_scalar_v1:[[i64,i64],[i64]],khan_octets_copy_v1:[[i64,i32,i64,i64],[i64]],khan_octets_convert_v1:[[i64,i32],[i64]],khan_octets_print_v1:[[i64],[]]};let seen=new Set;for(const[module,name,t]of imports){if(name.startsWith('khan_octets_')){if(module!=='env'||!expect[name]||JSON.stringify(t)!==JSON.stringify(expect[name]))throw Error(name+JSON.stringify(t));seen.add(name);}}for(const name of Object.keys(expect))if(!seen.has(name))throw Error('missing '+name);console.log('ten exact signatures');"#;
    let result = Command::new("node")
        .args(["--input-type=module", "-e", script])
        .arg(out)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(result.stdout, b"ten exact signatures\n");
}
