use khan::{
    check::LanguageProfile,
    lsp::{LspLimits, serve},
    source::Limits,
    tooling::format_source_with_profile,
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, Cursor, Read, Write},
    path::Path,
    process::{Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};

const URI: &str = "file:///project/main.kh";
fn request(id: i64, method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
}
fn note(method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","method":method,"params":params})
}
fn initialize(root: &str, profile: &str) -> Value {
    request(
        1,
        "initialize",
        json!({"rootUri":root,"initializationOptions":{"khan":{"languageProfile":profile}}}),
    )
}
fn open(uri: &str, version: i64, source: &str) -> Value {
    note(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":version,"languageId":"khan","text":source}}),
    )
}
fn formatting(id: i64, uri: &str) -> Value {
    request(
        id,
        "textDocument/formatting",
        json!({"textDocument":{"uri":uri},"options":{"tabSize":4,"insertSpaces":true}}),
    )
}
fn encode(messages: &[Value]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for message in messages {
        let body = serde_json::to_vec(message).unwrap();
        bytes.extend(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes());
        bytes.extend(body);
    }
    bytes
}
fn decode(bytes: Vec<u8>) -> Vec<Value> {
    let mut reader = Cursor::new(bytes);
    let mut messages = Vec::new();
    while reader.position() < reader.get_ref().len() as u64 {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let length: usize = line
            .trim()
            .strip_prefix("Content-Length: ")
            .unwrap()
            .parse()
            .unwrap();
        line.clear();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, "\r\n");
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        messages.push(serde_json::from_slice(&body).unwrap());
    }
    messages
}
fn run(messages: Vec<Value>, limits: &LspLimits) -> Vec<Value> {
    let mut output = Vec::new();
    serve(Cursor::new(encode(&messages)), &mut output, limits).unwrap();
    decode(output)
}
fn reply(messages: &[Value], id: i64) -> &Value {
    messages
        .iter()
        .find(|message| message.get("id") == Some(&json!(id)))
        .unwrap()
}
fn process(mut messages: Vec<Value>, directory: Option<&Path>) -> Vec<Value> {
    messages.push(request(99, "shutdown", Value::Null));
    messages.push(note("exit", Value::Null));
    let mut command = Command::new(env!("CARGO_BIN_EXE_khan"));
    command
        .args(["lsp", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(directory) = directory {
        command.current_dir(directory);
    }
    let mut child = command.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&encode(&messages))
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    decode(output.stdout)
}

#[test]
fn stdio_formatter_returns_real_profile_checked_edits_and_is_idempotent() {
    for (name, profile, source) in [
        (
            "legacy",
            LanguageProfile::Legacy,
            "# 😀 spelling\r\nfn main(){1_000 println} # tail 😀",
        ),
        (
            "row-effects-experiment-0",
            LanguageProfile::RowEffectsExperiment0,
            "word square infer {dup *} fn main() effects [host-io trap]{4 square println}",
        ),
        (
            "annotated-generics-experiment-0",
            LanguageProfile::AnnotatedGenericsExperiment0,
            "word id generic [T] where [T Copy] [T -- T] effects []{} fn main() effects [host-io trap]{42 generic.call id [i64] println}",
        ),
    ] {
        let formatted = format_source_with_profile(source, &Limits::default(), profile).unwrap();
        let output = process(
            vec![
                initialize("file:///project", name),
                open(URI, 7, source),
                formatting(2, URI),
                note(
                    "textDocument/didChange",
                    json!({"textDocument":{"uri":URI,"version":8},"contentChanges":[{"text":formatted}]}),
                ),
                formatting(3, URI),
            ],
            None,
        );
        assert_eq!(
            reply(&output, 1)["result"]["capabilities"]["documentFormattingProvider"],
            true
        );
        let edits = reply(&output, 2)["result"].as_array().unwrap();
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0]["newText"], formatted);
        assert_eq!(edits[0]["range"]["start"], json!({"line":0,"character":0}));
        let lines: Vec<_> = source.split('\n').collect();
        assert_eq!(
            edits[0]["range"]["end"],
            json!({"line":lines.len()-1,"character":lines.last().unwrap().encode_utf16().count()})
        );
        assert_eq!(reply(&output, 3)["result"], json!([]));
        let execute = |text: &str| {
            khan::eval::execute(
                &khan::compile_with_profile(text, &Limits::default(), profile).unwrap(),
                "main",
                vec![],
                &Default::default(),
            )
            .unwrap()
            .output
        };
        assert_eq!(execute(source), execute(&formatted));
    }
}

