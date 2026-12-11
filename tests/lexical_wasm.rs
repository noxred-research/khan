use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

struct TestDir(PathBuf);
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn emitted_lexical_wasm_runs_direct_and_worker_and_binds_exact_contract() {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let directory = TestDir(std::env::temp_dir().join(format!(
        "khan-lexical-wasm-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed),
    )));
    fs::create_dir(&directory.0).unwrap();
    let decode_budget_source = format!(
        "fn main() effects[allocation trap]{{b\"{}\" bytes.decode drop}}",
        "A".repeat(1024)
    );
    let cases = [
        (
            "unicode",
            "text-views-experiment-0",
            r#"fn count(in t Text)->i64 effects[trap]{t text.scalars} fn main() effects[allocation trap host-io]{"İ😀\0" let t t 2 7 text.slice.with {0 5 text.slice.with {count println}} t text.len println}"#,
            vec![],
        ),
        (
            "print-nul",
            "text-views-experiment-0",
            r#"fn main() effects[allocation trap host-io]{"İ😀\0" 2 7 text.slice.with {text.print}}"#,
            vec![],
        ),
        (
            "nested",
            "text-views-variants-experiment-0",
            r#"record P generic[T] where[T Copy]{text Text,bytes Bytes,n T} enum Inner generic[T] where[T Copy]{Owned P[T],Meta T} enum Outer generic[T] where[T Copy]{Wrapped Inner[T],Meta T} word read generic[T] where[T Copy][Outer[T] -- i64] effects[trap]{enum.match Outer[T]{Wrapped{enum.match Inner[T]{Owned{let p p field.with P[T] text in {2 6 text.slice.with {text.scalars p field.take P[T] bytes bytes.len +}}} Meta{drop 0}}} Meta{drop 0}}} fn main() effects[allocation trap host-io]{"İ😀" b"\xff\0" true record.new P[bool] enum.new Inner[bool] Owned enum.new Outer[bool] Wrapped generic.call read[bool] println}"#,
            vec![],
        ),
        (
            "returned",
            "text-views-variants-experiment-0",
            r#"enum Inner{T Text,N i64} enum Outer{W Inner,N i64} fn make(flag bool)->Outer effects[allocation trap]{flag if{"İ😀" enum.new Inner T}else{7 enum.new Inner N} enum.new Outer W} fn main()->Outer effects[allocation trap]{true make}"#,
            vec![],
        ),
        (
            "boundary",
            "text-views-experiment-0",
            r#"fn main() effects[allocation trap]{"😀" 1 4 text.slice.with {text.len drop}}"#,
            vec![],
        ),
        (
            "bounds",
            "text-views-experiment-0",
            r#"fn main() effects[allocation trap]{"😀" 0 5 text.slice.with {text.len drop}}"#,
            vec![],
        ),
        (
            "min-index",
            "text-views-experiment-0",
            r#"fn main() effects[allocation trap]{"😀" -9223372036854775808 4 text.slice.with {text.len drop}}"#,
            vec![],
        ),
        (
            "max-index",
            "text-views-experiment-0",
            r#"fn main() effects[allocation trap]{"😀" 0 9223372036854775807 text.slice.with {text.len drop}}"#,
            vec![],
        ),
        (
            "unsafe-number-index",
            "text-views-experiment-0",
            r#"fn main() effects[allocation trap]{"😀" 9007199254740993 9007199254740993 text.slice.with {text.len drop}}"#,
            vec![],
        ),
        (
            "reversed",
            "text-views-experiment-0",
            r#"fn main() effects[allocation trap]{"😀" 4 0 text.slice.with {text.len drop}}"#,
            vec![],
        ),
        (
            "end-boundary",
            "text-views-experiment-0",
            r#"fn main() effects[allocation trap]{"😀" 0 2 text.slice.with {text.len drop}}"#,
            vec![],
        ),
        (
            "no-copy",
            "text-views-experiment-0",
            r#"fn main() effects[allocation trap host-io]{"İ😀\0" 2 6 text.slice.with {text.scalars println}}"#,
            vec!["--wasm-view-heap-bytes", "7", "--wasm-view-owners", "1"],
        ),
        (
            "fuel",
            "text-views-experiment-0",
            r#"fn main() -> bool effects [nontermination-possible] { true while { dup } {} }"#,
            vec!["--wasm-view-work", "32"],
        ),
        (
            "zero",
            "text-views-experiment-0",
            r#"fn main() effects[]{}"#,
            vec!["--wasm-view-work", "0"],
        ),
        (
            "decode-fuel",
            "text-views-experiment-0",
            decode_budget_source.as_str(),
            vec!["--wasm-view-work", "1124"],
        ),
    ];
    for (name, profile, source, options) in cases {
        let input = directory.0.join(format!("{name}.kh"));
        let output = directory.0.join(format!("{name}.wasm"));
        fs::write(&input, source).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg("build")
            .arg(&input)
            .args([
                "--target",
                "wasm32-web",
                "--wasm-contract",
                "lexical-octets-wasm-v1",
                "--language-profile",
                profile,
            ])
            .args(options)
            .arg("-o")
            .arg(&output)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(output.with_extension("web.json")).unwrap()).unwrap();
        assert_eq!(manifest["schema_version"], 6);
        assert_eq!(manifest["abi_version"], "lexical-octets-wasm-v1");
    }
    let result = Command::new("node")
        .args(["--test", "--test-isolation=none", "--test-timeout=600000"])
        .arg(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web/test/lexical-wasm.test.mjs"))
        .env("KHAN_LEXICAL_WASM_DIR", &directory.0)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "Node lexical regression:\n{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}
