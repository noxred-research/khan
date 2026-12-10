use khan::check::LanguageProfile;
use khan::modules::{ModuleLimits, ModuleSource};
use khan::type_context::TypeDefinition;
use std::collections::BTreeMap;

const SOURCE: &str = "record Point { x i64, y i64 } fn main() effects [trap host-io] { 2 3 record.new Point field.get Point x println }";

#[test]
fn complete_source_records_bind_actual_bytes_and_original_type_extents() {
    let checked = khan::compile_with_profile(
        SOURCE,
        &Default::default(),
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap();
    let origin = &checked.program().type_origins[0];
    assert_eq!(origin.name, "Point");
    assert_eq!(
        &SOURCE[origin.span.start..origin.span.end],
        "record Point { x i64, y i64 }"
    );
    let id = checked.type_context().type_id_of(origin.ty).unwrap();
    let TypeDefinition::Record { identity, .. } =
        checked.type_context().type_definition(&id).unwrap()
    else {
        panic!("expected record")
    };
    assert_eq!(
        identity.source_digest,
        khan::digest::sha256_bytes(SOURCE.as_bytes())
    );
    assert_eq!(
        khan::eval::execute(&checked, "main", vec![], &Default::default())
            .unwrap()
            .output,
        "2\n"
    );
}

#[test]
fn data_module_profile_requires_actual_module_header_and_explicit_context() {
    let source = ModuleSource {
        id: "root".into(),
        name: "root".into(),
        text: SOURCE.into(),
        imports: BTreeMap::new(),
    };
    let limits = ModuleLimits {
        language_profile: LanguageProfile::DataTypesExperiment0,
        ..Default::default()
    };
    let error =
        khan::modules::compile_package("root", std::slice::from_ref(&source), &limits).unwrap_err();
    assert_eq!(error.diagnostic.code, "M001");
    assert!(error.diagnostic.message.contains("module name"));
    let declared = ModuleSource {
        text: format!("module root; {SOURCE}"),
        ..source
    };
    let package = khan::modules::compile_package("root", &[declared], &limits).unwrap();
    assert_eq!(
        khan::eval::execute(package.program(), "main", vec![], &Default::default())
            .unwrap()
            .output,
        "2\n"
    );
}

#[test]
fn data_reporting_checks_complete_source_without_partial_certificate_or_eof_edits() {
    let report = khan::diagnostics::analyze(
        SOURCE,
        &Default::default(),
        LanguageProfile::DataTypesExperiment0,
        &Default::default(),
    );
    assert!(!report.has_errors(), "{:?}", report.diagnostics);
    assert!(report.semantic_checked);
    let report = khan::diagnostics::analyze(
        "record Point { x i64",
        &Default::default(),
        LanguageProfile::DataTypesExperiment0,
        &Default::default(),
    );
    assert!(report.has_errors());
    assert!(report.diagnostics.iter().all(|d| d.fixits.is_empty()));
    let report = khan::diagnostics::analyze(
        SOURCE,
        &Default::default(),
        LanguageProfile::DataTypesExperiment0,
        &khan::diagnostics::RecoveryLimits {
            max_work: 1,
            ..Default::default()
        },
    );
    assert!(report.truncated);
    assert_eq!(report.diagnostics.last().unwrap().diagnostic.code, "R900");
}

#[test]
fn data_repl_profile_is_rejected_before_backend_or_session_creation() {
    let error =
        khan::repl::Repl::with_profile(Default::default(), LanguageProfile::DataTypesExperiment0)
            .unwrap_err();
    assert_eq!(error.diagnostic.code, "Q100");
}

#[test]
fn pinned_data_lsp_profile_cannot_grant_document_authority() {
    let request =
        br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"rootUri":"file:///project"}}"#;
    let mut input = format!("Content-Length: {}\r\n\r\n", request.len()).into_bytes();
    input.extend_from_slice(request);
    let mut output = Vec::new();
    khan::lsp::serve_with_profile(
        std::io::Cursor::new(input),
        &mut output,
        &Default::default(),
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap();
    let rendered = String::from_utf8(output).unwrap();
    let (_, body) = rendered.split_once("\r\n\r\n").unwrap();
    let response: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(response["error"]["code"], -32602);
    assert!(response.get("result").is_none());
}
