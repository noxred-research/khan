use khan::lsp::{LspLimits, serve};
use serde_json::{Value, json};
use std::io::{BufRead, Cursor, Read};

const URI: &str = "file:///project/main.kh";
fn request(id: i64, method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
}
fn init() -> Value {
    request(
        1,
        "initialize",
        json!({"rootUri":"file:///project","capabilities":action_capabilities()}),
    )
}
fn action_capabilities() -> Value {
    json!({"textDocument":{"codeAction":{"codeActionLiteralSupport":{"codeActionKind":{"valueSet":["quickfix"]}}}},"workspace":{"workspaceEdit":{"documentChanges":true}}})
}
fn open(uri: &str, version: i64, text: &str) -> Value {
    json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"version":version,"text":text}}})
}
fn change(version: i64, text: &str) -> Value {
    json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":URI,"version":version},"contentChanges":[{"text":text}]}})
}
fn actions(id: i64, uri: &str, range: Value, diagnostics: Vec<Value>) -> Value {
    request(
        id,
        "textDocument/codeAction",
        json!({"textDocument":{"uri":uri},"range":range,"context":{"diagnostics":diagnostics}}),
    )
}
fn session(messages: Vec<Value>) -> Vec<Value> {
    run(messages, &LspLimits::default())
}
fn run(messages: Vec<Value>, limits: &LspLimits) -> Vec<Value> {
    let mut input = Vec::new();
    for message in messages {
        let body = serde_json::to_vec(&message).unwrap();
        input.extend(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes());
        input.extend(body);
    }
    let mut output = Vec::new();
    serve(Cursor::new(input), &mut output, limits).unwrap();
    let mut reader = Cursor::new(output);
    let mut messages = Vec::new();
    while reader.position() < reader.get_ref().len() as u64 {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let size = line
            .trim()
            .strip_prefix("Content-Length: ")
            .unwrap()
            .parse()
            .unwrap();
        line.clear();
        reader.read_line(&mut line).unwrap();
        let mut body = vec![0; size];
        reader.read_exact(&mut body).unwrap();
        messages.push(serde_json::from_slice(&body).unwrap());
    }
    messages
}
fn response(messages: &[Value], id: i64) -> &Value {
    messages.iter().find(|m| m["id"] == id).unwrap()
}
fn point(line: u32, character: u32) -> Value {
    json!({"start":{"line":line,"character":character},"end":{"line":line,"character":character}})
}

#[test]
fn publishes_independent_errors_instead_of_stopping_at_the_first() {
    let output = session(vec![
        init(),
        open(URI, 1, "fn one(){ 1e+ } fn two(){ 2e+ }"),
    ]);
    let entries = output[1]["params"]["diagnostics"].as_array().unwrap();
    assert!(entries.len() >= 2, "{entries:?}");
    assert!(entries[0]["range"]["start"] != entries[1]["range"]["start"]);
    assert!(entries.iter().all(|d| d["data"]["version"] == 1));
}

#[test]
fn safe_eof_edit_is_versioned_utf16_and_recompiles_original_source() {
    for (text, line, column) in [
        ("# 😀\r\nfn main(){", 1, 10),
        ("fn main(){\r# 😀", 1, 4),
        ("fn main(){ # 😀", 0, 15),
    ] {
        let output = session(vec![
            init(),
            open(URI, 7, text),
            actions(2, URI, point(line, column), vec![]),
        ]);
        assert_eq!(
            output[0]["result"]["capabilities"]["codeActionProvider"]["codeActionKinds"],
            json!(["quickfix"])
        );
        let action = &response(&output, 2)["result"][0];
        let edit = &action["edit"]["documentChanges"][0];
        assert_eq!(edit["textDocument"], json!({"uri":URI,"version":7}));
        assert_eq!(edit["edits"][0]["range"], point(line, column));
        let repaired = format!("{text}{}", edit["edits"][0]["newText"].as_str().unwrap());
        khan::compile(&repaired).unwrap();
        assert!(khan::compile(text).is_err());
    }
}

