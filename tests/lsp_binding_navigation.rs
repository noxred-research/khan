//! Original-source binding navigation over real Content-Length LSP sessions.
//! Fixtures live in `tests/fixtures/lsp-binding-navigation/`; expected ranges
//! are derived from the fixture text, never from generated symbols.
use khan::lsp::{LspLimits, serve};
use serde_json::{Value, json};
use std::io::{BufRead, Cursor, Read};

const SHADOWING: &str = include_str!("fixtures/lsp-binding-navigation/shadowing.kh");
const GENERICS: &str = include_str!("fixtures/lsp-binding-navigation/generics.kh");
const MODULE_APP: &str = include_str!("fixtures/lsp-binding-navigation/module-app.kh");
const MODULE_UTIL: &str = include_str!("fixtures/lsp-binding-navigation/module-util.kh");
const DATA_APP: &str = include_str!("fixtures/lsp-binding-navigation/data-app.kh");
const DATA_GEOMETRY: &str = include_str!("fixtures/lsp-binding-navigation/data-geometry.kh");
const SHARED_APP: &str = include_str!("fixtures/lsp-binding-navigation/shared-app.kh");
const SHARED_DEP: &str = include_str!("fixtures/lsp-binding-navigation/shared-dep.kh");
const MAIN: &str = "file:///project/main.kh";
const UTIL: &str = "file:///project/util.kh";