#[test]
fn formatting_ranges_end_at_exact_utf16_eof_for_all_line_endings() {
    for (source, end) in [
        ("fn main(){} #😀", json!({"line":0,"character":15})),
        ("fn main(){}\n", json!({"line":1,"character":0})),
        ("fn main(){}\r\n", json!({"line":1,"character":0})),
        ("fn main(){}\r", json!({"line":1,"character":0})),
    ] {
        let output = run(
            vec![
                initialize("file:///project", "legacy"),
                open(URI, 1, source),
                formatting(2, URI),
            ],
            &LspLimits::default(),
        );
        assert_eq!(reply(&output, 2)["result"][0]["range"]["end"], end);
    }
}

#[test]
fn formatting_rejects_invalid_unauthorized_closed_and_stale_documents() {
    let output = run(
        vec![
            initialize("file:///project", "legacy"),
            formatting(2, URI),
            formatting(3, "file:///outside/main.kh"),
            open(URI, 4, "fn main(){drop}"),
            formatting(5, URI),
            note(
                "textDocument/didChange",
                json!({"textDocument":{"uri":URI,"version":5},"contentChanges":[{"text":"fn main(){}"}]}),
            ),
            note(
                "textDocument/didChange",
                json!({"textDocument":{"uri":URI,"version":4},"contentChanges":[{"text":"fn main(){}"}]}),
            ),
            formatting(6, URI),
            note("textDocument/didClose", json!({"textDocument":{"uri":URI}})),
            formatting(7, URI),
            open(URI, 8, "fn main(){}"),
            formatting(9, URI),
        ],
        &LspLimits::default(),
    );
    for (id, code) in [
        (2, -32602),
        (3, -32602),
        (5, -32803),
        (6, -32803),
        (7, -32602),
    ] {
        assert_eq!(reply(&output, id)["error"]["code"], code);
        assert!(reply(&output, id).get("result").is_none());
    }
    assert_eq!(reply(&output, 9)["result"].as_array().unwrap().len(), 1);
}

#[test]
fn formatting_never_emits_partial_checked_profile_source() {
    for (profile, source) in [
        (
            "row-effects-experiment-0",
            "fn main() effects []{1 println}",
        ),
        (
            "annotated-generics-experiment-0",
            "word bad generic [T] where [T Copy] [T -- T] effects []{neg} fn main() effects []{}",
        ),
    ] {
        let output = run(
            vec![
                initialize("file:///project", profile),
                open(URI, 1, source),
                formatting(2, URI),
            ],
            &LspLimits::default(),
        );
        assert_eq!(reply(&output, 2)["error"]["code"], -32803);
        assert!(reply(&output, 2).get("result").is_none());
    }
}

#[test]
fn formatting_options_and_document_type_are_explicit() {
    let mut messages = vec![
        initialize("file:///project", "legacy"),
        open(URI, 1, "fn main(){}"),
    ];
    for (index, options) in [
        json!({"tabSize":8,"insertSpaces":true}),
        json!({"tabSize":4,"insertSpaces":false}),
        json!({"tabSize":4}),
        json!({"tabSize":4,"insertSpaces":true,"trimTrailingWhitespace":true}),
        json!({"tabSize":"4","insertSpaces":true}),
        Value::Null,
    ]
    .into_iter()
    .enumerate()
    {
        messages.push(request(
            index as i64 + 2,
            "textDocument/formatting",
            json!({"textDocument":{"uri":URI},"options":options}),
        ));
    }
    messages.push(note(
        "textDocument/didClose",
        json!({"textDocument":{"uri":URI}}),
    ));
    messages.push(note("textDocument/didOpen", json!({"textDocument":{"uri":URI,"version":2,"languageId":"plaintext","text":"fn main(){}"}})));
    messages.push(formatting(8, URI));
    let output = run(messages, &LspLimits::default());
    for id in 2..=8 {
        assert_eq!(reply(&output, id)["error"]["code"], -32602);
    }
}

