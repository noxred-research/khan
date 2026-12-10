use std::io::Write;
use std::process::{Command, Stdio};

fn invoke(args: &[&str], input: &str) -> std::process::Output {
    let mut process = Command::new(env!("CARGO_BIN_EXE_khan"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _ = process.stdin.take().unwrap().write_all(input.as_bytes());
    process.wait_with_output().unwrap()
}
#[test]
fn cli_explicit_native_execution_runs_profiles_and_recovers_from_traps() {
    let input =
        "fn divide(a i64,b i64)->i64{a b /}\n:commit\n:run divide 7 0\n:run divide 84 2\n:quit\n";
    let output = invoke(&["repl", "--execution", "experimental-llvm-orc"], input);
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("R001"), "{text}");
    assert!(text.contains("=> 42i64"), "{text}");
    for profile in [
        "row-effects-experiment-0",
        "annotated-generics-experiment-0",
    ] {
        let output = invoke(
            &[
                "repl",
                "--language-profile",
                profile,
                "--execution",
                "experimental-llvm-orc",
                "--steps",
                "100",
            ],
            "fn answer()->i64 effects []{40 2 +}\n:commit\n:run answer\n:quit\n",
        );
        assert!(output.status.success(), "{output:?}");
        assert!(
            String::from_utf8(output.stdout)
                .unwrap()
                .contains("=> 42i64")
        );
    }
}
#[test]
fn execution_selection_rejects_malformed_flags_before_source_effects() {
    for args in [
        vec!["repl", "--execution"],
        vec!["repl", "--execution", "unknown"],
        vec![
            "repl",
            "--execution",
            "reference",
            "--execution",
            "reference",
        ],
        vec!["lsp", "--stdio", "--execution", "experimental-llvm-orc"],
    ] {
        let output = invoke(
            &args,
            "fn main(){987654321 println}\n:commit\n:run main\n:quit\n",
        );
        assert!(!output.status.success(), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
    }
    let output = invoke(
        &["repl", "--execution", "reference"],
        "fn answer()->i64{42}\n:commit\n:run answer\n:quit\n",
    );
    assert!(output.status.success(), "{output:?}");
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("=> 42i64")
    );
}
