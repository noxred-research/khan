use serde_json::Value;
use std::process::Command;
fn file(source: &str) -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "khan-diagnostic-cli-{}-{}.kh",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::write(&path, source).unwrap();
    path
}
#[test]
fn check_reports_multiple_syntax_errors_as_json_and_leaves_source_untouched() {
    let source = "fn a()->i99{} fn b()->i98{} fn untouched(){987654321 println}";
    let path = file(source);
    let output = Command::new(env!("CARGO_BIN_EXE_khan"))
        .args(["check", path.to_str().unwrap(), "--diagnostics"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["kind"], "khan-diagnostic-report");
    assert_eq!(
        value["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|d| d["code"] == "E0103")
            .count(),
        2
    );
    assert_eq!(value["semantic_checked"], false);
    assert!(!String::from_utf8_lossy(&output.stdout).contains("987654321\n"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), source);
    std::fs::remove_file(path).unwrap();
}
#[test]
fn clean_check_json_is_semantically_checked_and_profiles_remain_explicit() {
    let path = file("word twice infer{dup +} fn main()->i64 effects []{21 twice}");
    let output = Command::new(env!("CARGO_BIN_EXE_khan"))
        .args([
            "check",
            path.to_str().unwrap(),
            "--diagnostics",
            "--language-profile",
            "row-effects-experiment-0",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["semantic_checked"], true);
    assert!(value["diagnostics"].as_array().unwrap().is_empty());
    let legacy = Command::new(env!("CARGO_BIN_EXE_khan"))
        .args(["check", path.to_str().unwrap(), "--diagnostics"])
        .output()
        .unwrap();
    assert!(!legacy.status.success());
    std::fs::remove_file(path).unwrap();
}
#[test]
fn reporting_flag_is_rejected_for_execution_and_duplicates() {
    let path = file("fn main(){987654321 println}");
    for args in [
        vec!["run", path.to_str().unwrap(), "--diagnostics"],
        vec![
            "check",
            path.to_str().unwrap(),
            "--diagnostics",
            "--diagnostics",
        ],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_khan"))
            .args(args)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn locked_package_reports_real_source_owners_and_refuses_changed_inputs() {
    let marker = file("");
    let workspace = marker.with_extension("workspace");
    std::fs::remove_file(marker).unwrap();
    let app = workspace.join("app");
    std::fs::create_dir_all(app.join("src")).unwrap();
    std::fs::write(app.join("Khan.toml"),"schema_version = 2\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"main\"\npublish = false\n[sources]\nmain = \"src/main.kh\"\nlib = \"src/lib.kh\"\n").unwrap();
    std::fs::write(app.join("src/main.kh"), "module main; fn bad()->i99{}").unwrap();
    std::fs::write(app.join("src/lib.kh"), "module lib; fn bad()->i98{}").unwrap();
    let lock = workspace.join("Khan.lock");
    let output = Command::new(env!("CARGO_BIN_EXE_khan"))
        .args([
            "lock",
            app.to_str().unwrap(),
            "--workspace",
            workspace.to_str().unwrap(),
            "-o",
            lock.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let args = [
        "check",
        app.to_str().unwrap(),
        "--workspace",
        workspace.to_str().unwrap(),
        "--locked",
        lock.to_str().unwrap(),
        "--diagnostics",
    ];
    let output = Command::new(env!("CARGO_BIN_EXE_khan"))
        .args(args)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["kind"], "khan-package-diagnostic-report");
    assert_eq!(
        value["sources"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["code"] == "E0103"))
            .count(),
        2
    );
    std::fs::write(app.join("src/main.kh"), "module main; fn main(){}").unwrap();
    let drift = Command::new(env!("CARGO_BIN_EXE_khan"))
        .args(args)
        .output()
        .unwrap();
    assert!(!drift.status.success());
    assert!(drift.stdout.is_empty());
    std::fs::remove_dir_all(workspace).unwrap();
}
