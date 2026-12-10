//! Race-free creation of executable test fixtures.
//!
//! A test that writes a script or copies a binary and then executes it can fail
//! with ETXTBSY ("Text file busy") when another test thread forks in between.
//! The forked child holds a copy of every open descriptor, including this
//! thread's writable one, until it calls `exec`. While that copy exists the
//! kernel refuses to execute the file, so a tool that exists is reported as
//! unavailable. The failure only appears under load.
//!
//! Closing the descriptor in this process is therefore not enough, and the
//! window cannot be closed by locking, because the forking threads belong to
//! unrelated tests. It does end by itself: once this file is closed, no new
//! fork can inherit a writable descriptor for it, and the children that already
//! did will exec or exit. [`wait_until_executable`] waits for exactly that,
//! using the real `exec` as the oracle so no filesystem or lease semantics are
//! assumed.
//!
//! The probe starts the file under `PTRACE_TRACEME`, which stops the new image
//! at its first instruction. The program therefore never runs: scripts do not
//! touch their markers, and binaries do not start. The probe is killed at once.
#![allow(dead_code)]

#[cfg(not(target_os = "linux"))]
compile_error!("exec_fixture relies on Linux ptrace and ETXTBSY semantics");

use std::{
    fs,
    io::Write,
    os::unix::{fs::OpenOptionsExt, process::CommandExt},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const BUSY_BUDGET: Duration = Duration::from_secs(30);

/// Create or replace `path` with `contents` and `mode`, then return only when
/// the file can be executed.
pub fn install_executable(path: &Path, contents: &[u8], mode: u32) {
    // A replaced file keeps its old mode unless it is created afresh.
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => panic!("replace fixture {}: {e}", path.display()),
    }
    {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(path)
            .unwrap_or_else(|e| panic!("create fixture {}: {e}", path.display()));
        file.write_all(contents)
            .unwrap_or_else(|e| panic!("write fixture {}: {e}", path.display()));
    }
    wait_until_executable(path);
}

/// Return once `path` can be executed, for files made by `fs::copy`, a rename or
/// an append. Panics on any failure other than a transient ETXTBSY, and on
/// ETXTBSY that outlasts the budget, which means a writer is genuinely held.
pub fn wait_until_executable(path: &Path) {
    let deadline = Instant::now() + BUSY_BUDGET;
    loop {
        let mut command = Command::new(path);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // SAFETY: ptrace(2) is async-signal-safe and the closure touches no
        // memory of this process between fork and exec.
        unsafe {
            command.pre_exec(|| {
                if libc::ptrace(libc::PTRACE_TRACEME, 0, 0, 0) == -1 {
                    Err(std::io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
        match command.spawn() {
            Ok(mut child) => {
                // The image is stopped at its entry; nothing has run yet.
                child.kill().expect("kill stopped executable probe");
                child.wait().expect("reap executable probe");
                return;
            }
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) => {
                assert!(
                    Instant::now() < deadline,
                    "{} stayed busy for {BUSY_BUDGET:?}: a writer still holds it",
                    path.display()
                );
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(e) => panic!("cannot execute fixture {}: {e}", path.display()),
        }
    }
}
