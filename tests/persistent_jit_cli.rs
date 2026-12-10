use std::io::Write;
use std::process::{Command, Stdio};
fn directory() -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    std::env::temp_dir().join(format!(
        "khan-cache-cli-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ))
}
fn run(args: &[&str], input: &[u8]) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_khan"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}
#[test]
fn native_repl_private_cache_executes_across_cli_processes() {
    let path = directory();
    let name = path.to_str().unwrap();
    let args = [
        "repl",
        "--execution",
        "experimental-llvm-orc",
        "--jit-cache",
        name,
    ];
    let input = b"fn answer()->i64{42}\n:commit\n:run answer\n:quit\n";
    let cold = run(&args, input);
    assert!(
        cold.status.success(),
        "{}",
        String::from_utf8_lossy(&cold.stderr)
    );
    assert!(String::from_utf8_lossy(&cold.stdout).contains("=> 42i64"));
    let entry = std::fs::read_dir(&path)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let object = std::fs::read(&entry).unwrap();
    let warm = run(&args, input);
    assert!(
        warm.status.success(),
        "{}",
        String::from_utf8_lossy(&warm.stderr)
    );
    assert!(String::from_utf8_lossy(&warm.stdout).contains("=> 42i64"));
    assert!(!String::from_utf8_lossy(&warm.stdout).contains("J004"));
    assert_eq!(std::fs::read(entry).unwrap(), object);
    std::fs::remove_dir_all(path).unwrap();
}
#[test]
fn invalid_cache_options_fail_before_creating_directory_or_reading_input() {
    let path = directory();
    let name = path.to_str().unwrap();
    for args in [
        vec!["repl", "--jit-cache", name],
        vec![
            "repl",
            "--execution",
            "experimental-llvm-orc",
            "--jit-cache",
            name,
            "--jit-cache",
            name,
        ],
        vec!["lsp", "--stdio", "--jit-cache", name],
    ] {
        let output = run(&args, b"");
        assert!(!output.status.success());
        assert!(!path.exists());
    }
}

#[test]
fn private_cache_publication_sets_exact_permissions_despite_inherited_umask() {
    use std::os::unix::{
        fs::{DirBuilderExt, PermissionsExt},
        process::CommandExt,
    };
    let path = directory();
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&path)
        .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_khan"));
    command
        .args([
            "repl",
            "--execution",
            "experimental-llvm-orc",
            "--jit-cache",
            path.to_str().unwrap(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Only the child changes its process umask; parallel parent tests keep theirs.
    unsafe {
        command.pre_exec(|| {
            libc::umask(0o200);
            Ok(())
        });
    }
    let mut child = command.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"fn answer()->i64{42}\n:commit\n:run answer\n:quit\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let entry = std::fs::read_dir(&path)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(
        std::fs::metadata(entry).unwrap().permissions().mode() & 0o777,
        0o600
    );
    std::fs::remove_dir_all(path).unwrap();
}