#[test]
fn stale_forged_and_other_document_diagnostics_never_grant_an_edit() {
    let source = "fn main(){";
    let published =
        session(vec![init(), open(URI, 1, source)])[1]["params"]["diagnostics"][0].clone();
    let mut forged = published.clone();
    forged["data"]["snapshotSha256"] = json!("forged");
    let mut other = published.clone();
    other["data"]["uri"] = json!("file:///project/other.kh");
    let mut wrong_index = published.clone();
    wrong_index["data"]["index"] = json!(99);
    let mut wrong_range = published.clone();
    wrong_range["range"] = point(0, 0);
    let output = session(vec![
        init(),
        open(URI, 1, source),
        actions(2, URI, point(0, 10), vec![published.clone()]),
        actions(3, URI, point(0, 10), vec![forged]),
        actions(4, URI, point(0, 10), vec![other]),
        actions(7, URI, point(0, 10), vec![wrong_index]),
        actions(8, URI, point(0, 10), vec![wrong_range]),
        change(2, source),
        actions(5, URI, point(0, 10), vec![published]),
        actions(6, URI, point(0, 0), vec![]),
    ]);
    assert_eq!(response(&output, 2)["result"].as_array().unwrap().len(), 1);
    for id in 3..=6 {
        assert_eq!(response(&output, id)["result"], json!([]));
    }
    for id in [7, 8] {
        assert_eq!(response(&output, id)["result"], json!([]));
    }
}

#[test]
fn invalidated_and_closed_documents_cannot_supply_fixits() {
    let output = session(vec![
        init(),
        open(URI, 4, "fn main(){"),
        change(3, "fn main(){"),
        actions(2, URI, point(0, 10), vec![]),
        json!({"jsonrpc":"2.0","method":"textDocument/didClose","params":{"textDocument":{"uri":URI}}}),
        actions(3, URI, point(0, 10), vec![]),
    ]);
    assert_eq!(response(&output, 2)["result"], json!([]));
    assert_eq!(response(&output, 3)["error"]["code"], -32602);
}

fn modules_init() -> Value {
    request(
        1,
        "initialize",
        json!({"rootUri":"file:///project","capabilities":action_capabilities(),"initializationOptions":{"khan":{"rootModuleUri":URI,"modules":[{"uri":URI,"name":"app","imports":{"library":"file:///project/lib.kh"}},{"uri":"file:///project/lib.kh","name":"library"}]}}}),
    )
}
fn last_diagnostics<'a>(messages: &'a [Value], uri: &str) -> &'a Vec<Value> {
    messages
        .iter()
        .rev()
        .find(|m| m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == uri)
        .unwrap()["params"]["diagnostics"]
        .as_array()
        .unwrap()
}

#[test]
fn granted_overlay_reports_each_broken_source_in_its_original_coordinates() {
    let root = "module app; fn first(){1e+} fn main(){2e+}";
    let library = "module library; pub fn a(){3e+} pub fn b(){4e+}";
    let output = session(vec![
        modules_init(),
        open(URI, 4, root),
        open("file:///project/lib.kh", 9, library),
    ]);
    for (uri, source, version) in [(URI, root, 4), ("file:///project/lib.kh", library, 9)] {
        let entries = last_diagnostics(&output, uri);
        assert_eq!(entries.len(), 2, "{entries:?}");
        for d in entries {
            assert_eq!(d["data"]["uri"], uri);
            assert_eq!(d["data"]["version"], version);
            assert!(d["data"]["byteKey"]["end"].as_u64().unwrap() <= source.len() as u64);
        }
    }
}

#[test]
fn module_eof_actions_use_actual_grant_and_do_not_need_a_checked_graph() {
    let root = "module app; fn main(){";
    let output = session(vec![
        modules_init(),
        open(URI, 3, root),
        actions(2, URI, point(0, root.len() as u32), vec![]),
    ]);
    let edit = &response(&output, 2)["result"][0]["edit"]["documentChanges"][0];
    assert_eq!(edit["textDocument"], json!({"uri":URI,"version":3}));
    assert_eq!(edit["edits"][0]["newText"], "}");
    // A module-looking prefix in an ungranted document grants no module grammar.
    let standalone = session(vec![
        init(),
        open(URI, 3, root),
        actions(2, URI, point(0, root.len() as u32), vec![]),
    ]);
    assert_eq!(response(&standalone, 2)["result"], json!([]));
}