#[test]
fn module_overlay_formatting_fails_closed_even_for_a_valid_graph() {
    let output = run(
        vec![
            request(
                1,
                "initialize",
                json!({"rootUri":"file:///project","initializationOptions":{"khan":{"rootModuleUri":URI,"modules":[{"uri":URI,"name":"app","imports":{"util":"file:///project/util.kh"}},{"uri":"file:///project/util.kh","name":"util"}]}}}),
            ),
            open(
                URI,
                1,
                "module app; use util as u; fn main(){u.answer drop}",
            ),
            formatting(2, URI),
            open(
                "file:///project/util.kh",
                1,
                "module util; pub fn answer()->i64{42}",
            ),
            formatting(3, URI),
            formatting(4, "file:///project/util.kh"),
        ],
        &LspLimits::default(),
    );
    assert!(
        output
            .iter()
            .any(|message| message.pointer("/params/diagnostics") == Some(&json!([])))
    );
    for id in 2..=4 {
        assert_eq!(reply(&output, id)["error"]["code"], -32803);
        assert!(
            reply(&output, id)["error"]["message"]
                .as_str()
                .unwrap()
                .contains("module-overlay")
        );
    }
    let output = run(
        vec![
            initialize("file:///project", "legacy"),
            open(URI, 1, "module app; fn main(){}"),
            formatting(2, URI),
        ],
        &LspLimits::default(),
    );
    assert_eq!(reply(&output, 2)["error"]["code"], -32803);
}

#[test]
fn formatting_rejects_source_growth_and_escaped_frame_exhaustion_without_edits() {
    let source = format!("# {}\nfn main(){{}}", "\"".repeat(1500));
    let limits = LspLimits {
        max_output_bytes: 2048,
        ..LspLimits::default()
    };
    let output = run(
        vec![
            initialize("file:///project", "legacy"),
            open(URI, 1, &source),
            formatting(2, URI),
        ],
        &limits,
    );
    assert_eq!(reply(&output, 2)["error"]["code"], -32803);
    assert!(reply(&output, 2).get("result").is_none());
    let source = "fn main(){}";
    let limits = LspLimits {
        frontend: Limits {
            max_source_bytes: source.len(),
            ..Limits::default()
        },
        ..LspLimits::default()
    };
    let output = run(
        vec![
            initialize("file:///project", "legacy"),
            open(URI, 1, source),
            formatting(2, URI),
        ],
        &limits,
    );
    assert_eq!(reply(&output, 2)["error"]["code"], -32803);
}

#[test]
fn stdio_formatting_uses_open_memory_and_leaves_disk_and_artifacts_unchanged() {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let root = std::env::temp_dir().join(format!(
        "khan-formatting-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&root).unwrap();
    let disk = root.join("main.kh");
    let disk_source = "fn main(){99 println}";
    fs::write(&disk, disk_source).unwrap();
    let root_uri = format!("file://{}", root.display());
    let uri = format!("{root_uri}/main.kh");
    let output = process(
        vec![
            initialize(&root_uri, "legacy"),
            open(&uri, 1, "fn main(){42 println}"),
            formatting(2, &uri),
        ],
        Some(&root),
    );
    let formatted = reply(&output, 2)["result"][0]["newText"].as_str().unwrap();
    assert_eq!(
        khan::eval::execute(
            &khan::compile(formatted).unwrap(),
            "main",
            vec![],
            &Default::default()
        )
        .unwrap()
        .output,
        "42\n"
    );
    assert_eq!(fs::read_to_string(&disk).unwrap(), disk_source);
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    fs::remove_file(disk).unwrap();
    fs::remove_dir(root).unwrap();
}
