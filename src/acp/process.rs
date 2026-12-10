//! Direct (no shell) agent launch with an explicit environment policy and owned-process cleanup.
//!
//! The launched child leads its own process group, is made a child subreaper, and carries a
//! random launch token in its environment. Cleanup (see `descendants`) kills the child's group and
//! every process proven to descend from the launch. This is supervision, not a sandbox: a
//! descendant that scrubbed the token and detached after the leader died is not found, and the
//! agent keeps whatever host authority its user has.

use std::collections::BTreeMap;
use std::io::{self, Read};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use super::descendants::{LAUNCH_TOKEN_VAR, sweep};
use super::error::{AcpError, AcpResult, ErrorKind};
use crate::digest::hex;

/// TEST-PROFILE DEFAULT, pending owner approval: refuse to hash executables above this size.
pub const MAX_EXECUTABLE_HASH_BYTES: u64 = 512 * 1024 * 1024;

/// Explicit environment policy. The child environment is cleared; only the variables named in
/// `inherit` (copied from this process if set) and the literal pairs in `set` are passed.
/// There is no wholesale forwarding of the editor environment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvPolicy {
    pub inherit: Vec<String>,
    pub set: Vec<(String, String)>,
}

impl EnvPolicy {
    /// Empty environment.
    pub fn cleared() -> Self {
        Self::default()
    }

    fn resolve(&self) -> AcpResult<BTreeMap<String, String>> {
        let mut resolved = BTreeMap::new();
        let valid = |name: &str| {
            !name.is_empty() && !name.contains(['=', '\0']) && name != LAUNCH_TOKEN_VAR
        };
        for name in &self.inherit {
            if !valid(name) {
                return Err(AcpError::new(
                    ErrorKind::LaunchRefused,
                    "invalid inherited variable name",
                ));
            }
            if let Ok(value) = std::env::var(name) {
                resolved.insert(name.clone(), value);
            }
        }
        for (name, value) in &self.set {
            if !valid(name) || value.contains('\0') {
                return Err(AcpError::new(
                    ErrorKind::LaunchRefused,
                    "invalid environment pair",
                ));
            }
            resolved.insert(name.clone(), value.clone());
        }
        Ok(resolved)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    pub executable: PathBuf,
    pub argv: Vec<String>,
    pub working_dir: PathBuf,
    pub env: EnvPolicy,
}

impl LaunchSpec {
    pub fn new(
        executable: impl Into<PathBuf>,
        argv: Vec<String>,
        working_dir: impl Into<PathBuf>,
        env: EnvPolicy,
    ) -> Self {
        Self {
            executable: executable.into(),
            argv,
            working_dir: working_dir.into(),
            env,
        }
    }
}

/// Identity of the launched agent: executable path, executable content digest, argv digest.
/// Bound into every disclosure grant; matching display names never substitute for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentIdentity {
    pub executable: PathBuf,
    pub executable_sha256: String,
    pub argv_sha256: String,
}

fn argv_digest(argv: &[String]) -> String {
    let mut hasher = Sha256::new();
    for arg in argv {
        hasher.update((arg.len() as u64).to_le_bytes());
        hasher.update(arg.as_bytes());
    }
    hex(&hasher.finalize())
}

/// Random 128-bit per-launch token (hex) from the kernel; failure refuses the launch.
fn launch_token() -> AcpResult<String> {
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|e| {
            AcpError::new(
                ErrorKind::LaunchFailed,
                format!("no launch token entropy: {e}"),
            )
        })?;
    Ok(hex(&bytes))
}

fn hash_executable(path: &Path) -> AcpResult<String> {
    let refuse = |why: &str| {
        AcpError::new(
            ErrorKind::LaunchFailed,
            format!("{}: {why}", path.display()),
        )
    };
    let mut file = std::fs::File::open(path).map_err(|e| refuse(&e.to_string()))?;
    let meta = file.metadata().map_err(|e| refuse(&e.to_string()))?;
    if !meta.is_file() {
        return Err(refuse("not a regular file"));
    }
    if meta.len() > MAX_EXECUTABLE_HASH_BYTES {
        return Err(refuse("executable exceeds the hashing bound"));
    }
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|e| refuse(&e.to_string()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex(&hasher.finalize()))
}