#[test]
fn module_name_and_unauthorized_routes_are_not_hidden_by_recovery() {
    for root in [
        "module impostor; fn main(){}",
        "module app; use forbidden as x; fn main(){}",
    ] {
        let output = session(vec![
            modules_init(),
            open(URI, 1, root),
            open(
                "file:///project/lib.kh",
                1,
                "module library; pub fn answer()->i64{42}",
            ),
        ]);
        let entries = last_diagnostics(&output, URI);
        assert!(!entries.is_empty());
        assert!(entries.iter().all(|d| d["data"]["uri"] == URI));
        assert!(
            !entries.iter().any(|d| d["code"] == "LSP0001"),
            "actual module checks must survive: {entries:?}"
        );
    }
}

#[test]
fn compiler_foreign_export_visibility_still_uses_the_strict_graph() {
    let root = "module app; use library as x; fn main(){x.foreign_value drop}";
    let library = "module library; extern c fn foreign_value()->i64;";
    let output = session(vec![
        modules_init(),
        open(URI, 1, root),
        open("file:///project/lib.kh", 1, library),
    ]);
    let entries = last_diagnostics(&output, URI);
    assert!(
        !entries.is_empty(),
        "foreign declarations must not become module-callable"
    );
    assert!(entries.iter().all(|d| d["data"]["uri"] == URI));
}

#[test]
fn recovery_limits_fail_closed_before_actions_or_graph_semantic_checks() {
    let mut limits = LspLimits::default();
    limits.recovery.max_work = 1;
    let output = run(
        vec![
            init(),
            open(URI, 1, "fn main(){"),
            actions(2, URI, point(0, 10), vec![]),
        ],
        &limits,
    );
    assert!(
        last_diagnostics(&output, URI)
            .iter()
            .any(|d| d["code"] == "R900")
    );
    assert_eq!(response(&output, 2)["result"], json!([]));
    limits.recovery.max_work = 1024;
    let output = run(
        vec![
            modules_init(),
            open(URI, 1, "module app; fn main(){drop}"),
            open("file:///project/lib.kh", 1, "module library; fn a(){}"),
        ],
        &limits,
    );
    assert_eq!(last_diagnostics(&output, URI)[0]["code"], "R900");
    limits.recovery.max_work = 4_000_000;
    limits.recovery.max_diagnostics = 2;
    let output = run(
        vec![
            init(),
            open(URI, 1, "fn a(){1e+} fn b(){2e+} fn main(){3e+}"),
        ],
        &limits,
    );
    assert_eq!(last_diagnostics(&output, URI).len(), 2);
    assert!(
        last_diagnostics(&output, URI)
            .iter()
            .any(|d| d["code"] == "R900")
    );
}

#[test]
fn rejected_module_grants_never_allow_code_actions() {
    let invalid = request(
        1,
        "initialize",
        json!({"rootUri":"file:///project","initializationOptions":{"khan":{"rootModuleUri":URI,"modules":[{"uri":URI,"name":"app","imports":{"bad":"file:///outside/lib.kh"}}]}}}),
    );
    let output = session(vec![
        invalid,
        open(URI, 1, "module app; fn main(){"),
        actions(2, URI, point(0, 22), vec![]),
    ]);
    assert_eq!(response(&output, 1)["error"]["code"], -32602);
    assert_eq!(response(&output, 2)["error"]["code"], -32002);
}

