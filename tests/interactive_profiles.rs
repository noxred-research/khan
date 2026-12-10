use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Output, Stdio},
};

fn invoke(args: &[&str], input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_khan"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _ = child.stdin.take().unwrap().write_all(input);
    child.wait_with_output().unwrap()
}
fn encode(messages: &[Value]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for message in messages {
        let body = serde_json::to_vec(message).unwrap();
        write!(&mut bytes, "Content-Length: {}\r\n\r\n", body.len()).unwrap();
        bytes.extend(body);
    }
    bytes
}
fn decode(mut bytes: &[u8]) -> Vec<Value> {
    let mut frames = Vec::new();
    while !bytes.is_empty() {
        let end = bytes.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let length = std::str::from_utf8(&bytes[..end])
            .unwrap()
            .strip_prefix("Content-Length: ")
            .unwrap()
            .parse::<usize>()
            .unwrap();
        frames.push(serde_json::from_slice(&bytes[end + 4..end + 4 + length]).unwrap());
        bytes = &bytes[end + 4 + length..];
    }
    frames
}
#[test]
fn repl_cli_selects_both_profiles_and_keeps_legacy_default() {
    for (profile, declaration) in [
        ("row-effects-experiment-0", "word id infer {dup drop}"),
        (
            "annotated-generics-experiment-0",
            "word id generic [T] where [T Copy] [T -- T] effects []{}",
        ),
    ] {
        let call = if profile.starts_with("annotated") {
            "generic.call id [i64]"
        } else {
            "id"
        };
        let input = format!(
            "{declaration}\nfn answer()->i64 effects []{{42 {call}}}\n:commit\n:run answer\n:quit\n"
        );
        for args in [
            vec!["repl", "--language-profile", profile, "--steps", "1000"],
            vec!["repl", "--steps", "1000", "--language-profile", profile],
        ] {
            let out = invoke(&args, input.as_bytes());
            assert!(out.status.success(), "{out:?}");
            assert!(out.stderr.is_empty(), "{out:?}");
            let stdout = String::from_utf8(out.stdout).unwrap();
            assert!(stdout.contains("committed generation 1"), "{stdout}");
            assert!(stdout.contains("=> 42i64"), "{stdout}");
        }
        let legacy = invoke(&["repl"], input.as_bytes());
        assert!(legacy.status.success(), "{legacy:?}");
        assert!(
            !String::from_utf8(legacy.stdout)
                .unwrap()
                .contains("committed generation")
        );
    }
}
#[test]
fn invalid_interactive_flags_fail_before_processing_input() {
    for args in [
        vec!["repl", "--language-profile", "unknown"],
        vec!["repl", "--language-profile"],
        vec![
            "repl",
            "--language-profile",
            "legacy",
            "--language-profile",
            "legacy",
        ],
        vec!["repl", "--steps", "10", "--steps", "10"],
        vec!["lsp", "--stdio", "--stdio"],
        vec!["lsp", "--stdio", "--language-profile", "unknown"],
        vec!["lsp", "--language-profile", "legacy"],
        vec!["lsp", "--stdio", "--steps", "10"],
    ] {
        let out = invoke(
            &args,
            b"fn main(){999 println}\n:commit\n:run main\n:quit\n",
        );
        assert!(!out.status.success(), "{args:?}: {out:?}");
        assert!(out.stdout.is_empty(), "{args:?}: {out:?}");
    }
}
#[test]
fn lsp_cli_profile_pin_rejects_conflicting_initialize_then_accepts_matching_retry() {
    let input = encode(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"rootUri":"file:///workspace","initializationOptions":{"khan":{"languageProfile":"legacy"}}}}),
        json!({"jsonrpc":"2.0","id":2,"method":"initialize","params":{"rootUri":"file:///workspace","initializationOptions":{"khan":{"languageProfile":"row-effects-experiment-0"}}}}),
        json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
        json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///workspace/main.kh","languageId":"khan","version":1,"text":"word id infer{dup drop} fn main()->i64 effects []{42 id}"}}}),
        json!({"jsonrpc":"2.0","id":3,"method":"shutdown","params":null}),
        json!({"jsonrpc":"2.0","method":"exit","params":null}),
    ]);
    let out = invoke(
        &[
            "lsp",
            "--language-profile",
            "row-effects-experiment-0",
            "--stdio",
        ],
        &input,
    );
    assert!(out.status.success(), "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    let frames = decode(&out.stdout);
    assert!(frames.iter().find(|v| v["id"] == 1).unwrap()["error"].is_object());
    assert!(frames.iter().find(|v| v["id"] == 2).unwrap()["result"].is_object());
    let diagnostics = frames
        .iter()
        .find(|v| v["method"] == "textDocument/publishDiagnostics")
        .unwrap();
    assert_eq!(diagnostics["params"]["diagnostics"], json!([]));
}