/// Bounded stderr capture. stderr is untrusted diagnostic text; it is never parsed as protocol.
#[derive(Debug, Default)]
pub struct StderrCapture {
    inner: Mutex<StderrState>,
}

#[derive(Debug, Default)]
struct StderrState {
    bytes: Vec<u8>,
    dropped: u64,
    /// The drain thread reached EOF (the child and every holder of the pipe are gone).
    finished: bool,
}

/// TEST-PROFILE DEFAULT, pending owner approval: how long teardown waits, after killing the child,
/// for the stderr drain thread to reach EOF before reading the capture.
pub const STDERR_DRAIN_WAIT: Duration = Duration::from_millis(250);

impl StderrCapture {
    pub fn snapshot(&self) -> (Vec<u8>, u64) {
        let state = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        (state.bytes.clone(), state.dropped)
    }

    /// Snapshot after giving the drain thread up to `wait` to see EOF. A descendant that detached
    /// and still holds the pipe keeps it open; the snapshot is then simply what was drained so far.
    pub fn snapshot_after_exit(&self, wait: Duration) -> (Vec<u8>, u64) {
        let deadline = Instant::now() + wait;
        loop {
            let finished = self
                .inner
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .finished;
            if finished || Instant::now() >= deadline {
                return self.snapshot();
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn append(&self, chunk: &[u8], limit: usize) {
        let mut state = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let room = limit.saturating_sub(state.bytes.len());
        let take = room.min(chunk.len());
        state.bytes.extend_from_slice(&chunk[..take]);
        state.dropped += (chunk.len() - take) as u64;
    }

    fn finish(&self) {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .finished = true;
    }
}

fn drain_stderr(mut stderr: ChildStderr, capture: Arc<StderrCapture>, limit: usize) {
    std::thread::spawn(move || {
        let mut buffer = [0u8; 4096];
        loop {
            match stderr.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(n) => capture.append(&buffer[..n], limit),
            }
        }
        capture.finish();
    });
}

/// What `terminate` observed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupReport {
    /// The leader exited on its own (after stdin closed) within the grace period.
    pub exited_within_grace: bool,
    /// SIGKILL was sent to the process group (always sent to sweep same-group descendants).
    pub group_killed: bool,
    /// The leader was reaped; no zombie remains.
    pub reaped: bool,
    pub exit_code: Option<i32>,
    pub exit_signal: Option<i32>,
    /// Descendants proven to belong to the launch that were sent SIGKILL (leader excluded).
    pub descendants_killed: usize,
    /// Proven descendants still alive after the settle wait (0 on success).
    pub survivors: usize,
}

/// The launched child. Exactly one owner reaps it.
pub struct OwnedProcess {
    child: Option<Child>,
    pid: u32,
    token: String,
}

pub struct Launched {
    pub process: OwnedProcess,
    pub stdin: ChildStdin,
    pub stdout: ChildStdout,
    pub stderr: Arc<StderrCapture>,
    pub identity: AgentIdentity,
}

/// Spawn `spec.executable` directly with `spec.argv`, cleared/allowlisted environment, piped stdio
/// and its own process group. No shell, no PATH search, no download, no environment forwarding.
pub fn launch(spec: &LaunchSpec, max_stderr_bytes: usize) -> AcpResult<Launched> {
    let refuse = |why: &str| AcpError::new(ErrorKind::LaunchRefused, why.to_owned());
    if !spec.executable.is_absolute() {
        return Err(refuse("executable path must be absolute"));
    }
    if !spec.working_dir.is_absolute() {
        return Err(refuse("working directory must be absolute"));
    }
    let nul = |s: &str| s.contains('\0');
    if nul(&spec.executable.to_string_lossy())
        || nul(&spec.working_dir.to_string_lossy())
        || spec.argv.iter().any(|a| nul(a))
    {
        return Err(refuse("NUL byte in launch configuration"));
    }
    let env = spec.env.resolve()?;
    let identity = AgentIdentity {
        executable: spec.executable.clone(),
        executable_sha256: hash_executable(&spec.executable)?,
        argv_sha256: argv_digest(&spec.argv),
    };
    let token = launch_token()?;
    let mut command = Command::new(&spec.executable);
    command
        .args(&spec.argv)
        .env_clear()
        .envs(&env)
        .env(LAUNCH_TOKEN_VAR, &token)
        .current_dir(&spec.working_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    // SAFETY: the closure runs between fork and exec and calls only prctl(2), which is
    // async-signal-safe. The subreaper flag is preserved across execve and not inherited by
    // forks, so only the launched agent becomes the re-parenting point for its orphans.
    unsafe {
        command.pre_exec(|| {
            if libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1 as libc::c_ulong, 0, 0, 0) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command
        .spawn()
        .map_err(|e| AcpError::new(ErrorKind::LaunchFailed, format!("spawn failed: {e}")))?;
    let pid = child.id();
    let (Some(stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        let mut process = OwnedProcess {
            child: Some(child),
            pid,
            token,
        };
        process.terminate(Duration::ZERO);
        return Err(AcpError::new(
            ErrorKind::LaunchFailed,
            "child stdio was not piped",
        ));
    };
    let capture = Arc::new(StderrCapture::default());
    drain_stderr(stderr, Arc::clone(&capture), max_stderr_bytes);
    Ok(Launched {
        process: OwnedProcess {
            child: Some(child),
            pid,
            token,
        },
        stdin,
        stdout,
        stderr: capture,
        identity,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Peek {
    Running,
    Exited,
    /// The leader can no longer be waited for (already reaped elsewhere).
    Lost,
}

/// Peek whether the leader exited without reaping it, so its PID (and group id) stays reserved
/// until the group sweep finishes.
fn peek_exit(child: &Child) -> Peek {
    let mut status = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
    // SAFETY: waitid writes a siginfo_t through a valid pointer; WNOWAIT leaves the child
    // unreaped, and the owning `OwnedProcess` is the only reaper of that child.
    let result = unsafe {
        libc::waitid(
            libc::P_PID,
            child.id(),
            status.as_mut_ptr(),
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    if result != 0 {
        return if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            Peek::Running
        } else {
            Peek::Lost
        };
    }
    // SAFETY: waitid succeeded and initialised the struct.
    if unsafe { status.assume_init().si_pid() } != 0 {
        Peek::Exited
    } else {
        Peek::Running
    }
}

impl OwnedProcess {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Wait up to `grace` for the leader to exit (the caller closed its stdin first); freeze the
    /// leader, kill every process proven to descend from the launch (see `descendants`), kill the
    /// leader's process group, then reap. Idempotent: a second call reports `reaped`.
    pub fn terminate(&mut self, grace: Duration) -> CleanupReport {
        let Some(mut child) = self.child.take() else {
            return CleanupReport {
                exited_within_grace: true,
                group_killed: false,
                reaped: true,
                exit_code: None,
                exit_signal: None,
                descendants_killed: 0,
                survivors: 0,
            };
        };
        let deadline = Instant::now() + grace;
        let mut peek = peek_exit(&child);
        while peek == Peek::Running && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            peek = peek_exit(&child);
        }
        let exited_within_grace = peek == Peek::Exited;
        // While the leader is unreaped its pid and group id are reserved. If ownership of the
        // leader was lost (reaped elsewhere) the numeric id is neither signalled nor trusted.
        let owned = peek != Peek::Lost;
        if owned {
            // Freeze a live leader so it cannot fork new descendants during the sweep.
            // SAFETY: plain kill(2) of our own unreaped child.
            unsafe { libc::kill(self.pid as libc::pid_t, libc::SIGSTOP) };
        }
        let swept = sweep(owned.then_some(self.pid), &self.token);
        // SAFETY: plain kill(2) on the group this struct created with process_group(0).
        let group_killed =
            owned && unsafe { libc::kill(-(self.pid as libc::pid_t), libc::SIGKILL) } == 0;
        // The leader may have left its group; kill it directly too (ESRCH is fine).
        let _ = child.kill();
        let status: Option<ExitStatus> = child.wait().ok();
        use std::os::unix::process::ExitStatusExt;
        CleanupReport {
            exited_within_grace,
            group_killed,
            reaped: status.is_some(),
            exit_code: status.and_then(|s| s.code()),
            exit_signal: status.and_then(|s| s.signal()),
            descendants_killed: swept.killed,
            survivors: swept.survivors,
        }
    }
}

impl Drop for OwnedProcess {
    fn drop(&mut self) {
        if self.child.is_some() {
            self.terminate(Duration::ZERO);
        }
    }
}