#[test]
fn versioned_action_applied_as_full_change_clears_errors_and_fixits() {
    let output = session(vec![
        init(),
        open(URI, 11, "fn main(){"),
        actions(2, URI, point(0, 10), vec![]),
        change(12, "fn main(){}"),
        actions(3, URI, point(0, 11), vec![]),
        actions(4, "file:///outside/main.kh", point(0, 0), vec![]),
    ]);
    assert_eq!(
        response(&output, 2)["result"][0]["edit"]["documentChanges"][0]["textDocument"]["version"],
        11
    );
    assert!(last_diagnostics(&output, URI).is_empty());
    assert_eq!(response(&output, 3)["result"], json!([]));
    assert_eq!(response(&output, 4)["error"]["code"], -32602);
}

#[test]
fn clients_without_literal_or_versioned_edit_support_receive_no_quickfixes() {
    let mut no_literal = action_capabilities();
    no_literal["textDocument"]["codeAction"]
        .as_object_mut()
        .unwrap()
        .remove("codeActionLiteralSupport");
    let mut no_document_changes = action_capabilities();
    no_document_changes["workspace"]["workspaceEdit"]["documentChanges"] = json!(false);
    for capabilities in [json!({}), no_literal, no_document_changes] {
        let output = session(vec![
            request(
                1,
                "initialize",
                json!({"rootUri":"file:///project","capabilities":capabilities}),
            ),
            open(URI, 1, "fn main(){"),
            actions(2, URI, point(0, 10), vec![]),
        ]);
        assert_eq!(
            response(&output, 1)["result"]["capabilities"]["codeActionProvider"],
            false
        );
        assert_eq!(response(&output, 2)["result"], json!([]));
        assert!(!last_diagnostics(&output, URI).is_empty());
    }
}

#[test]
fn malformed_or_oversized_capability_declarations_disable_only_quickfixes() {
    let mut configurations = Vec::new();
    for value_set in [
        json!(null),
        json!(true),
        json!(["quickfix", 42]),
        json!(vec!["quickfix"; 257]),
        json!(["x".repeat(257)]),
    ] {
        let mut capabilities = action_capabilities();
        capabilities["textDocument"]["codeAction"]["codeActionLiteralSupport"]["codeActionKind"]
            ["valueSet"] = value_set;
        configurations.push(capabilities);
    }
    let mut wrong_boolean = action_capabilities();
    wrong_boolean["workspace"]["workspaceEdit"]["documentChanges"] = json!("true");
    configurations.push(wrong_boolean);
    for capabilities in configurations {
        let output = session(vec![
            request(
                1,
                "initialize",
                json!({"rootUri":"file:///project","capabilities":capabilities}),
            ),
            open(URI, 1, "fn main(){"),
            actions(2, URI, point(0, 10), vec![]),
        ]);
        assert_eq!(
            response(&output, 1)["result"]["capabilities"]["codeActionProvider"],
            false
        );
        assert_eq!(response(&output, 2)["result"], json!([]));
        assert_eq!(last_diagnostics(&output, URI)[0]["code"], "E0100");
    }
}

#[test]
fn literal_kind_fallback_and_failed_initialize_preserve_negotiation_contract() {
    for values in [json!([]), json!(["refactor"]), json!([""])] {
        let mut capabilities = action_capabilities();
        capabilities["textDocument"]["codeAction"]["codeActionLiteralSupport"]["codeActionKind"]
            ["valueSet"] = values;
        let output = session(vec![
            request(
                1,
                "initialize",
                json!({"rootUri":"file:///project","capabilities":capabilities}),
            ),
            open(URI, 1, "fn main(){"),
            actions(2, URI, point(0, 10), vec![]),
        ]);
        assert_eq!(response(&output, 2)["result"].as_array().unwrap().len(), 1);
    }
    let output = session(vec![
        request(
            1,
            "initialize",
            json!({"rootUri":"https://invalid","capabilities":action_capabilities()}),
        ),
        request(2, "initialize", json!({"rootUri":"file:///project"})),
        open(URI, 1, "fn main(){"),
        actions(3, URI, point(0, 10), vec![]),
    ]);
    assert_eq!(response(&output, 1)["error"]["code"], -32602);
    assert_eq!(
        response(&output, 2)["result"]["capabilities"]["codeActionProvider"],
        false
    );
    assert_eq!(response(&output, 3)["result"], json!([]));
}
