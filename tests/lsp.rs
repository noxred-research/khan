use khan::lsp::{LspLimits, serve};
use serde_json::{Value, json};
use std::io::{BufRead, Cursor, Read};

fn frame(value: &Value) -> Vec<u8> {
    raw_frame(&serde_json::to_vec(value).unwrap())
}
fn raw_frame(body: &[u8]) -> Vec<u8> {
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend(body);
    out
}
fn decode(bytes: Vec<u8>) -> Vec<Value> {
    let mut reader = Cursor::new(bytes);
    let mut values = vec![];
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
        values.push(serde_json::from_slice(&body).unwrap());
    }
    values
}
fn request(id: i64, method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
}
fn note(method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","method":method,"params":params})
}
fn init() -> Value {
    request(1, "initialize", json!({"rootUri":"file:///project"}))
}
fn open(uri: &str, version: i64, text: &str) -> Value {
    note(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"languageId":"khan","version":version,"text":text}}),
    )
}
fn query(id: i64, method: &str, line: u32, character: u32) -> Value {
    request(
        id,
        method,
        json!({"textDocument":{"uri":"file:///project/main.kh"},"position":{"line":line,"character":character}}),
    )
}
fn session(messages: Vec<Value>) -> Vec<Value> {
    run(messages, &LspLimits::default())
}
fn run(messages: Vec<Value>, limits: &LspLimits) -> Vec<Value> {
    let input: Vec<u8> = messages.iter().flat_map(frame).collect();
    let mut output = vec![];
    serve(Cursor::new(input), &mut output, limits).unwrap();
    decode(output)
}
#[test]
fn lifecycle_and_real_stack_diagnostics_over_stdio() {
    let output = session(vec![
        init(),
        open("file:///project/main.kh", 1, "fn main(){ drop }"),
        request(2, "shutdown", Value::Null),
        note("exit", Value::Null),
    ]);
    assert_eq!(
        output[0]["result"]["capabilities"]["textDocumentSync"]["change"],
        1
    );
    assert_eq!(output[1]["params"]["diagnostics"][0]["code"], "E0204");
    assert!(
        output[1]["params"]["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("before:")
    );
    assert_eq!(output[2]["id"], 2);
    assert_eq!(output[2]["result"], Value::Null);
}
#[test]
fn source_symbols_resolve_declarations_calls_hover_and_completion() {
    let text = "# 😀 comment\nfn answer()->i64{42}\nfn main(){answer drop}";
    let output = session(vec![
        init(),
        open("file:///project/main.kh", 1, text),
        query(2, "textDocument/definition", 2, 12),
        query(3, "textDocument/hover", 2, 12),
        query(4, "textDocument/completion", 2, 16),
        request(
            5,
            "textDocument/documentSymbol",
            json!({"textDocument":{"uri":"file:///project/main.kh"}}),
        ),
    ]);
    assert_eq!(output[2]["result"]["uri"], "file:///project/main.kh");
    assert_eq!(
        output[2]["result"]["range"]["start"],
        json!({"line":1,"character":3})
    );
    assert!(
        output[3]["result"]["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("answer [ -- i64]")
    );
    assert_eq!(output[4]["result"][0]["label"], "answer");
    assert_eq!(output[5]["result"].as_array().unwrap().len(), 2);
}
#[test]
fn compiler_ownership_error_is_reported_with_original_range() {
    let text =
        "fn use(in a Buffer<i64>,inout b Buffer<i64>){} fn main(){2 buffer.new let b b b use}";
    let expected = khan::compile(text).unwrap_err();
    let output = session(vec![init(), open("file:///project/main.kh", 1, text)]);
    assert_eq!(output[1]["params"]["diagnostics"][0]["code"], expected.code);
    assert_eq!(
        output[1]["params"]["diagnostics"][0]["message"],
        expected.message
    );
    assert_eq!(
        output[1]["params"]["diagnostics"][0]["range"]["start"]["character"],
        expected.span.start
    );
}
#[test]
fn full_changes_versions_invalid_text_and_close_never_return_stale_symbols() {
    let change = |version, text: &str| {
        note(
            "textDocument/didChange",
            json!({"textDocument":{"uri":"file:///project/main.kh","version":version},"contentChanges":[{"text":text}]}),
        )
    };
    let output = session(vec![
        init(),
        open("file:///project/main.kh", 4, "fn main(){}"),
        change(3, "fn main(){drop}"),
        query(2, "textDocument/completion", 0, 0),
        change(5, "fn main(){drop}"),
        query(3, "textDocument/completion", 0, 0),
        change(6, "fn main(){}"),
        query(4, "textDocument/completion", 0, 0),
        note(
            "textDocument/didClose",
            json!({"textDocument":{"uri":"file:///project/main.kh"}}),
        ),
        query(5, "textDocument/completion", 0, 0),
    ]);
    assert_eq!(output[2]["params"]["diagnostics"][0]["code"], "LSP0001");
    assert_eq!(output[3]["result"], json!([]));
    assert_eq!(output[4]["params"]["diagnostics"][0]["code"], "E0204");
    assert_eq!(output[5]["result"], json!([]));
    assert_eq!(output[7]["result"][0]["label"], "main");
    assert_eq!(output[8]["params"]["diagnostics"], json!([]));
    assert_eq!(output[9]["error"]["code"], -32602);
}
#[test]
fn normalized_root_grants_and_positions_are_enforced() {
    let output = session(vec![
        init(),
        open("file:///other/main.kh", 1, "fn main(){}"),
        open("file:///project/../main.kh", 1, "fn main(){}"),
        open("file:///project/main.kh", 1, "# 😀\nfn main(){}"),
        query(2, "textDocument/hover", 0, 3),
        query(3, "textDocument/hover", 8, 0),
        query(4, "textDocument/hover", 1, 99),
        query(5, "textDocument/hover", 0, 4),
    ]);
    assert_eq!(output[1]["method"], "window/logMessage");
    assert_eq!(output[2]["method"], "window/logMessage");
    assert_eq!(output[4]["error"]["code"], -32602);
    assert_eq!(output[5]["error"]["code"], -32602);
    assert_eq!(output[6]["error"]["code"], -32602);
    assert_eq!(output[7]["result"], Value::Null);
}
#[test]
fn explicit_module_overlay_preserves_visibility_and_source_identity() {
    let init = request(
        1,
        "initialize",
        json!({"rootUri":"file:///project","initializationOptions":{"khan":{"rootModuleUri":"file:///project/main.kh","modules":[{"uri":"file:///project/main.kh","name":"app","imports":{"util":"file:///project/util.kh"}},{"uri":"file:///project/util.kh","name":"util"}]}}}),
    );
    let root = "module app; use util as u; fn main(){u.answer drop}";
    let output = session(vec![
        init,
        open("file:///project/main.kh", 1, root),
        open(
            "file:///project/util.kh",
            1,
            "module util; fn secret()->i64{7} pub fn answer()->i64{42}",
        ),
        query(2, "textDocument/definition", 0, 39),
        query(3, "textDocument/completion", 0, 36),
    ]);
    assert_eq!(output[1]["params"]["diagnostics"][0]["code"], "LSP0001");
    assert_eq!(output[2]["params"]["diagnostics"], json!([]));
    assert_eq!(output[4]["result"]["uri"], "file:///project/util.kh");
    let labels: Vec<_> = output[5]["result"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["label"].as_str().unwrap())
        .collect();
    assert!(labels.contains(&"u.answer"));
    assert!(!labels.contains(&"u.secret"));
}
#[test]
fn malformed_json_unknown_notifications_and_request_errors_are_stable() {
    let mut input = raw_frame(br#"{"jsonrpc":"2.0","id":1,"method":"initialize",}"#);
    input.extend(raw_frame(
        br#"{"jsonrpc":"2.0","id":1,"id":2,"method":"initialize"}"#,
    ));
    input.extend(frame(&request(3, "anything", Value::Null)));
    input.extend(frame(&init()));
    input.extend(frame(&note("unknown/notification", json!({}))));
    input.extend(frame(&request(4, "unknown/request", json!({}))));
    let mut output = vec![];
    serve(Cursor::new(input), &mut output, &LspLimits::default()).unwrap();
    let output = decode(output);
    assert_eq!(output.len(), 5);
    assert_eq!(output[0]["error"]["code"], -32700);
    assert_eq!(output[1]["error"]["code"], -32700);
    assert_eq!(output[2]["error"]["code"], -32002);
    assert_eq!(output[4]["error"]["code"], -32601);
}
#[test]
fn framing_limits_truncation_and_exit_are_bounded() {
    for bytes in [
        b"Content-Length: 999999999\r\n\r\n".as_slice(),
        b"Content-Length: 2\r\nContent-Length: 2\r\n\r\n{}",
        b"Content-Length: 3\r\n\r\n{}",
        b"Content-Length: x\r\n\r\n{}",
        b"Content-Length: 2\n\n{}",
    ] {
        assert!(serve(Cursor::new(bytes), Vec::new(), &LspLimits::default()).is_err());
    }
    let limits = LspLimits {
        max_header_bytes: 8,
        ..LspLimits::default()
    };
    assert!(serve(Cursor::new(frame(&init())), Vec::new(), &limits).is_err());
    let limits = LspLimits {
        max_output_bytes: 8,
        ..LspLimits::default()
    };
    assert!(serve(Cursor::new(frame(&init())), Vec::new(), &limits).is_err());
    assert!(
        serve(
            Cursor::new(frame(&note("exit", Value::Null))),
            Vec::new(),
            &LspLimits::default()
        )
        .is_err()
    );
}
#[test]
fn document_and_json_budgets_are_enforced_without_old_valid_results() {
    let limits = LspLimits {
        max_documents: 1,
        ..LspLimits::default()
    };
    let output = run(
        vec![
            init(),
            open("file:///project/main.kh", 1, "fn main(){}"),
            open("file:///project/other.kh", 1, "fn main(){}"),
        ],
        &limits,
    );
    assert_eq!(output.last().unwrap()["method"], "window/logMessage");
    let limits = LspLimits {
        max_json_depth: 2,
        ..LspLimits::default()
    };
    let output = run(vec![init()], &limits);
    assert_eq!(output[0]["error"]["code"], -32700);
    let limits = LspLimits {
        max_json_tokens: 2,
        ..LspLimits::default()
    };
    let output = run(vec![init()], &limits);
    assert_eq!(output[0]["error"]["code"], -32700);
    let mut limits = LspLimits::default();
    limits.frontend.max_source_bytes = 12;
    let output = run(
        vec![
            init(),
            open("file:///project/main.kh", 1, "fn main(){}"),
            note(
                "textDocument/didChange",
                json!({"textDocument":{"uri":"file:///project/main.kh","version":2},"contentChanges":[{"text":"fn main(){42 drop}"}]}),
            ),
            query(2, "textDocument/completion", 0, 0),
        ],
        &limits,
    );
    assert_eq!(output.last().unwrap()["result"], json!([]));
}
#[test]
fn utf16_diagnostic_spans_and_incremental_rejection_are_explicit() {
    let output = session(vec![
        init(),
        open("file:///project/main.kh", 1, "fn main(){😀}"),
        note(
            "textDocument/didChange",
            json!({"textDocument":{"uri":"file:///project/main.kh","version":2},"contentChanges":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}},"text":"x"}]}),
        ),
    ]);
    let diagnostic = &output[1]["params"]["diagnostics"][0];
    assert_eq!(diagnostic["code"], "E0002");
    assert_eq!(diagnostic["range"]["start"]["character"], 10);
    assert_eq!(diagnostic["range"]["end"]["character"], 12);
    assert_eq!(output[2]["params"]["version"], 2);
    assert_eq!(output[2]["params"]["diagnostics"][0]["code"], "LSP0001");
}
#[test]
fn crlf_and_cr_line_endings_use_lsp_line_positions() {
    for text in [
        "fn answer()->i64{42}\rfn main(){answer drop}",
        "fn answer()->i64{42}\r\nfn main(){answer drop}",
    ] {
        let output = session(vec![
            init(),
            open("file:///project/main.kh", 1, text),
            query(2, "textDocument/definition", 1, 12),
        ]);
        assert_eq!(
            output[2]["result"]["range"]["start"],
            json!({"line":0,"character":3})
        );
    }
}
#[test]
fn completion_marks_bounded_partial_results_instead_of_allocating_all_candidates() {
    let text = (0..16)
        .map(|i| format!("fn function_with_a_long_descriptive_name_{i}(){{}}\n"))
        .collect::<String>();
    let limits = LspLimits {
        max_output_bytes: 600,
        ..LspLimits::default()
    };
    let output = run(
        vec![
            init(),
            open("file:///project/main.kh", 1, &text),
            query(2, "textDocument/completion", 0, 0),
        ],
        &limits,
    );
    assert_eq!(output[2]["result"]["isIncomplete"], true);
    assert!(!output[2]["result"]["items"].as_array().unwrap().is_empty());
    assert!(serde_json::to_vec(&output[2]).unwrap().len() <= 600);
}
#[test]
fn foreign_declaration_navigation_is_analysis_only_and_keyword_is_not_a_symbol() {
    let text = "extern c fn foreign_value()->i64; fn main(){unsafe.call foreign_value drop}";
    let keyword = text.find("unsafe.call").unwrap() as u32;
    let reference = text.rfind("foreign_value").unwrap() as u32;
    let output = session(vec![
        init(),
        open("file:///project/main.kh", 1, text),
        query(2, "textDocument/definition", 0, keyword),
        query(3, "textDocument/definition", 0, reference),
    ]);
    assert_eq!(output[1]["params"]["diagnostics"], json!([]));
    assert_eq!(output[2]["result"], Value::Null);
    assert_eq!(output[3]["result"]["range"]["start"]["character"], 12);
}
#[test]
fn module_errors_publish_only_on_the_compiler_owned_source_and_close_invalidates_graph() {
    let initialize = request(
        1,
        "initialize",
        json!({"rootUri":"file:///project","initializationOptions":{"khan":{"rootModuleUri":"file:///project/main.kh","modules":[{"uri":"file:///project/main.kh","name":"app","imports":{"util":"file:///project/util.kh"}},{"uri":"file:///project/util.kh","name":"util"}]}}}),
    );
    let output = session(vec![
        initialize,
        open(
            "file:///project/main.kh",
            1,
            "module app; use util as u; fn main(){u.answer drop}",
        ),
        open(
            "file:///project/util.kh",
            1,
            "module util; pub fn answer()->i64{drop}",
        ),
        note(
            "textDocument/didChange",
            json!({"textDocument":{"uri":"file:///project/util.kh","version":2},"contentChanges":[{"text":"module util; pub fn answer()->i64{42}"}]}),
        ),
        note(
            "textDocument/didClose",
            json!({"textDocument":{"uri":"file:///project/util.kh"}}),
        ),
        query(2, "textDocument/definition", 0, 40),
    ]);
    let reports: Vec<_> = output
        .iter()
        .filter(|v| v["method"] == "textDocument/publishDiagnostics")
        .collect();
    assert_eq!(reports[1]["params"]["uri"], "file:///project/main.kh");
    assert_eq!(reports[1]["params"]["diagnostics"], json!([]));
    assert_eq!(reports[2]["params"]["uri"], "file:///project/util.kh");
    assert_eq!(reports[2]["params"]["diagnostics"][0]["code"], "E0204");
    assert_eq!(reports[6]["params"]["uri"], "file:///project/main.kh");
    assert_eq!(reports[6]["params"]["diagnostics"][0]["code"], "LSP0001");
    assert_eq!(output.last().unwrap()["result"], Value::Null);
}
