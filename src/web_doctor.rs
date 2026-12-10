//! Explicitly granted synthetic-loopback browser deployment diagnostics.
//!
//! Calling [`command`] authorizes local Node/Chromium execution and temporary
//! browser-profile files. It does not authorize private-origin probes, policy
//! changes, publication, telemetry, or an installed signed-in browser profile.
use std::{
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const HELP: &str = "khan web doctor --allow-loopback --url <http://127.0.0.1:port/> --browser <absolute-chromium-path> [--wasm-url <loopback-url>] [--worker-url <same-origin-url>] [--cors-url <second-loopback-origin-url>] [--embed-url <loopback-embedding-page>] [--policy-file <fixture.policy.json>] [--no-sandbox]\nRequires Node 24+ and an installed Chromium executable. Uses a fresh private profile. --policy-file binds policyIdentity to the header sets the browser actually received. Only trusted synthetic loopback fixtures are allowed. No origin policy is changed. See khan/docs/spec/web-doctor.md.";

/// Run the `khan web` operator command with explicit loopback and executable grants.
///
/// Diagnostic execution requires `doctor --allow-loopback --url ... --browser ...`.
/// Linux owns and supervises the complete process group with a 45-second deadline
/// and an inherited, never-raised 64 MiB per-file quota. Other hosts fail closed.
/// Help-only requests do not launch a process or grant browser authority.
pub fn command(args: &[String]) -> Result<(), String> {
    if args.is_empty() || args == ["--help"] || args == ["doctor", "--help"] {
        println!("{HELP}");
        return Ok(());
    }
    if args.first().map(String::as_str) != Some("doctor") {
        return Err(format!("WD_ARGUMENT: expected web doctor\n{HELP}"));
    }
    let mut command = Command::new("node");
    command
        .args(["--input-type=module", "-"])
        .args(&args[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    let deadline = Instant::now() + Duration::from_secs(45);
    let mut child =
        crate::tool_process::ToolChild::spawn(&mut command, 64 * 1024 * 1024).map_err(|e| {
            let code = if e.kind() == std::io::ErrorKind::NotFound {
                "WD_NODE_MISSING"
            } else {
                "WD_PROCESS_START"
            };
            format!("{code}: cannot supervise Node: {e}")
        })?;
    let launcher = include_str!("../web/doctor.mjs")
        .strip_prefix("import {probeBrowser} from './doctor-browser.mjs';\n")
        .ok_or_else(|| "WD_PROCESS: embedded launcher import mismatch".to_string())?;
    child
        .write_stdin_until(
            &[
                include_bytes!("../web/doctor-browser.mjs"),
                launcher.as_bytes(),
            ],
            deadline,
        )
        .map_err(|e| {
            let code = if e.kind() == std::io::ErrorKind::TimedOut {
                "WD_TIMEOUT"
            } else {
                "WD_PROCESS"
            };
            format!("{code}: cannot send diagnostic program: {e}")
        })?;
    loop {
        if let Some(status) = child.try_wait().map_err(|e| format!("WD_PROCESS: {e}"))? {
            return if status.success() {
                Ok(())
            } else {
                Err(format!(
                    "WD_DIAGNOSTIC_FAILED: browser diagnostic exited {status}; inspect JSON reason codes"
                ))
            };
        }
        if Instant::now() >= deadline {
            return Err("WD_TIMEOUT: diagnostic exceeded 45 second process deadline".into());
        }
        thread::sleep(Duration::from_millis(20));
    }
}