fn request(id: i64, method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
}
fn note(method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","method":method,"params":params})
}
fn init(profile: &str) -> Value {
    request(
        1,
        "initialize",
        json!({"rootUri":"file:///project","initializationOptions":{"khan":{"languageProfile":profile}}}),
    )
}
fn modules_init() -> Value {
    request(
        1,
        "initialize",
        json!({"rootUri":"file:///project","initializationOptions":{"khan":{
            "rootModuleUri":MAIN,
            "modules":[{"uri":MAIN,"name":"app","imports":{"util":UTIL}},{"uri":UTIL,"name":"util"}]
        }}}),
    )
}
fn open(uri: &str, version: i64, text: &str) -> Value {
    note(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"languageId":"khan","version":version,"text":text}}),
    )
}
fn change(uri: &str, version: i64, text: &str) -> Value {
    note(
        "textDocument/didChange",
        json!({"textDocument":{"uri":uri,"version":version},"contentChanges":[{"text":text}]}),
    )
}
/// Byte offset of `delta` bytes into the `nth` occurrence of `needle`.
fn at(text: &str, needle: &str, nth: usize, delta: usize) -> usize {
    text.match_indices(needle)
        .nth(nth)
        .unwrap_or_else(|| panic!("occurrence {nth} of {needle:?} missing"))
        .0
        + delta
}
fn position(text: &str, byte: usize) -> Value {
    let prefix = &text[..byte];
    let line = prefix.bytes().filter(|b| *b == b'\n').count();
    let character = prefix.rsplit('\n').next().unwrap().encode_utf16().count();
    json!({"line":line,"character":character})
}
fn range(text: &str, byte: usize, len: usize) -> Value {
    json!({"start":position(text,byte),"end":position(text,byte+len)})
}
fn location(uri: &str, text: &str, byte: usize, len: usize) -> Value {
    json!({"uri":uri,"range":range(text,byte,len)})
}
fn references(id: i64, uri: &str, text: &str, byte: usize, include: bool) -> Value {
    request(
        id,
        "textDocument/references",
        json!({"textDocument":{"uri":uri},"position":position(text,byte),"context":{"includeDeclaration":include}}),
    )
}
fn definition(id: i64, uri: &str, text: &str, byte: usize) -> Value {
    request(
        id,
        "textDocument/definition",
        json!({"textDocument":{"uri":uri},"position":position(text,byte)}),
    )
}
fn run(messages: Vec<Value>) -> Vec<Value> {
    run_with_limits(messages, &LspLimits::default())
}
fn run_with_limits(messages: Vec<Value>, limits: &LspLimits) -> Vec<Value> {
    let mut input = Vec::new();
    for value in messages {
        let bytes = serde_json::to_vec(&value).unwrap();
        input.extend(format!("Content-Length: {}\r\n\r\n", bytes.len()).as_bytes());
        input.extend(bytes);
    }
    let mut output = Vec::new();
    serve(Cursor::new(input), &mut output, limits).unwrap();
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
fn clean(output: &[Value], uri: &str) {
    let report = output
        .iter()
        .rfind(|m| m.pointer("/params/uri") == Some(&json!(uri)))
        .unwrap();
    assert_eq!(report["params"]["diagnostics"], json!([]), "{report}");
}
/// Location arrays are compared as sets: the server orders by source then offset.
fn sorted(value: &Value) -> Vec<String> {
    let mut items: Vec<_> = value
        .as_array()
        .unwrap_or_else(|| panic!("expected a location array, got {value}"))
        .iter()
        .map(Value::to_string)
        .collect();
    items.sort();
    items
}
fn expected(locations: Vec<Value>) -> Vec<String> {
    let mut items: Vec<_> = locations.iter().map(Value::to_string).collect();
    items.sort();
    items
}

#[test]
fn parameter_references_follow_original_bindings_across_sibling_branches() {
    let text = SHADOWING;
    let x_decl = at(text, "x i64", 0, 0);
    let x_then = at(text, "x let y y", 0, 0);
    let x_else = at(text, "x 7 +", 0, 0);
    let output = run(vec![
        init("row-effects-experiment-0"),
        open(MAIN, 1, text),
        references(2, MAIN, text, x_decl, true),
        references(3, MAIN, text, x_else, false),
        definition(4, MAIN, text, x_then),
    ]);
    clean(&output, MAIN);
    assert_eq!(
        sorted(&reply(&output, 2)["result"]),
        expected(vec![
            location(MAIN, text, x_decl, 1),
            location(MAIN, text, x_then, 1),
            location(MAIN, text, x_else, 1),
        ])
    );
    assert_eq!(
        sorted(&reply(&output, 3)["result"]),
        expected(vec![
            location(MAIN, text, x_then, 1),
            location(MAIN, text, x_else, 1),
        ])
    );
    assert_eq!(reply(&output, 4)["result"], location(MAIN, text, x_decl, 1));
}

#[test]
fn sibling_branch_reuse_of_one_name_never_merges_distinct_bindings() {
    let text = SHADOWING;
    let then_decl = at(text, "let y y", 0, 4);
    let then_use = at(text, "let y y", 0, 6);
    let else_decl = at(text, "let y y", 1, 4);
    let else_use = at(text, "let y y", 1, 6);
    let output = run(vec![
        init("row-effects-experiment-0"),
        open(MAIN, 1, text),
        references(2, MAIN, text, then_use, true),
        references(3, MAIN, text, else_decl, true),
        references(4, MAIN, text, else_use, false),
        definition(5, MAIN, text, else_use),
        definition(6, MAIN, text, then_use),
    ]);
    clean(&output, MAIN);
    assert_eq!(
        sorted(&reply(&output, 2)["result"]),
        expected(vec![
            location(MAIN, text, then_decl, 1),
            location(MAIN, text, then_use, 1),
        ])
    );
    assert_eq!(
        sorted(&reply(&output, 3)["result"]),
        expected(vec![
            location(MAIN, text, else_decl, 1),
            location(MAIN, text, else_use, 1),
        ])
    );
    assert_eq!(
        sorted(&reply(&output, 4)["result"]),
        expected(vec![location(MAIN, text, else_use, 1)])
    );
    assert_eq!(
        reply(&output, 5)["result"],
        location(MAIN, text, else_decl, 1)
    );
    assert_eq!(
        reply(&output, 6)["result"],
        location(MAIN, text, then_decl, 1)
    );
}

#[test]
fn function_references_resolve_calls_and_exclude_non_symbols() {
    let text = SHADOWING;
    let declaration = at(text, "pick(x", 0, 0);
    let call = at(text, "3 pick drop", 0, 2);
    let output = run(vec![
        init("row-effects-experiment-0"),
        open(MAIN, 1, text),
        references(2, MAIN, text, declaration, true),
        references(3, MAIN, text, call, false),
        // `drop` is a builtin word, `fn`/`if` are keywords and the first line is a comment.
        references(4, MAIN, text, at(text, "drop", 0, 0), true),
        references(5, MAIN, text, at(text, "fn pick", 0, 0), true),
        references(6, MAIN, text, at(text, "if{", 0, 0), true),
        references(7, MAIN, text, at(text, "comment", 0, 0), true),
        references(8, MAIN, text, at(text, "7 +", 0, 0), true),
    ]);
    clean(&output, MAIN);
    assert_eq!(
        sorted(&reply(&output, 2)["result"]),
        expected(vec![
            location(MAIN, text, declaration, 4),
            location(MAIN, text, call, 4),
        ])
    );
    assert_eq!(
        sorted(&reply(&output, 3)["result"]),
        expected(vec![location(MAIN, text, call, 4)])
    );
    for id in 4..=8 {
        assert_eq!(reply(&output, id)["result"], Value::Null, "request {id}");
    }
}

#[test]
fn generic_template_calls_and_binders_resolve_to_original_templates() {
    let text = GENERICS;
    let dup2_decl = at(text, "dup2 generic", 0, 0);
    let dup2_in_twice = at(text, "generic.call dup2 [T]", 0, 13);
    let dup2_in_main = at(text, "generic.call dup2 [i64]", 0, 13);
    let first_t = at(text, "[T]", 0, 1);
    let second_t = at(text, "[T]", 1, 1);
    let call_t = at(text, "dup2 [T]", 0, 6);
    let output = run(vec![
        init("annotated-generics-experiment-0"),
        open(MAIN, 1, text),
        references(2, MAIN, text, dup2_decl, false),
        references(3, MAIN, text, dup2_in_main, true),
        references(4, MAIN, text, first_t, true),
        references(5, MAIN, text, call_t, true),
        references(6, MAIN, text, at(text, "generic.call dup2", 0, 0), true),
        definition(7, MAIN, text, call_t),
        references(8, MAIN, text, at(text, "twice [i64]", 0, 0), true),
    ]);
    clean(&output, MAIN);
    assert_eq!(
        sorted(&reply(&output, 2)["result"]),
        expected(vec![
            location(MAIN, text, dup2_in_twice, 4),
            location(MAIN, text, dup2_in_main, 4),
        ])
    );
    assert_eq!(
        sorted(&reply(&output, 3)["result"]),
        expected(vec![
            location(MAIN, text, dup2_decl, 4),
            location(MAIN, text, dup2_in_twice, 4),
            location(MAIN, text, dup2_in_main, 4),
        ])
    );
    // The first template's binder: declaration, where-clause use and three
    // interface uses; neither the second template's own `T` nor any call.
    let dup2_line = text.lines().nth(1).unwrap();
    let line_start = at(text, dup2_line, 0, 0);
    let first_binders: Vec<_> = dup2_line
        .match_indices('T')
        .map(|(i, _)| location(MAIN, text, line_start + i, 1))
        .collect();
    assert_eq!(first_binders.len(), 5);
    assert_eq!(
        sorted(&reply(&output, 4)["result"]),
        expected(first_binders)
    );
    // The second template's binder, including its generic-call argument.
    let twice_line = text.lines().nth(2).unwrap();
    let line_start = at(text, twice_line, 0, 0);
    let second_binders: Vec<_> = twice_line
        .match_indices('T')
        .map(|(i, _)| location(MAIN, text, line_start + i, 1))
        .collect();
    assert_eq!(second_binders.len(), 6);
    assert_eq!(
        sorted(&reply(&output, 5)["result"]),
        expected(second_binders)
    );
    assert_eq!(
        reply(&output, 7)["result"],
        location(MAIN, text, second_t, 1)
    );
    assert_ne!(first_t, second_t);
    assert_eq!(reply(&output, 6)["result"], Value::Null);
    // The instance `twice [i64]` resolves to the original template, once at the
    // call site and once at its declaration, never to a generated symbol.
    assert_eq!(
        sorted(&reply(&output, 8)["result"]),
        expected(vec![
            location(MAIN, text, at(text, "twice [i64]", 0, 0), 5),
            location(MAIN, text, at(text, "twice generic", 0, 0), 5),
        ])
    );
    let wire = serde_json::to_string(&output).unwrap();
    assert!(!wire.contains("__kg_") && !wire.contains("__km_"));
}

#[test]
fn module_references_cross_granted_sources_with_alias_qualified_names() {
    let output = run(vec![
        modules_init(),
        open(MAIN, 1, MODULE_APP),
        open(UTIL, 1, MODULE_UTIL),
        references(
            2,
            UTIL,
            MODULE_UTIL,
            at(MODULE_UTIL, "answer()", 0, 0),
            true,
        ),
        references(3, MAIN, MODULE_APP, at(MODULE_APP, "u.answer", 1, 2), true),
        references(4, MAIN, MODULE_APP, at(MODULE_APP, "u.answer", 0, 0), false),
        references(5, UTIL, MODULE_UTIL, at(MODULE_UTIL, "twin", 0, 0), true),
        definition(6, MAIN, MODULE_APP, at(MODULE_APP, "u.answer", 1, 2)),
        references(7, MAIN, MODULE_APP, at(MODULE_APP, "answer()", 0, 0), true),
        references(
            8,
            MAIN,
            MODULE_APP,
            at(MODULE_APP, " answer +", 0, 1),
            false,
        ),
    ]);
    clean(&output, MAIN);
    clean(&output, UTIL);
    let util_decl = at(MODULE_UTIL, "answer()", 0, 0);
    let twin_one = at(MODULE_UTIL, "{answer answer +}", 0, 1);
    let twin_two = at(MODULE_UTIL, "{answer answer +}", 0, 8);
    let app_one = at(MODULE_APP, "u.answer", 0, 2);
    let app_two = at(MODULE_APP, "u.answer", 1, 2);
    let all = expected(vec![
        location(UTIL, MODULE_UTIL, util_decl, 6),
        location(UTIL, MODULE_UTIL, twin_one, 6),
        location(UTIL, MODULE_UTIL, twin_two, 6),
        location(MAIN, MODULE_APP, app_one, 6),
        location(MAIN, MODULE_APP, app_two, 6),
    ]);
    assert_eq!(sorted(&reply(&output, 2)["result"]), all);
    assert_eq!(sorted(&reply(&output, 3)["result"]), all);
    assert_eq!(
        sorted(&reply(&output, 4)["result"]),
        expected(vec![
            location(UTIL, MODULE_UTIL, twin_one, 6),
            location(UTIL, MODULE_UTIL, twin_two, 6),
            location(MAIN, MODULE_APP, app_one, 6),
            location(MAIN, MODULE_APP, app_two, 6),
        ])
    );
    // A private function is never reachable from the importing module.
    assert_eq!(
        sorted(&reply(&output, 5)["result"]),
        expected(vec![location(
            UTIL,
            MODULE_UTIL,
            at(MODULE_UTIL, "twin", 0, 0),
            4
        )])
    );
    assert_eq!(
        reply(&output, 6)["result"],
        location(UTIL, MODULE_UTIL, util_decl, 6)
    );
    // The importing module's own `answer` shares only a spelling with the
    // library function: its references stay in its source and never mix.
    let own_decl = at(MODULE_APP, "answer()", 0, 0);
    let own_use = at(MODULE_APP, " answer +", 0, 1);
    assert_eq!(
        sorted(&reply(&output, 7)["result"]),
        expected(vec![
            location(MAIN, MODULE_APP, own_decl, 6),
            location(MAIN, MODULE_APP, own_use, 6),
        ])
    );
    assert_eq!(
        sorted(&reply(&output, 8)["result"]),
        expected(vec![location(MAIN, MODULE_APP, own_use, 6)])
    );
}

#[test]
fn stale_invalid_and_closed_sources_never_produce_semantic_results() {
    let text = SHADOWING;
    let x_decl = at(text, "x i64", 0, 0);
    let shorter = "fn pick(x i64)->i64 effects []{x}\nfn main() effects []{3 pick drop}\n";
    let output = run(vec![
        init("row-effects-experiment-0"),
        open(MAIN, 5, text),
        references(2, MAIN, text, x_decl, true),
        // Invalid but newer text invalidates the analysis.
        change(MAIN, 6, "fn pick(x i64)->i64 effects []{drop}\n"),
        references(3, MAIN, "fn pick(x i64)->i64 effects []{drop}\n", 8, true),
        // An older edit cannot restore the previous valid analysis.
        change(MAIN, 4, text),
        references(4, MAIN, text, x_decl, true),
        // A newer valid replacement recomputes from the current text only.
        change(MAIN, 7, shorter),
        references(5, MAIN, shorter, at(shorter, "x i64", 0, 0), true),
        references(6, MAIN, shorter, at(shorter, "{x}", 0, 1), false),
    ]);
    assert_eq!(reply(&output, 2)["result"].as_array().unwrap().len(), 3);
    assert_eq!(reply(&output, 3)["result"], Value::Null);
    assert_eq!(reply(&output, 4)["result"], Value::Null);
    assert_eq!(
        sorted(&reply(&output, 5)["result"]),
        expected(vec![
            location(MAIN, shorter, at(shorter, "x i64", 0, 0), 1),
            location(MAIN, shorter, at(shorter, "{x}", 0, 1), 1),
        ])
    );
    assert_eq!(
        sorted(&reply(&output, 6)["result"]),
        expected(vec![location(MAIN, shorter, at(shorter, "{x}", 0, 1), 1)])
    );

    let closed = run(vec![
        modules_init(),
        open(MAIN, 1, MODULE_APP),
        open(UTIL, 1, MODULE_UTIL),
        references(2, MAIN, MODULE_APP, at(MODULE_APP, "u.answer", 0, 2), true),
        note(
            "textDocument/didClose",
            json!({"textDocument":{"uri":UTIL}}),
        ),
        references(3, MAIN, MODULE_APP, at(MODULE_APP, "u.answer", 0, 2), true),
        change(
            MAIN,
            2,
            "module app; use util as u; fn main(){u.answer drop",
        ),
        references(4, MAIN, MODULE_APP, at(MODULE_APP, "u.answer", 0, 2), true),
    ]);
    assert_eq!(reply(&closed, 2)["result"].as_array().unwrap().len(), 5);
    assert_eq!(reply(&closed, 3)["result"], Value::Null);
    assert_eq!(reply(&closed, 4)["result"], Value::Null);
}

#[test]
fn reference_requests_validate_authority_and_position_without_editing() {
    let text = SHADOWING;
    let x_decl = at(text, "x i64", 0, 0);
    let output = run(vec![
        init("row-effects-experiment-0"),
        open(MAIN, 1, text),
        request(
            2,
            "textDocument/references",
            json!({"textDocument":{"uri":MAIN},"position":position(text,x_decl)}),
        ),
        request(
            3,
            "textDocument/references",
            json!({"textDocument":{"uri":MAIN},"position":position(text,x_decl),"context":{"includeDeclaration":"yes"}}),
        ),
        references(4, "file:///elsewhere/main.kh", text, x_decl, true),
        references(5, "file:///project/closed.kh", text, x_decl, true),
        request(
            6,
            "textDocument/references",
            json!({"textDocument":{"uri":MAIN},"position":{"line":99,"character":0},"context":{"includeDeclaration":true}}),
        ),
        request(
            7,
            "textDocument/rename",
            json!({"textDocument":{"uri":MAIN},"position":position(text,x_decl),"newName":"z"}),
        ),
    ]);
    for id in 2..=6 {
        assert_eq!(reply(&output, id)["error"]["code"], -32602, "request {id}");
    }
    assert_eq!(reply(&output, 7)["error"]["code"], -32601);
    let capabilities = &reply(&output, 1)["result"]["capabilities"];
    assert_eq!(capabilities["referencesProvider"], true);
    for absent in [
        "renameProvider",
        "executeCommandProvider",
        "workspaceSymbolProvider",
    ] {
        assert!(capabilities.get(absent).is_none(), "{absent}");
    }
    // Only Location objects are returned: no edit, command or text payload.
    let wire = serde_json::to_string(&output).unwrap();
    assert!(!wire.contains("newText") && !wire.contains("\"edit\"") && !wire.contains("command"));
}

#[test]
fn reference_output_budget_fails_explicitly_without_a_partial_list() {
    let uses = format!("x{}", " x +".repeat(99));
    let text = format!("fn many(x i64)->i64 effects []{{{uses}}} fn main() effects []{{}}\n");
    let output = run_with_limits(
        vec![
            init("row-effects-experiment-0"),
            open(MAIN, 1, &text),
            references(2, MAIN, &text, at(&text, "x i64", 0, 0), true),
        ],
        &LspLimits {
            max_output_bytes: 6000,
            ..Default::default()
        },
    );
    assert!(
        reply(&output, 2)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("reference output budget"),
        "{output:?}"
    );
    let unlimited = run(vec![
        init("row-effects-experiment-0"),
        open(MAIN, 1, &text),
        references(2, MAIN, &text, at(&text, "x i64", 0, 0), true),
    ]);
    clean(&unlimited, MAIN);
    assert_eq!(
        reply(&unlimited, 2)["result"].as_array().unwrap().len(),
        101
    );
}

/// Explicit grants for a module-form data session: `app` imports `dep_name` as `alias`.
fn grant(profile: &str, alias: &str, dep_name: &str) -> Value {
    request(
        1,
        "initialize",
        json!({"rootUri":"file:///project","initializationOptions":{"khan":{
            "languageProfile":profile,"rootModuleUri":MAIN,
            "modules":[{"uri":MAIN,"name":"app","imports":{alias:UTIL}},{"uri":UTIL,"name":dep_name}]
        }}}),
    )
}
fn hover(id: i64, uri: &str, text: &str, byte: usize) -> Value {
    request(
        id,
        "textDocument/hover",
        json!({"textDocument":{"uri":uri},"position":position(text,byte)}),
    )
}

#[test]
fn data_types_module_sessions_index_records_with_bodies_and_binder_type_arguments() {
    let (app, geometry) = (DATA_APP, DATA_GEOMETRY);
    let total_decl = at(app, "let total total", 0, 4);
    let total_use = at(app, "let total total", 0, 10);
    let pair_decl = at(app, "let pair pair", 0, 4);
    let pair_use = at(app, "let pair pair", 0, 9);
    let length_decl = at(geometry, "length(in", 0, 0);
    let length_use = at(app, "g.length", 0, 2);
    let sum_decl = at(geometry, "sum(p", 0, 0);
    let sum_use = at(app, "g.sum", 0, 2);
    let binder = at(geometry, "word box generic [T]", 0, 18);
    let box_line = geometry
        .lines()
        .find(|l| l.starts_with("pub word box"))
        .unwrap();
    let line_start = at(geometry, box_line, 0, 0);
    let binders: Vec<_> = box_line
        .match_indices('T')
        .map(|(i, _)| location(UTIL, geometry, line_start + i, 1))
        .collect();
    assert_eq!(binders.len(), 5, "binder, where, two interface, one body");
    let output = run(vec![
        grant("data-types-experiment-0", "geometry", "geometry"),
        open(MAIN, 1, app),
        open(UTIL, 1, geometry),
        references(2, MAIN, app, total_use, true),
        // The `with` body is walked: a call inside it is a reference.
        definition(3, MAIN, app, length_use),
        references(4, UTIL, geometry, length_decl, true),
        references(5, MAIN, app, pair_use, false),
        references(6, UTIL, geometry, binder, true),
        references(7, MAIN, app, sum_use, false),
        hover(8, MAIN, app, sum_use),
        request(
            9,
            "textDocument/documentSymbol",
            json!({"textDocument":{"uri":UTIL}}),
        ),
        // Record names carry only type indices in checked nodes, so they are not bindings.
        references(10, MAIN, app, at(app, "g.Pair", 0, 2), true),
    ]);
    clean(&output, MAIN);
    clean(&output, UTIL);
    assert_eq!(
        reply(&output, 1)["result"]["serverInfo"]["languageProfile"],
        "data-types-experiment-0"
    );
    assert_eq!(
        sorted(&reply(&output, 2)["result"]),
        expected(vec![
            location(MAIN, app, total_decl, 5),
            location(MAIN, app, total_use, 5),
        ])
    );
    assert_eq!(
        reply(&output, 3)["result"],
        location(UTIL, geometry, length_decl, 6)
    );
    assert_eq!(
        sorted(&reply(&output, 4)["result"]),
        expected(vec![
            location(UTIL, geometry, length_decl, 6),
            location(MAIN, app, length_use, 6),
        ])
    );
    assert_eq!(
        sorted(&reply(&output, 5)["result"]),
        expected(vec![location(MAIN, app, pair_use, 4)])
    );
    assert_ne!(pair_decl, pair_use);
    assert_eq!(sorted(&reply(&output, 6)["result"]), expected(binders));
    assert_eq!(
        sorted(&reply(&output, 7)["result"]),
        expected(vec![location(MAIN, app, sum_use, 3)])
    );
    assert!(
        reply(&output, 8)["result"]["contents"]["value"]
            .as_str()
            .unwrap()
            .starts_with("sum"),
    );
    assert_eq!(sum_decl, at(geometry, "sum(p", 0, 0));
    let names: Vec<_> = reply(&output, 9)["result"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    for name in ["box", "point", "sum", "make", "length"] {
        assert!(names.contains(&name), "{name} in {names:?}");
    }
    assert_eq!(reply(&output, 10)["result"], Value::Null);
}

#[test]
fn shared_ownership_module_sessions_index_variant_arms_and_shared_match_bodies() {
    let (app, dep) = (SHARED_APP, SHARED_DEP);
    let empty_decl = at(dep, "let v v", 0, 4);
    let empty_use = at(dep, "let v v", 0, 6);
    let full_decl = at(dep, "let v v", 1, 4);
    let full_use = at(dep, "let v v", 1, 6);
    let kept_decl = at(dep, "let kept kept", 0, 4);
    let kept_use = at(dep, "let kept kept", 0, 9);
    let measure_decl = at(dep, "measure(take", 0, 0);
    let measure_one = at(dep, "Empty measure", 0, 6);
    let measure_two = at(dep, "Full measure", 0, 5);
    let sample_decl = at(dep, "sample()", 0, 0);
    let sample_use = at(app, "d.sample", 0, 2);
    let output = run(vec![
        grant("shared-ownership-experiment-0", "dep", "dep"),
        open(MAIN, 1, app),
        open(UTIL, 1, dep),
        references(2, UTIL, dep, empty_use, true),
        references(3, UTIL, dep, full_decl, true),
        references(4, UTIL, dep, kept_use, true),
        references(5, UTIL, dep, measure_decl, true),
        references(6, MAIN, app, sample_use, true),
        definition(7, MAIN, app, sample_use),
        definition(8, UTIL, dep, full_use),
    ]);
    clean(&output, MAIN);
    clean(&output, UTIL);
    // Sibling variant arms reuse `v` for distinct bindings.
    assert_eq!(
        sorted(&reply(&output, 2)["result"]),
        expected(vec![
            location(UTIL, dep, empty_decl, 1),
            location(UTIL, dep, empty_use, 1),
        ])
    );
    assert_eq!(
        sorted(&reply(&output, 3)["result"]),
        expected(vec![
            location(UTIL, dep, full_decl, 1),
            location(UTIL, dep, full_use, 1),
        ])
    );
    assert_eq!(
        sorted(&reply(&output, 4)["result"]),
        expected(vec![
            location(UTIL, dep, kept_decl, 4),
            location(UTIL, dep, kept_use, 4),
        ])
    );
    assert_eq!(
        sorted(&reply(&output, 5)["result"]),
        expected(vec![
            location(UTIL, dep, measure_decl, 7),
            location(UTIL, dep, measure_one, 7),
            location(UTIL, dep, measure_two, 7),
        ])
    );
    assert_eq!(
        sorted(&reply(&output, 6)["result"]),
        expected(vec![
            location(UTIL, dep, sample_decl, 6),
            location(MAIN, app, sample_use, 6),
        ])
    );
    assert_eq!(
        reply(&output, 7)["result"],
        location(UTIL, dep, sample_decl, 6)
    );
    assert_eq!(
        reply(&output, 8)["result"],
        location(UTIL, dep, full_decl, 1)
    );
}

#[test]
fn unsupported_data_profiles_and_ungranted_data_sessions_stay_refused() {
    // Variant, view, returned-loan and CPU compositions have no module contract the
    // server can index, and a data source must be module-form, so each of these is
    // refused at initialize before any document authority exists.
    for (profile, granted) in [
        ("text-variants-experiment-0", true),
        ("active-variants-reference-v1", true),
        ("text-views-variants-experiment-0", true),
        ("returned-loans-experiment-0", true),
        ("cpu-concurrency-experiment-0", true),
        ("data-types-experiment-0", false),
        ("shared-ownership-experiment-0", false),
    ] {
        let text = "module app; fn main() effects [] {}\n";
        let initialize = if granted {
            grant(profile, "dep", "dep")
        } else {
            init(profile)
        };
        let output = run(vec![
            initialize,
            open(MAIN, 1, text),
            references(2, MAIN, text, 14, true),
        ]);
        assert_eq!(reply(&output, 1)["error"]["code"], -32602, "{profile}");
        assert_eq!(reply(&output, 2)["error"]["code"], -32002, "{profile}");
        assert!(
            output
                .iter()
                .all(|m| m.get("method") != Some(&json!("textDocument/publishDiagnostics"))),
            "{profile}"
        );
    }
}
