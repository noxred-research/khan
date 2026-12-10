use khan::check::LanguageProfile;
use khan::lsp::{LspLimits, serve, serve_with_profile};
use serde_json::{Value, json};
use std::io::{BufRead, Cursor, Read};

fn request(id: i64, method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
}
fn init(profile: &str) -> Value {
    request(
        1,
        "initialize",
        json!({"rootUri":"file:///project","initializationOptions":{"khan":{"languageProfile":profile}}}),
    )
}
fn open(uri: &str, text: &str) -> Value {
    json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"version":1,"text":text}}})
}
fn query(id: i64, method: &str, uri: &str, text: &str, needle: &str) -> Value {
    let byte = text.find(needle).unwrap();
    let prefix = &text[..byte];
    let line = prefix.bytes().filter(|b| *b == b'\n').count();
    let character = prefix.rsplit('\n').next().unwrap().encode_utf16().count();
    request(
        id,
        method,
        json!({"textDocument":{"uri":uri},"position":{"line":line,"character":character}}),
    )
}
fn run(messages: Vec<Value>) -> Vec<Value> {
    run_with_profile(messages, None)
}
fn run_with_profile(messages: Vec<Value>, profile: Option<LanguageProfile>) -> Vec<Value> {
    run_with_limits(messages, profile, &LspLimits::default())
}
fn run_with_limits(
    messages: Vec<Value>,
    profile: Option<LanguageProfile>,
    limits: &LspLimits,
) -> Vec<Value> {
    let mut input = Vec::new();
    for value in messages {
        let bytes = serde_json::to_vec(&value).unwrap();
        input.extend(format!("Content-Length: {}\r\n\r\n", bytes.len()).as_bytes());
        input.extend(bytes);
    }
    let mut output = Vec::new();
    if let Some(profile) = profile {
        serve_with_profile(Cursor::new(input), &mut output, limits, profile).unwrap();
    } else {
        serve(Cursor::new(input), &mut output, limits).unwrap();
    }
    let mut reader = Cursor::new(output);
    let mut result = Vec::new();
    while reader.position() < reader.get_ref().len() as u64 {
        let mut header = String::new();
        reader.read_line(&mut header).unwrap();
        let length = header
            .trim()
            .strip_prefix("Content-Length: ")
            .unwrap()
            .parse()
            .unwrap();
        header.clear();
        reader.read_line(&mut header).unwrap();
        let mut bytes = vec![0; length];
        reader.read_exact(&mut bytes).unwrap();
        result.push(serde_json::from_slice(&bytes).unwrap());
    }
    result
}
fn reply(messages: &[Value], id: i64) -> &Value {
    messages
        .iter()
        .find(|m| m.get("id") == Some(&json!(id)))
        .unwrap()
}
#[test]
fn row_effect_profile_checks_real_words_and_excludes_dead_effects() {
    let uri = "file:///project/main.kh";
    let text = "word square infer {dup *} fn main() effects [trap]{4 square drop trap 1 println}";
    let output = run(vec![
        init("row-effects-experiment-0"),
        open(uri, text),
        query(2, "textDocument/hover", uri, text, "square drop"),
    ]);
    assert_eq!(
        reply(&output, 1)["result"]["serverInfo"]["languageProfile"],
        "row-effects-experiment-0"
    );
    assert_eq!(output[1]["params"]["diagnostics"], json!([]));
    assert!(
        reply(&output, 2)["result"]["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("square")
    );
    let invalid = run(vec![
        init("row-effects-experiment-0"),
        open(uri, "fn main() effects []{1 println}"),
    ]);
    assert_eq!(invalid[1]["params"]["diagnostics"][0]["code"], "EF002");
}
#[test]
fn original_generic_templates_binders_and_calls_are_source_symbols() {
    let uri = "file:///project/main.kh";
    let text = "# 😀\nword id generic [T] where [T Copy] [T -- T] effects []{}\nfn main() effects []{42 generic.call id [i64] drop}";
    let output = run(vec![
        init("annotated-generics-experiment-0"),
        open(uri, text),
        query(2, "textDocument/definition", uri, text, "id [i64]"),
        query(3, "textDocument/hover", uri, text, "id [i64]"),
        query(4, "textDocument/definition", uri, text, "T Copy"),
        query(5, "textDocument/hover", uri, text, "T Copy"),
        request(
            6,
            "textDocument/documentSymbol",
            json!({"textDocument":{"uri":uri}}),
        ),
        query(7, "textDocument/completion", uri, text, "id [i64]"),
    ]);
    assert_eq!(output[1]["params"]["diagnostics"], json!([]));
    assert_eq!(
        reply(&output, 2)["result"]["range"]["start"],
        json!({"line":1,"character":5})
    );
    assert!(
        reply(&output, 3)["result"]["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("T Copy")
    );
    assert_eq!(
        reply(&output, 4)["result"]["range"]["start"],
        json!({"line":1,"character":17})
    );
    assert_eq!(reply(&output, 5)["result"]["contents"]["value"], "T: Copy");
    let names: Vec<_> = reply(&output, 6)["result"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["id", "main"]);
    assert_eq!(reply(&output, 7)["result"][0]["label"], "id");
    assert!(!serde_json::to_string(&output).unwrap().contains("__kg_"));
}
#[test]
fn unused_invalid_generic_body_reports_the_original_document() {
    let uri = "file:///project/main.kh";
    let source =
        "word bad generic [T] where [T Copy] [T -- T] effects []{neg} fn main() effects []{}";
    let expected = khan::compile_with_profile(
        source,
        &Default::default(),
        khan::check::LanguageProfile::AnnotatedGenericsExperiment0,
    )
    .unwrap_err();
    let output = run(vec![
        init("annotated-generics-experiment-0"),
        open(uri, source),
    ]);
    assert_eq!(output[1]["params"]["diagnostics"][0]["code"], expected.code);
    assert_eq!(output[1]["params"]["uri"], uri);
    assert_eq!(
        output[1]["params"]["diagnostics"][0]["range"]["start"]["character"],
        expected.span.start
    );
}
#[test]
fn invalid_initialization_is_atomic_and_profiles_cannot_change() {
    for options in [
        json!({"languageProfile":"unknown"}),
        json!({"languageProfile":false}),
        json!({"languageProfile":"legacy","extra":true}),
        json!({"languageProfile":"legacy","modules":[]}),
    ] {
        let output = run(vec![
            request(
                1,
                "initialize",
                json!({"rootUri":"file:///project","initializationOptions":{"khan":options}}),
            ),
            init("row-effects-experiment-0"),
            request(
                3,
                "initialize",
                json!({"rootUri":"file:///project","initializationOptions":{"khan":{"languageProfile":"legacy"}}}),
            ),
        ]);
        assert_eq!(reply(&output, 1)["error"]["code"], -32602);
        assert!(output[1].get("result").is_some());
        assert_eq!(reply(&output, 3)["error"]["code"], -32602);
    }
}
#[test]
fn named_parameters_resolve_before_callable_names() {
    let uri = "file:///project/main.kh";
    let text = "fn value(x i64)->i64 effects []{x} fn main() effects []{}";
    let output = run(vec![
        init("row-effects-experiment-0"),
        open(uri, text),
        query(2, "textDocument/definition", uri, text, "x}"),
        query(3, "textDocument/hover", uri, text, "x}"),
    ]);
    assert_eq!(
        reply(&output, 2)["result"]["range"]["start"]["character"],
        9
    );
    assert_eq!(
        reply(&output, 3)["result"]["contents"]["value"],
        "x: Copy i64"
    );
}
fn modules_init() -> Value {
    request(
        1,
        "initialize",
        json!({"rootUri":"file:///project","initializationOptions":{"khan":{
            "languageProfile":"annotated-generics-experiment-0","rootModuleUri":"file:///project/main.kh",
            "modules":[{"uri":"file:///project/main.kh","name":"app","imports":{"library":"file:///project/lib.kh"}},
                       {"uri":"file:///project/lib.kh","name":"library"}]
        }}}),
    )
}
#[test]
fn imported_generic_call_and_unused_template_navigation_use_original_uri() {
    let root =
        "module app; use library as math; fn main() effects []{7 generic.call math.id [i64] drop}";
    let library = "# 😀\nmodule library; pub word id generic [T] where [T Copy] [T -- T] effects []{} word hidden generic [U] where [U Copy] [U -- U] effects []{}";
    let uri = "file:///project/main.kh";
    let lib_uri = "file:///project/lib.kh";
    let output = run(vec![
        modules_init(),
        open(uri, root),
        open(lib_uri, library),
        query(2, "textDocument/definition", uri, root, "math.id"),
        query(3, "textDocument/hover", uri, root, "math.id"),
        query(4, "textDocument/hover", lib_uri, library, "hidden generic"),
        query(5, "textDocument/completion", uri, root, "math.id"),
    ]);
    assert!(
        output
            .iter()
            .rfind(|m| m.pointer("/params/uri") == Some(&json!(uri)))
            .unwrap()["params"]["diagnostics"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(reply(&output, 2)["result"]["uri"], lib_uri);
    assert_eq!(
        reply(&output, 2)["result"]["range"]["start"],
        json!({"line":1,"character":25})
    );
    assert!(
        reply(&output, 3)["result"]["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("T Copy")
    );
    assert!(
        reply(&output, 4)["result"]["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("U Copy")
    );
    assert!(
        reply(&output, 5)["result"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["label"] == "math.id")
    );
    assert!(!serde_json::to_string(&output).unwrap().contains("__km_"));
}
#[test]
fn unused_invalid_private_template_and_private_imports_are_not_bypassed() {
    let uri = "file:///project/main.kh";
    let lib = "file:///project/lib.kh";
    let root = "module app; use library as math; fn main() effects []{}";
    let invalid = "module library; word hidden generic [T] where [T Copy] [T -- T] effects []{neg}";
    let output = run(vec![modules_init(), open(uri, root), open(lib, invalid)]);
    let error = output
        .iter()
        .rfind(|m| m.pointer("/params/uri") == Some(&json!(lib)))
        .unwrap();
    assert!(
        !error["params"]["diagnostics"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let root = "module app; use library as math; fn main() effects [trap]{trap 7 generic.call math.hidden [i64] drop}";
    let valid = "module library; word hidden generic [T] where [T Copy] [T -- T] effects []{}";
    let output = run(vec![
        modules_init(),
        open(uri, root),
        open(lib, valid),
        query(2, "textDocument/definition", uri, root, "math.hidden"),
    ]);
    let error = output
        .iter()
        .rfind(|m| m.pointer("/params/uri") == Some(&json!(uri)))
        .unwrap();
    assert_eq!(error["params"]["diagnostics"][0]["code"], "M004");
    assert_eq!(reply(&output, 2)["result"], Value::Null);
}
#[test]
fn branch_local_bindings_do_not_escape_into_sibling_navigation() {
    let uri = "file:///project/main.kh";
    let text = "fn value(x i64)->i64 effects []{true if{1 let y y}else{x}} fn main() effects []{}";
    let output = run(vec![
        init("row-effects-experiment-0"),
        open(uri, text),
        query(2, "textDocument/definition", uri, text, "x}}"),
        query(3, "textDocument/definition", uri, text, "y}else"),
    ]);
    assert_eq!(
        reply(&output, 2)["result"]["range"]["start"]["character"],
        9
    );
    assert_eq!(
        reply(&output, 3)["result"]["range"]["start"]["character"],
        46
    );
}
#[test]
fn explicit_server_profile_pin_rejects_conflict_and_defaults_to_the_pin() {
    let uri = "file:///project/main.kh";
    let text = "word id generic [T] where [T Copy] [T -- T] effects []{} fn main() effects []{1 generic.call id [i64] drop}";
    let output = run_with_profile(
        vec![
            init("legacy"),
            request(2, "initialize", json!({"rootUri":"file:///project"})),
            open(uri, text),
        ],
        Some(LanguageProfile::AnnotatedGenericsExperiment0),
    );
    assert_eq!(reply(&output, 1)["error"]["code"], -32602);
    assert_eq!(
        reply(&output, 2)["result"]["serverInfo"]["languageProfile"],
        "annotated-generics-experiment-0"
    );
    assert_eq!(output[2]["params"]["diagnostics"], json!([]));
}
#[test]
fn generic_calls_inside_unused_templates_resolve_without_an_instance() {
    let uri = "file:///project/main.kh";
    let text = "word id generic [T] where [T Copy] [T -- T] effects []{}\nword unused generic [U] where [U Copy] [U -- U] effects []{generic.call id [U]}\nfn main() effects []{}";
    let output = run(vec![
        init("annotated-generics-experiment-0"),
        open(uri, text),
        query(2, "textDocument/definition", uri, text, "id [U]"),
        query(3, "textDocument/definition", uri, text, "U]}\n"),
    ]);
    assert_eq!(
        reply(&output, 2)["result"]["range"]["start"],
        json!({"line":0,"character":5})
    );
    assert_eq!(
        reply(&output, 3)["result"]["range"]["start"],
        json!({"line":1,"character":21})
    );
}
#[test]
fn generic_ground_failure_has_original_call_span_without_generated_symbols() {
    let uri = "file:///project/main.kh";
    let text = "word id generic [T] where [T Copy] [T -- T] effects []{}\nfn main() effects []{1 generic.call id [bool] drop}";
    let output = run(vec![
        init("annotated-generics-experiment-0"),
        open(uri, text),
    ]);
    let d = &output[1]["params"]["diagnostics"][0];
    assert_eq!(d["code"], "E0205");
    assert_eq!(d["range"]["start"], json!({"line":1,"character":23}));
    assert!(
        !d["message"].as_str().unwrap().contains("__kg_"),
        "{}",
        d["message"]
    );
}
#[test]
fn profile_override_notifications_do_not_reinterpret_an_open_document() {
    let uri = "file:///project/main.kh";
    let text = "word id generic [T] where [T Copy] [T -- T] effects []{} fn main() effects []{}";
    let change = |version, extra: Value| json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":uri,"version":version,"languageProfile":extra},"contentChanges":[{"text":"fn main(){}"}]}});
    let output = run(vec![
        init("annotated-generics-experiment-0"),
        open(uri, text),
        change(2, json!("legacy")),
        query(2, "textDocument/hover", uri, text, "id generic"),
        json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":uri,"version":3},"contentChanges":[{"text":text}]}}),
        query(3, "textDocument/hover", uri, text, "id generic"),
    ]);
    assert_eq!(reply(&output, 2)["result"], Value::Null);
    assert!(
        reply(&output, 3)["result"]["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("T Copy")
    );
    assert!(output.iter().any(|m| {
        m["method"] == "window/logMessage"
            && m["params"]["message"]
                .as_str()
                .unwrap()
                .contains("immutable")
    }));
}
#[test]
fn symbol_name_and_signature_output_budgets_are_enforced() {
    let uri = "file:///project/main.kh";
    let name = "a".repeat(257);
    let source = format!("fn {name}(){{}} fn main(){{}}");
    let output = run(vec![
        request(1, "initialize", json!({"rootUri":"file:///project"})),
        open(uri, &source),
        request(
            2,
            "textDocument/documentSymbol",
            json!({"textDocument":{"uri":uri}}),
        ),
    ]);
    assert_eq!(output[1]["params"]["diagnostics"], json!([]));
    assert!(
        reply(&output, 2)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("name budget")
    );
    let inputs = std::iter::repeat_n("i64", 128)
        .collect::<Vec<_>>()
        .join(" ");
    let source =
        format!("word large [{inputs} -- {inputs}] effects []{{}} fn main() effects []{{}}");
    let output = run_with_limits(
        vec![
            init("row-effects-experiment-0"),
            open(uri, &source),
            query(2, "textDocument/completion", uri, &source, "large"),
            query(3, "textDocument/hover", uri, &source, "large"),
        ],
        None,
        &LspLimits {
            max_output_bytes: 600,
            ..Default::default()
        },
    );
    assert_eq!(reply(&output, 2)["result"]["isIncomplete"], true);
    assert_eq!(reply(&output, 2)["result"]["items"], json!([]));
    assert!(
        reply(&output, 3)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("output budget")
    );
}
#[test]
fn malformed_and_per_module_profile_options_do_not_grant_authority() {
    for options in [
        json!(null),
        json!(false),
        json!({"languageProfile":"legacy","rootModuleUri":"file:///project/main.kh","modules":[{"uri":"file:///project/main.kh","name":"app","languageProfile":"annotated-generics-experiment-0"}]}),
    ] {
        let output = run(vec![
            request(
                1,
                "initialize",
                json!({"rootUri":"file:///project","initializationOptions":{"khan":options}}),
            ),
            request(2, "initialize", json!({"rootUri":"file:///project"})),
            open("file:///project/main.kh", "fn main(){}"),
        ]);
        assert_eq!(reply(&output, 1)["error"]["code"], -32602);
        assert_eq!(
            reply(&output, 2)["result"]["serverInfo"]["languageProfile"],
            "legacy"
        );
        assert_eq!(output[2]["params"]["diagnostics"], json!([]));
    }
}
#[test]
fn experimental_sessions_use_real_unreachable_resource_validation() {
    let uri = "file:///project/main.kh";
    for (name, profile) in [
        (
            "row-effects-experiment-0",
            LanguageProfile::RowEffectsExperiment0,
        ),
        (
            "annotated-generics-experiment-0",
            LanguageProfile::AnnotatedGenericsExperiment0,
        ),
    ] {
        let source =
            "fn main() effects [allocation trap]{1 buffer.new let b trap b buffer.len drop}";
        let output = run(vec![init(name), open(uri, source)]);
        assert_eq!(output[1]["params"]["diagnostics"], json!([]));
        let source = "fn main() effects [allocation trap]{1 buffer.new let b b buffer.drop trap b buffer.len drop}";
        let expected =
            khan::compile_with_profile(source, &Default::default(), profile).unwrap_err();
        let output = run(vec![init(name), open(uri, source)]);
        assert_eq!(output[1]["params"]["diagnostics"][0]["code"], expected.code);
        assert_eq!(
            output[1]["params"]["diagnostics"][0]["range"]["start"]["character"],
            expected.span.start
        );
    }
}
#[test]
fn completion_and_navigation_work_budgets_cover_actions_after_catalog_creation() {
    let root_uri = "file:///project/main.kh";
    let library_uri = "file:///project/lib.kh";
    let mut root = "module app; ".to_owned();
    for i in 0..100 {
        root.push_str(&format!("use lib as alias{i}; "));
    }
    root.push_str("fn zzzzz(){} fn main(){}");
    let mut library = "module lib; ".to_owned();
    for i in 0..100 {
        library.push_str(&format!("pub fn item_{i}(){{}} "));
    }
    let initialize = request(
        1,
        "initialize",
        json!({"rootUri":"file:///project","initializationOptions":{"khan":{"rootModuleUri":root_uri,"modules":[{"uri":root_uri,"name":"app","imports":{"lib":library_uri}},{"uri":library_uri,"name":"lib"}]}}}),
    );
    let byte = root.find("zzzzz").unwrap() + 5;
    let messages = vec![
        initialize,
        open(root_uri, &root),
        open(library_uri, &library),
        request(
            2,
            "textDocument/hover",
            json!({"textDocument":{"uri":root_uri},"position":{"line":0,"character":byte-1}}),
        ),
        request(
            3,
            "textDocument/completion",
            json!({"textDocument":{"uri":root_uri},"position":{"line":0,"character":byte}}),
        ),
    ];
    let output = run_with_limits(
        messages,
        None,
        &LspLimits {
            frontend: khan::Limits {
                max_steps: 25000,
                ..Default::default()
            },
            ..Default::default()
        },
    );
    let clean = output
        .iter()
        .rfind(|m| m.pointer("/params/uri") == Some(&json!(root_uri)))
        .unwrap();
    assert_eq!(clean["params"]["diagnostics"], json!([]));
    assert!(
        reply(&output, 2)["result"]["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("zzzzz"),
        "catalog must fit this budget before completion scans imported names"
    );
    assert!(
        reply(&output, 3)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("work budget")
    );
}
