//! Linux-only isolated macro host and worker entry.
//!
//! The supervisor executes a digest-pinned `bwrap`, maps a digest-pinned worker
//! plus its ELF dynamic-dependency closure into an otherwise empty, read-only
//! root with `--unshare-all`, enforces resource limits from outside, and
//! records only what it observed. If namespaces are denied the result is the
//! explicit `MX601` error: there is no unconfined fallback.
use super::{
    expand::{
        DeclaredInput, Execution, ExpandRequest, Expansion, InputKind, MacroError,
        SandboxObservation, expand,
    },
    wire::{
        Reader, Writer, decode_error, decode_expansion, decode_request, encode_error,
        encode_expansion, encode_request, read_pairs, validate_expansion, write_pairs,
    },
};
use crate::digest::sha256_hex;
use std::{
    collections::BTreeMap,
    ffi::CString,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const WORKER_REQUEST_MAGIC: &[u8; 8] = b"KMXWRK\x01\0";
const WORKER_RESPONSE_MAGIC: &[u8; 8] = b"KMXRSP\x01\0";
const WORKER_HEADER_BYTES: usize = 32;
const MAX_BINARY_BYTES: u64 = 512 * 1024 * 1024;
const MAX_DEPENDENCIES: usize = 32;
const WORKER_DEST: &str = "/khan-worker";
const LIBRARY_DIRS: [&str; 4] = [
    "/lib64",
    "/usr/lib64",
    "/lib/x86_64-linux-gnu",
    "/usr/lib/x86_64-linux-gnu",
];
/// `close_range(2)` flag: mark descriptors close-on-exec instead of closing.
const CLOSE_RANGE_CLOEXEC: libc::c_uint = 4;

fn unsupported(message: impl Into<String>) -> MacroError {
    MacroError::new("MX601", message, None)
}
fn identity(message: impl Into<String>) -> MacroError {
    MacroError::new("MX602", message, None)
}

/// Resource limits, enforced by the supervisor from outside the worker.
/// Documented defaults; every value is a hard limit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SandboxLimits {
    /// CPU time of the sandbox (RLIMIT_CPU; SIGXCPU then SIGKILL).
    pub cpu_ms: u64,
    /// Wall-clock deadline; the supervisor SIGKILLs the whole sandbox.
    pub wall_ms: u64,
    /// Address-space ceiling (RLIMIT_AS) for the supervisor child and worker.
    pub memory_bytes: u64,
    /// Bytes the worker may write to stdout before it is killed.
    pub output_bytes: usize,
    /// Worker descriptor ceiling. The pre-exec `bwrap` supervisor child gets
    /// this plus the mapped-file count plus 16; the worker lowers itself to
    /// exactly this value.
    pub max_fds: u64,
    /// Bytes of worker stderr retained for diagnostics.
    pub stderr_bytes: usize,
    /// Time allowed to reap the sandbox after a kill.
    pub cleanup_ms: u64,
    /// Install the supervisor-side seccomp filter (default). `bwrap` loads it
    /// before it executes the worker, so a hostile native worker that never
    /// installs its own filter is still denied process creation, sockets,
    /// tracing, namespace/mount manipulation and the other escape syscalls
    /// (killed with SIGSYS, reported as `MX614`). Turning it off exists only to
    /// measure the namespace layer in isolation: `IsolatedExpander::new`
    /// refuses a sandbox without the filter, so macro expansion never runs
    /// without it.
    pub syscall_filter: bool,
}

impl Default for SandboxLimits {
    fn default() -> Self {
        Self {
            cpu_ms: 10_000,
            wall_ms: 20_000,
            memory_bytes: 1 << 30,
            output_bytes: 16 * 1024 * 1024,
            max_fds: 16,
            stderr_bytes: 8192,
            cleanup_ms: 2_000,
            syscall_filter: true,
        }
    }
}

impl SandboxLimits {
    fn validate(&self) -> Result<(), MacroError> {
        if self.cpu_ms == 0
            || self.wall_ms == 0
            || self.memory_bytes < (128 << 20)
            || self.output_bytes < 1024
            || self.max_fds < 3
            || self.cleanup_ms < 100
        {
            return Err(MacroError::new(
                "MX202",
                "sandbox limits: cpu/wall must be nonzero, memory >= 128 MiB, output >= 1 KiB, fds >= 3, cleanup >= 100 ms",
                None,
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewedBinary {
    pub path: PathBuf,
    pub sha256: String,
}

/// The reviewed worker: binary digest plus the digest of every dynamic
/// dependency, keyed by the path it is mapped at inside the sandbox.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerReview {
    pub binary: ReviewedBinary,
    pub dependencies: Vec<(String, String)>,
}

fn read_bounded(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() || meta.len() > max {
        return Err(format!("{} is not a bounded regular file", path.display()));
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() as u64 > max {
        return Err(format!("{} grew while reading", path.display()));
    }
    Ok(bytes)
}

/// Hash a binary to produce the identity a caller then pins.
pub fn inspect_binary(path: &Path) -> Result<ReviewedBinary, MacroError> {
    let bytes = read_bounded(path, MAX_BINARY_BYTES).map_err(identity)?;
    Ok(ReviewedBinary {
        path: path.to_owned(),
        sha256: sha256_hex(&bytes),
    })
}

/// Hash the worker and resolve its ELF dependency closure.
pub fn inspect_worker(path: &Path) -> Result<WorkerReview, MacroError> {
    let bytes = read_bounded(path, MAX_BINARY_BYTES).map_err(identity)?;
    let dependencies = collect_dependencies(&bytes)?
        .into_iter()
        .map(|(dest, content)| (dest, sha256_hex(&content)))
        .collect();
    Ok(WorkerReview {
        binary: ReviewedBinary {
            path: path.to_owned(),
            sha256: sha256_hex(&bytes),
        },
        dependencies,
    })
}

// --- ELF dependency closure -------------------------------------------------

struct ElfInfo {
    interp: Option<String>,
    needed: Vec<String>,
}

fn le16(b: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        b.get(off..off.checked_add(2)?)?.try_into().ok()?,
    ))
}
fn le32(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        b.get(off..off.checked_add(4)?)?.try_into().ok()?,
    ))
}
fn le64(b: &[u8], off: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        b.get(off..off.checked_add(8)?)?.try_into().ok()?,
    ))
}
fn cstr_at(b: &[u8], off: usize) -> Option<String> {
    let tail = b.get(off..)?;
    let end = tail.iter().position(|c| *c == 0)?;
    String::from_utf8(tail[..end].to_vec()).ok()
}

fn parse_elf(bytes: &[u8]) -> Result<ElfInfo, MacroError> {
    let bad = || identity("unsupported or malformed ELF dynamic section");
    if bytes.get(..4) != Some(b"\x7fELF") || bytes.get(4) != Some(&2) || bytes.get(5) != Some(&1) {
        return Err(bad());
    }
    let phoff = le64(bytes, 0x20).ok_or_else(bad)? as usize;
    let phentsize = le16(bytes, 0x36).ok_or_else(bad)? as usize;
    let phnum = le16(bytes, 0x38).ok_or_else(bad)? as usize;
    if phentsize < 56 || phnum > 256 {
        return Err(bad());
    }
    let mut loads: Vec<(u64, u64, u64)> = Vec::new();
    let mut interp = None;
    let mut dynamic = None;
    for i in 0..phnum {
        let base = phoff
            .checked_add(i.checked_mul(phentsize).ok_or_else(bad)?)
            .ok_or_else(bad)?;
        let kind = le32(bytes, base).ok_or_else(bad)?;
        let offset = le64(bytes, base + 8).ok_or_else(bad)?;
        let vaddr = le64(bytes, base + 16).ok_or_else(bad)?;
        let filesz = le64(bytes, base + 32).ok_or_else(bad)?;
        match kind {
            1 => loads.push((vaddr, offset, filesz)),
            2 => dynamic = Some((offset as usize, filesz as usize)),
            3 => interp = Some(cstr_at(bytes, offset as usize).ok_or_else(bad)?),
            _ => {}
        }
    }
    let Some((dyn_off, dyn_size)) = dynamic else {
        return Ok(ElfInfo {
            interp,
            needed: Vec::new(),
        });
    };
    let mut strtab = None;
    let mut needed_offsets = Vec::new();
    for entry in 0..(dyn_size / 16).min(4096) {
        let at = dyn_off + entry * 16;
        let tag = le64(bytes, at).ok_or_else(bad)? as i64;
        let value = le64(bytes, at + 8).ok_or_else(bad)?;
        match tag {
            0 => break,
            1 => needed_offsets.push(value as usize),
            5 => strtab = Some(value),
            // A search path would let the loader leave the reviewed closure.
            15 | 29 => {
                return Err(identity(
                    "worker or dependency has RPATH/RUNPATH; not admitted",
                ));
            }
            _ => {}
        }
    }
    let mut needed = Vec::new();
    if !needed_offsets.is_empty() {
        let vaddr = strtab.ok_or_else(bad)?;
        let file_offset = loads
            .iter()
            .find(|(v, _, size)| vaddr >= *v && vaddr - *v < *size)
            .map(|(v, o, _)| (o + (vaddr - v)) as usize)
            .ok_or_else(bad)?;
        for offset in needed_offsets {
            needed.push(
                cstr_at(bytes, file_offset.checked_add(offset).ok_or_else(bad)?).ok_or_else(bad)?,
            );
        }
    }
    Ok(ElfInfo { interp, needed })
}

fn collect_dependencies(worker: &[u8]) -> Result<Vec<(String, Vec<u8>)>, MacroError> {
    let info = parse_elf(worker)?;
    let mut queue: Vec<String> = Vec::new();
    queue.extend(info.interp);
    queue.extend(info.needed);
    let mut found: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    while let Some(name) = queue.pop() {
        let mut resolved = None;
        if name.starts_with('/') {
            if let Ok(bytes) = read_bounded(Path::new(&name), MAX_BINARY_BYTES) {
                resolved = Some((name.clone(), bytes));
            }
        } else if !name.contains('/') && !name.is_empty() {
            for dir in LIBRARY_DIRS {
                let dest = format!("{dir}/{name}");
                if found.contains_key(&dest) {
                    resolved = Some((dest, Vec::new()));
                    break;
                }
                if let Ok(bytes) = read_bounded(Path::new(&dest), MAX_BINARY_BYTES) {
                    resolved = Some((dest, bytes));
                    break;
                }
            }
        }
        let Some((dest, bytes)) = resolved else {
            return Err(identity(format!("dynamic dependency {name} was not found")));
        };
        if found.contains_key(&dest) {
            continue;
        }
        if found.len() >= MAX_DEPENDENCIES {
            return Err(identity("too many dynamic dependencies"));
        }
        queue.extend(parse_elf(&bytes)?.needed);
        found.insert(dest, bytes);
    }
    Ok(found.into_iter().collect())
}

struct LoadedWorker {
    bytes: Vec<u8>,
    dependencies: Vec<(String, Vec<u8>)>,
}

fn load_worker(review: &WorkerReview) -> Result<LoadedWorker, MacroError> {
    let bytes = read_bounded(&review.binary.path, MAX_BINARY_BYTES).map_err(identity)?;
    if sha256_hex(&bytes) != review.binary.sha256 {
        return Err(identity(format!(
            "worker {} does not match its reviewed digest",
            review.binary.path.display()
        )));
    }
    let dependencies = collect_dependencies(&bytes)?;
    let actual: Vec<(String, String)> = dependencies
        .iter()
        .map(|(dest, content)| (dest.clone(), sha256_hex(content)))
        .collect();
    if actual != review.dependencies {
        return Err(identity(
            "worker dependency closure differs from the reviewed identities",
        ));
    }
    Ok(LoadedWorker {
        bytes,
        dependencies,
    })
}

// --- Supervisor --------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitKind {
    Exited(i32),
    Signaled(i32),
}

impl ExitKind {
    /// `bwrap` reports a signaled sandbox child as exit status 128 + signal.
    pub fn signal(self) -> Option<i32> {
        match self {
            Self::Signaled(s) => Some(s),
            Self::Exited(c) if c > 128 && c <= 128 + 64 => Some(c - 128),
            Self::Exited(_) => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SandboxRun {
    pub exit: ExitKind,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub observation: SandboxObservation,
}

/// One reviewed program in one sandbox. Argv and environment are fixed (the
/// program takes no arguments; bubblewrap supplies only `PWD=/` after clearing
/// inherited variables); the only input is the bytes written to its stdin.
#[derive(Clone, Debug)]
pub struct Sandbox {
    pub bwrap: ReviewedBinary,
    pub program: WorkerReview,
    pub limits: SandboxLimits,
}

fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

fn set_nonblocking(fd: i32) {
    // SAFETY: fcntl on a descriptor this function owns the use of.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
    }
}

fn memfd(bytes: &[u8]) -> Result<File, MacroError> {
    // SAFETY: the name is NUL-terminated; the returned descriptor is owned by `File`.
    let fd = unsafe { libc::memfd_create(c"khan-macro-data".as_ptr(), 1) };
    if fd < 0 {
        return Err(unsupported(format!(
            "memfd_create failed: errno {}",
            errno()
        )));
    }
    let mut file = unsafe { File::from_raw_fd(fd) };
    file.write_all(bytes)
        .and_then(|()| file.seek(SeekFrom::Start(0)).map(|_| ()))
        .map_err(|e| unsupported(format!("memfd write failed: {e}")))?;
    Ok(file)
}

fn host_namespace(path: &str) -> Option<u64> {
    let link = std::fs::read_link(path).ok()?;
    let text = link.to_str()?;
    text.split_once('[')?.1.strip_suffix(']')?.parse().ok()
}

fn parse_info(info: &str) -> (Option<u64>, Vec<(String, u64)>) {
    let mut pid = None;
    let mut namespaces = Vec::new();
    for line in info.lines() {
        let line = line.trim().trim_end_matches(',');
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim().trim_matches('"');
        let Ok(value) = value.trim().parse::<u64>() else {
            continue;
        };
        if key == "child-pid" {
            pid = Some(value);
        } else if let Some(name) = key.strip_suffix("-namespace") {
            namespaces.push((name.to_owned(), value));
        }
    }
    (pid, namespaces)
}

struct Reaped {
    status: i32,
    cpu_ms: u64,
}

fn kill_sandbox(pid: i32) {
    // SAFETY: signalling the process group and process this supervisor created.
    unsafe {
        libc::kill(-pid, libc::SIGKILL);
        libc::kill(pid, libc::SIGKILL);
    }
}

fn try_reap(pid: i32) -> Result<Option<Reaped>, MacroError> {
    let mut status = 0i32;
    // SAFETY: zeroed rusage is a valid out-parameter.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: wait4 with valid out-pointers for the child this supervisor owns.
    let rc = unsafe { libc::wait4(pid, &mut status, libc::WNOHANG, &mut usage) };
    if rc == pid {
        let micros = |t: libc::timeval| (t.tv_sec as u64) * 1_000_000 + t.tv_usec as u64;
        return Ok(Some(Reaped {
            status,
            cpu_ms: (micros(usage.ru_utime) + micros(usage.ru_stime)) / 1000,
        }));
    }
    if rc < 0 && errno() != libc::EINTR {
        return Err(MacroError::new(
            "MX623",
            format!("waiting for the sandbox failed: errno {}", errno()),
            None,
        ));
    }
    Ok(None)
}

fn reap_after_kill(pid: i32, cleanup_ms: u64) -> Result<(), MacroError> {
    let deadline = Instant::now() + Duration::from_millis(cleanup_ms);
    loop {
        if try_reap(pid)?.is_some() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(MacroError::new(
                "MX623",
                "sandbox was not reaped within the cleanup allowance",
                None,
            ));
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

impl Sandbox {
    pub fn run(&self, stdin: &[u8]) -> Result<SandboxRun, MacroError> {
        let limits = &self.limits;
        limits.validate()?;
        // Pin bwrap by content and execute the very inode that was hashed.
        let bwrap_file = File::open(&self.bwrap.path).map_err(|e| {
            unsupported(format!(
                "cannot open bwrap {}: {e}",
                self.bwrap.path.display()
            ))
        })?;
        let mut bwrap_bytes = Vec::new();
        (&bwrap_file)
            .take(MAX_BINARY_BYTES)
            .read_to_end(&mut bwrap_bytes)
            .map_err(|e| unsupported(format!("cannot read bwrap: {e}")))?;
        if sha256_hex(&bwrap_bytes) != self.bwrap.sha256 {
            return Err(identity("bwrap does not match its reviewed digest"));
        }
        drop(bwrap_bytes);
        let loaded = load_worker(&self.program)?;

        let mut mapped: Vec<(String, File)> = vec![(WORKER_DEST.to_owned(), memfd(&loaded.bytes)?)];
        for (dest, content) in &loaded.dependencies {
            mapped.push((dest.clone(), memfd(content)?));
        }
        drop(loaded);

        // The filter the supervisor imposes from outside (bwrap loads it right
        // before executing the worker, after the namespaces exist). Execution
        // itself stays allowed because that exec is the first thing the filter
        // sees; every other process-creation and escape syscall is not.
        let filter_file = if limits.syscall_filter {
            let program = seccomp_program(true).map_err(unsupported)?;
            let mut bytes = Vec::with_capacity(program.len() * 8);
            for instruction in &program {
                bytes.extend_from_slice(&instruction.code.to_ne_bytes());
                bytes.push(instruction.jt);
                bytes.push(instruction.jf);
                bytes.extend_from_slice(&instruction.k.to_ne_bytes());
            }
            Some(memfd(&bytes)?)
        } else {
            None
        };

        let mut pipe = [0i32; 2];
        // SAFETY: pipe2 fills two descriptors on success.
        if unsafe { libc::pipe2(pipe.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            return Err(unsupported(format!("pipe2 failed: errno {}", errno())));
        }
        // SAFETY: both descriptors were just created and are owned here.
        let (info_read, info_write) =
            unsafe { (OwnedFd::from_raw_fd(pipe[0]), OwnedFd::from_raw_fd(pipe[1])) };

        let mut command = Command::new(format!("/proc/self/fd/{}", bwrap_file.as_raw_fd()));
        command.arg0("bwrap").env_clear();
        command.args([
            "--unshare-all",
            "--die-with-parent",
            "--new-session",
            "--clearenv",
            "--cap-drop",
            "ALL",
        ]);
        command
            .arg("--info-fd")
            .arg(info_write.as_raw_fd().to_string());
        if let Some(filter) = &filter_file {
            command.arg("--seccomp").arg(filter.as_raw_fd().to_string());
        }
        for (dest, file) in &mapped {
            command
                .args(["--perms", "0555", "--ro-bind-data"])
                .arg(file.as_raw_fd().to_string())
                .arg(dest);
        }
        command.args(["--remount-ro", "/", "--chdir", "/", "--", WORKER_DEST]);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command.process_group(0);

        let mut keep: Vec<i32> = mapped.iter().map(|(_, f)| f.as_raw_fd()).collect();
        keep.push(info_write.as_raw_fd());
        if let Some(filter) = &filter_file {
            keep.push(filter.as_raw_fd());
        }
        keep.sort_unstable();
        let cpu_secs = limits.cpu_ms.div_ceil(1000).max(1);
        let memory = limits.memory_bytes;
        let nofile = limits.max_fds + mapped.len() as u64 + 16;
        // SAFETY: the closure only calls async-signal-safe functions and does not allocate.
        unsafe {
            command.pre_exec(move || {
                // Close inherited authority: everything except the explicit
                // data/info descriptors becomes close-on-exec.
                let mut next: libc::c_uint = 3;
                for fd in &keep {
                    let fd = *fd as libc::c_uint;
                    if fd > next {
                        libc::syscall(libc::SYS_close_range, next, fd - 1, CLOSE_RANGE_CLOEXEC);
                    }
                    if libc::fcntl(fd as i32, libc::F_SETFD, 0) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    next = fd + 1;
                }
                libc::syscall(
                    libc::SYS_close_range,
                    next,
                    libc::c_uint::MAX,
                    CLOSE_RANGE_CLOEXEC,
                );
                for (resource, soft, hard) in [
                    (libc::RLIMIT_CORE, 0u64, 0u64),
                    (libc::RLIMIT_CPU, cpu_secs, cpu_secs + 1),
                    (libc::RLIMIT_AS, memory, memory),
                    (libc::RLIMIT_NOFILE, nofile, nofile),
                    (libc::RLIMIT_MEMLOCK, 0u64, 0u64),
                    (libc::RLIMIT_MSGQUEUE, 0u64, 0u64),
                ] {
                    let limit = libc::rlimit {
                        rlim_cur: soft,
                        rlim_max: hard,
                    };
                    if libc::setrlimit(resource, &limit) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        let started = Instant::now();
        let mut child = command
            .spawn()
            .map_err(|e| unsupported(format!("cannot execute pinned bwrap: {e}")))?;
        let pid = child.id() as i32;
        drop(info_write);
        drop(mapped);
        drop(filter_file);
        drop(bwrap_file);

        let deadline = started + Duration::from_millis(limits.wall_ms);
        let mut stdin_fd: Option<OwnedFd> = child.stdin.take().map(OwnedFd::from);
        let mut stdout_fd: Option<OwnedFd> = child.stdout.take().map(OwnedFd::from);
        let mut stderr_fd: Option<OwnedFd> = child.stderr.take().map(OwnedFd::from);
        let mut info_fd: Option<OwnedFd> = Some(info_read);
        for fd in [&stdin_fd, &stdout_fd, &stderr_fd, &info_fd]
            .into_iter()
            .flatten()
        {
            set_nonblocking(fd.as_raw_fd());
        }
        let mut sent = 0usize;
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut info = Vec::new();
        let mut namespaces: Vec<(String, u64, u64)> = Vec::new();
        let mut info_done = false;
        let mut chunk = vec![0u8; 65536];

        let fail = |code: &'static str, budget: &'static str, message: String| -> MacroError {
            kill_sandbox(pid);
            match reap_after_kill(pid, limits.cleanup_ms) {
                Ok(()) => MacroError::budget(code, budget, message, None),
                Err(cleanup) => cleanup,
            }
        };

        loop {
            if stdin_fd.is_some() && sent >= stdin.len() {
                stdin_fd = None;
            }
            let mut fds: Vec<libc::pollfd> = Vec::with_capacity(4);
            let mut kinds: Vec<u8> = Vec::with_capacity(4);
            for (kind, fd, events) in [
                (0u8, &stdin_fd, libc::POLLOUT),
                (1, &stdout_fd, libc::POLLIN),
                (2, &stderr_fd, libc::POLLIN),
                (3, &info_fd, libc::POLLIN),
            ] {
                if let Some(fd) = fd {
                    fds.push(libc::pollfd {
                        fd: fd.as_raw_fd(),
                        events,
                        revents: 0,
                    });
                    kinds.push(kind);
                }
            }
            if fds.is_empty() {
                break;
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(fail(
                    "MX610",
                    "wall-time",
                    format!(
                        "sandbox exceeded the {} ms wall-time budget",
                        limits.wall_ms
                    ),
                ));
            }
            let wait = (deadline - now).as_millis().min(1000) as i32 + 1;
            // SAFETY: `fds` is a valid array of `fds.len()` pollfd structures.
            let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, wait) };
            if rc < 0 {
                if errno() == libc::EINTR {
                    continue;
                }
                return Err(fail(
                    "MX621",
                    "wall-time",
                    format!("poll failed: errno {}", errno()),
                ));
            }
            for (pfd, kind) in fds.iter().zip(&kinds) {
                if pfd.revents == 0 {
                    continue;
                }
                match *kind {
                    0 => {
                        let end = (sent + chunk.len()).min(stdin.len());
                        // SAFETY: the slice is valid for the stated length.
                        let n = unsafe {
                            libc::write(pfd.fd, stdin[sent..end].as_ptr().cast(), end - sent)
                        };
                        if n >= 0 {
                            sent += n as usize;
                        } else if !matches!(errno(), libc::EAGAIN | libc::EINTR) {
                            stdin_fd = None;
                        }
                    }
                    _ => {
                        // SAFETY: `chunk` is valid for `chunk.len()` bytes.
                        let n =
                            unsafe { libc::read(pfd.fd, chunk.as_mut_ptr().cast(), chunk.len()) };
                        if n < 0 && matches!(errno(), libc::EAGAIN | libc::EINTR) {
                            continue;
                        }
                        let closed = n <= 0;
                        let data = &chunk[..n.max(0) as usize];
                        match *kind {
                            1 => {
                                stdout.extend_from_slice(data);
                                if stdout.len() > limits.output_bytes {
                                    return Err(fail(
                                        "MX613",
                                        "output-size",
                                        format!(
                                            "sandbox wrote more than {} output bytes",
                                            limits.output_bytes
                                        ),
                                    ));
                                }
                                if closed {
                                    stdout_fd = None;
                                }
                            }
                            2 => {
                                let room = limits.stderr_bytes.saturating_sub(stderr.len());
                                stderr.extend_from_slice(&data[..data.len().min(room)]);
                                if closed {
                                    stderr_fd = None;
                                }
                            }
                            _ => {
                                if info.len() < 8192 {
                                    info.extend_from_slice(
                                        &data[..data.len().min(8192 - info.len())],
                                    );
                                }
                                if closed {
                                    info_fd = None;
                                }
                            }
                        }
                    }
                }
            }
            if !info_done && info.ends_with(b"}\n") {
                info_done = true;
                let text = String::from_utf8_lossy(&info).into_owned();
                let (child_pid, reported) = parse_info(&text);
                for (name, sandbox) in &reported {
                    if let Some(host) = host_namespace(&format!("/proc/self/ns/{name}")) {
                        namespaces.push((name.clone(), host, *sandbox));
                    }
                }
                if let Some(child_pid) = child_pid
                    && let (Some(host), Some(sandbox)) = (
                        host_namespace("/proc/self/ns/user"),
                        host_namespace(&format!("/proc/{child_pid}/ns/user")),
                    )
                {
                    namespaces.push(("user".to_owned(), host, sandbox));
                }
            }
        }

        // All pipes closed: wait for the sandbox to exit within the deadline.
        let reaped = loop {
            if let Some(reaped) = try_reap(pid)? {
                break reaped;
            }
            if Instant::now() >= deadline {
                return Err(fail(
                    "MX610",
                    "wall-time",
                    format!(
                        "sandbox exceeded the {} ms wall-time budget",
                        limits.wall_ms
                    ),
                ));
            }
            std::thread::sleep(Duration::from_millis(1));
        };
        let wall_ms = started.elapsed().as_millis() as u64;
        let exit = if libc::WIFEXITED(reaped.status) {
            ExitKind::Exited(libc::WEXITSTATUS(reaped.status))
        } else {
            ExitKind::Signaled(libc::WTERMSIG(reaped.status))
        };
        let stderr_text = String::from_utf8_lossy(&stderr).into_owned();
        if let Some(signal) = exit.signal() {
            if signal == libc::SIGSYS {
                return Err(MacroError::new(
                    "MX614",
                    "sandbox killed the worker for a forbidden system call (seccomp SIGSYS)",
                    None,
                ));
            }
            // A worker that ignores SIGXCPU is stopped by the hard limit's SIGKILL one
            // second later. `wait4` does not see a grandchild's CPU time, so the wall time
            // that elapsed under that limit is the evidence: nothing but the kernel
            // (this supervisor's own kills returned earlier) sends the SIGKILL.
            let soft_cpu_ms = limits.cpu_ms.div_ceil(1000).max(1) * 1000;
            if signal == libc::SIGXCPU
                || (signal == libc::SIGKILL
                    && (reaped.cpu_ms + 250 >= limits.cpu_ms || wall_ms + 250 >= soft_cpu_ms))
            {
                return Err(MacroError::budget(
                    "MX611",
                    "cpu-time",
                    format!("sandbox exceeded the {} ms CPU-time budget", limits.cpu_ms),
                    None,
                ));
            }
            if signal == libc::SIGABRT && stderr_text.contains("memory allocation of") {
                return Err(MacroError::budget(
                    "MX612",
                    "memory",
                    format!(
                        "sandbox exhausted its {} byte address-space budget",
                        limits.memory_bytes
                    ),
                    None,
                ));
            }
        }
        if namespaces.is_empty() {
            return Err(unsupported(format!(
                "bwrap reported no namespaces (exit {exit:?}): {}",
                stderr_text.trim()
            )));
        }
        let observed: Vec<&str> = namespaces.iter().map(|(n, _, _)| n.as_str()).collect();
        for required in ["ipc", "mnt", "net", "pid", "uts"] {
            if !observed.contains(&required) {
                return Err(unsupported(format!(
                    "namespace {required} was not isolated"
                )));
            }
        }
        if let Some((name, host, _)) = namespaces.iter().find(|(_, host, sandbox)| host == sandbox)
        {
            return Err(unsupported(format!(
                "namespace {name} is shared with the host ({host})"
            )));
        }
        let observation = SandboxObservation {
            bwrap_sha256: self.bwrap.sha256.clone(),
            worker_sha256: self.program.binary.sha256.clone(),
            worker_dependencies: self.program.dependencies.clone(),
            namespaces,
            limits: vec![
                ("cpu_ms".to_owned(), limits.cpu_ms),
                ("wall_ms".to_owned(), limits.wall_ms),
                ("memory_bytes".to_owned(), limits.memory_bytes),
                ("output_bytes".to_owned(), limits.output_bytes as u64),
                ("max_fds".to_owned(), limits.max_fds),
                ("stderr_bytes".to_owned(), limits.stderr_bytes as u64),
                ("cleanup_ms".to_owned(), limits.cleanup_ms),
                (
                    "supervisor_seccomp_filter".to_owned(),
                    u64::from(limits.syscall_filter),
                ),
            ],
            worker_reported: Vec::new(),
            cpu_ms_used: reaped.cpu_ms,
            wall_ms_used: wall_ms,
        };
        Ok(SandboxRun {
            exit,
            stdout,
            stderr,
            observation,
        })
    }
}

/// Expansion in the sandboxed worker. The result carries the observation of
/// this run; nothing outside the worker's response and the host's own
/// observations contributes to it, and every claim in the response is
/// re-verified before it is returned.
#[derive(Clone, Debug)]
pub struct IsolatedExpander {
    sandbox: Sandbox,
}

impl IsolatedExpander {
    pub fn new(
        bwrap: ReviewedBinary,
        worker: WorkerReview,
        limits: SandboxLimits,
    ) -> Result<Self, MacroError> {
        limits.validate()?;
        if !limits.syscall_filter {
            return Err(MacroError::new(
                "MX202",
                "isolated macro expansion requires the supervisor seccomp filter",
                None,
            ));
        }
        Ok(Self {
            sandbox: Sandbox {
                bwrap,
                program: worker,
                limits,
            },
        })
    }

    pub fn sandbox(&self) -> &Sandbox {
        &self.sandbox
    }

    pub fn expand(&self, request: &ExpandRequest) -> Result<Expansion, MacroError> {
        request.validate()?;
        let payload = encode_request(request)?;
        let mut frame = Writer::new(WORKER_REQUEST_MAGIC);
        frame.u64(self.sandbox.limits.max_fds);
        frame.u64(self.sandbox.limits.cpu_ms);
        frame.bytes(&payload);
        let run = self.sandbox.run(&frame.0)?;
        let stderr = String::from_utf8_lossy(&run.stderr).trim().to_owned();
        match run.exit {
            ExitKind::Exited(0) => {}
            ExitKind::Exited(70) => {
                return Err(MacroError::new(
                    "MX624",
                    format!("worker refused to run (setup failure): {stderr}"),
                    None,
                ));
            }
            other => {
                return Err(MacroError::new(
                    "MX621",
                    format!("worker terminated abnormally ({other:?}): {stderr}"),
                    None,
                ));
            }
        }
        let mut r = Reader::new(&run.stdout, WORKER_RESPONSE_MAGIC, "MX620")?;
        let reported = read_pairs(&mut r)?;
        let tag = r.u8()?;
        let blob = r.bytes()?;
        r.finish()?;
        if tag == 1 {
            return Err(decode_error(blob)?);
        }
        if tag != 0 {
            return Err(MacroError::new(
                "MX620",
                "unknown worker response tag",
                None,
            ));
        }
        let untrusted = decode_expansion(blob, "MX620")?;
        if untrusted.manifest.execution != Execution::InProcess || untrusted.manifest.from_cache {
            return Err(MacroError::new(
                "MX622",
                "worker response claims an execution context the host did not observe",
                None,
            ));
        }
        validate_expansion(request, &untrusted)?;
        let mut observation = run.observation;
        observation.worker_reported = reported;
        Ok(Expansion::mint_observed(
            untrusted,
            Execution::Sandbox(observation),
        ))
    }

    /// Two independent reviewed producers (for example separately built workers,
    /// each in its own sandbox) must derive the identical expansion. A single
    /// pinned worker that is itself compromised could lie consistently; agreement
    /// across independently reviewed builds is what narrows that.
    pub fn expand_cross_checked(
        &self,
        verifier: &IsolatedExpander,
        request: &ExpandRequest,
    ) -> Result<Expansion, MacroError> {
        let first = self.expand(request)?;
        let second = verifier.expand(request)?;
        if !first.derives_same_as(&second.to_untrusted()) {
            return Err(MacroError::new(
                "MX622",
                "independent isolated producers derived different expansions",
                None,
            ));
        }
        Ok(first)
    }
}

/// The four captured artifacts of a private macro source bundle.
#[derive(Clone, Copy, Debug)]
pub struct BundleBytes<'a> {
    pub request: &'a [u8],
    pub expanded: &'a [u8],
    pub span_map: &'a [u8],
    pub manifest: &'a [u8],
}

/// Manifest lines that describe the derivation. Everything from the
/// `os-isolation` line on records one particular run (namespaces, limits, timing)
/// and `from-cache` records where the result came from; neither is derived.
fn derivation_lines(manifest: &str) -> Vec<&str> {
    manifest
        .lines()
        .take_while(|line| !line.starts_with("os-isolation "))
        .filter(|line| !line.starts_with("from-cache "))
        .collect()
}

impl IsolatedExpander {
    /// Independently rederive a captured bundle: decode its canonical request,
    /// run it through this reviewed worker in a fresh sandbox, and require the
    /// expanded bytes, the span map, the request and the derivation part of the
    /// manifest to be byte-identical to the captured ones. A bundle whose digests
    /// were rewritten consistently around forged output has no matching
    /// derivation and fails `MX622`. The returned expansion is this fresh run's,
    /// so its observation names the worker and bwrap that actually ran.
    pub fn rederive_bundle(&self, bundle: BundleBytes<'_>) -> Result<Expansion, MacroError> {
        let differs = |what: &str| {
            MacroError::new(
                "MX622",
                format!("captured {what} differs from the independent rederivation"),
                None,
            )
        };
        let request = decode_request(bundle.request)?;
        if encode_request(&request)? != bundle.request {
            return Err(MacroError::new(
                "MX620",
                "captured request is not in canonical form",
                None,
            ));
        }
        let fresh = self.expand(&request)?;
        let derived = fresh.source_bundle(&request)?;
        if derived.expanded().as_bytes() != bundle.expanded {
            return Err(differs("expanded source"));
        }
        if derived.span_map_bytes() != bundle.span_map {
            return Err(differs("span map"));
        }
        let captured = std::str::from_utf8(bundle.manifest)
            .map_err(|_| MacroError::new("MX620", "captured manifest is not UTF-8", None))?;
        if derivation_lines(derived.manifest_text()) != derivation_lines(captured) {
            return Err(differs("manifest derivation record"));
        }
        Ok(fresh)
    }

    /// Rederive with this reviewed worker and require a second, separately built
    /// reviewed worker to reproduce the captured bundle and to agree with the
    /// first. A verifier whose worker bytes equal this one's is the same build,
    /// not an independent check, and is refused `MX602`. Returns both fresh
    /// expansions, primary first.
    pub fn rederive_bundle_cross_checked(
        &self,
        verifier: &IsolatedExpander,
        bundle: BundleBytes<'_>,
    ) -> Result<(Expansion, Expansion), MacroError> {
        if self.sandbox.program.binary.sha256 == verifier.sandbox.program.binary.sha256 {
            return Err(MacroError::new(
                "MX602",
                "the verifier worker has the same bytes as the primary worker; a separately built worker is required",
                None,
            ));
        }
        let first = self.rederive_bundle(bundle)?;
        let second = verifier.rederive_bundle(bundle)?;
        if !first.derives_same_as(&second.to_untrusted()) {
            return Err(MacroError::new(
                "MX622",
                "independently built workers derived different expansions",
                None,
            ));
        }
        Ok((first, second))
    }
}

// --- Declared file inputs ----------------------------------------------------

/// Capture one file under an explicit root as a digest-pinned input: relative
/// components only, every component opened with `O_NOFOLLOW` (so symlinks and
/// `..` cannot widen scope), regular files only, bounded, hashed, compared to
/// the pin.
pub fn capture_input(
    root: &Path,
    relative: &str,
    name: &str,
    kind: InputKind,
    pinned_sha256: &str,
    max_bytes: usize,
) -> Result<DeclaredInput, MacroError> {
    let fail = |message: String| MacroError::new("MX205", message, None);
    if relative.is_empty() || relative.starts_with('/') || relative.contains('\0') {
        return Err(fail("declared input path must be relative".to_owned()));
    }
    let components: Vec<&str> = relative.split('/').collect();
    if components
        .iter()
        .any(|c| c.is_empty() || *c == "." || *c == "..")
    {
        return Err(fail(format!(
            "declared input path {relative:?} has an escaping or empty component"
        )));
    }
    let root_c = CString::new(root.as_os_str().as_encoded_bytes())
        .map_err(|_| fail("root path contains NUL".to_owned()))?;
    // SAFETY: valid NUL-terminated path; ownership passes to OwnedFd.
    let root_fd = unsafe {
        libc::open(
            root_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if root_fd < 0 {
        return Err(fail(format!(
            "cannot open input root {}: errno {}",
            root.display(),
            errno()
        )));
    }
    // SAFETY: just opened above.
    let mut current = unsafe { OwnedFd::from_raw_fd(root_fd) };
    for (index, component) in components.iter().enumerate() {
        let last = index + 1 == components.len();
        let c = CString::new(*component).map_err(|_| fail("component contains NUL".to_owned()))?;
        let flags = libc::O_RDONLY
            | libc::O_NOFOLLOW
            | libc::O_CLOEXEC
            | if last {
                libc::O_NONBLOCK
            } else {
                libc::O_DIRECTORY
            };
        // SAFETY: `current` is an open directory; `c` is NUL-terminated.
        let fd = unsafe { libc::openat(current.as_raw_fd(), c.as_ptr(), flags) };
        if fd < 0 {
            return Err(fail(format!(
                "cannot open {relative:?} without following links: errno {}",
                errno()
            )));
        }
        // SAFETY: just opened above.
        current = unsafe { OwnedFd::from_raw_fd(fd) };
    }
    let file = File::from(current);
    let meta = file
        .metadata()
        .map_err(|e| fail(format!("{relative}: {e}")))?;
    if !meta.is_file() || meta.len() > max_bytes as u64 {
        return Err(fail(format!(
            "{relative:?} is not a regular file within {max_bytes} bytes"
        )));
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(max_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| fail(format!("{relative}: {e}")))?;
    if bytes.len() > max_bytes {
        return Err(fail(format!("{relative:?} grew while reading")));
    }
    DeclaredInput::new(name, kind, pinned_sha256, bytes)
}

// --- Worker ------------------------------------------------------------------

/// The classic-BPF program shared by the worker's own filter and the
/// supervisor's. `allow_exec` admits `execve`/`execveat`, which the supervisor
/// filter needs because `bwrap` executes the worker after loading it.
#[cfg(target_arch = "x86_64")]
fn seccomp_program(allow_exec: bool) -> Result<Vec<libc::sock_filter>, String> {
    const AUDIT_ARCH_X86_64: u32 = 0xC000_003E;
    const LD_W_ABS: u16 = 0x20;
    const JEQ_K: u16 = 0x15;
    const JSET_K: u16 = 0x45;
    const RET_K: u16 = 0x06;
    // Reached only after the loader finished: no execution, process creation,
    // sockets, tracing, namespace/mount manipulation, io_uring/bpf, or key access.
    let mut denied: Vec<libc::c_long> = vec![
        libc::SYS_execve,
        libc::SYS_execveat,
        libc::SYS_fork,
        libc::SYS_vfork,
        libc::SYS_clone,
        libc::SYS_clone3,
        libc::SYS_socket,
        libc::SYS_socketpair,
        libc::SYS_connect,
        libc::SYS_bind,
        libc::SYS_listen,
        libc::SYS_accept,
        libc::SYS_accept4,
        libc::SYS_sendto,
        libc::SYS_sendmsg,
        libc::SYS_sendmmsg,
        libc::SYS_ptrace,
        libc::SYS_process_vm_readv,
        libc::SYS_process_vm_writev,
        libc::SYS_open_by_handle_at,
        libc::SYS_name_to_handle_at,
        libc::SYS_mount,
        libc::SYS_umount2,
        libc::SYS_pivot_root,
        libc::SYS_chroot,
        libc::SYS_setns,
        libc::SYS_unshare,
        libc::SYS_io_uring_setup,
        libc::SYS_io_uring_enter,
        libc::SYS_io_uring_register,
        libc::SYS_bpf,
        libc::SYS_perf_event_open,
        libc::SYS_keyctl,
        libc::SYS_add_key,
        libc::SYS_request_key,
        libc::SYS_userfaultfd,
        libc::SYS_kexec_load,
        libc::SYS_init_module,
        libc::SYS_finit_module,
        libc::SYS_delete_module,
        libc::SYS_reboot,
        libc::SYS_mknod,
        libc::SYS_mknodat,
    ];
    if allow_exec {
        denied.retain(|number| *number != libc::SYS_execve && *number != libc::SYS_execveat);
    }
    let stmt = |code: u16, k: u32| libc::sock_filter {
        code,
        jt: 0,
        jf: 0,
        k,
    };
    let jump = |code: u16, k: u32, jt: u8, jf: u8| libc::sock_filter { code, jt, jf, k };
    let kill_index = 6 + denied.len();
    let to_kill = |from: usize| (kill_index - (from + 1)) as u8;
    let mut program = vec![
        stmt(LD_W_ABS, 4),
        jump(JEQ_K, AUDIT_ARCH_X86_64, 1, 0),
        stmt(RET_K, libc::SECCOMP_RET_KILL_PROCESS),
        stmt(LD_W_ABS, 0),
        // x32 ABI syscalls carry bit 30: never admitted.
        jump(JSET_K, 0x4000_0000, to_kill(4), 0),
    ];
    for (i, number) in denied.iter().enumerate() {
        program.push(jump(JEQ_K, *number as u32, to_kill(5 + i), 0));
    }
    program.push(stmt(RET_K, libc::SECCOMP_RET_ALLOW));
    program.push(stmt(RET_K, libc::SECCOMP_RET_KILL_PROCESS));
    if program.len() != kill_index + 1 || denied.len() > 200 {
        return Err("internal seccomp program layout error".to_owned());
    }
    Ok(program)
}

#[cfg(target_arch = "x86_64")]
/// Install the exact filter the worker applies to the calling thread (no
/// thread sync). The worker is single-threaded, so this covers the process.
pub fn install_worker_seccomp() -> Result<(), String> {
    let mut program = seccomp_program(false)?;
    let fprog = libc::sock_fprog {
        len: program.len() as u16,
        filter: program.as_mut_ptr(),
    };
    // SAFETY: documented prctl contracts; `fprog` and `program` outlive the call.
    unsafe {
        if libc::prctl(
            libc::PR_SET_NO_NEW_PRIVS,
            1 as libc::c_ulong,
            0 as libc::c_ulong,
            0 as libc::c_ulong,
            0 as libc::c_ulong,
        ) != 0
        {
            return Err(format!("PR_SET_NO_NEW_PRIVS failed: errno {}", errno()));
        }
        if libc::prctl(
            libc::PR_SET_SECCOMP,
            libc::SECCOMP_MODE_FILTER as libc::c_ulong,
            &fprog as *const libc::sock_fprog as libc::c_ulong,
        ) != 0
        {
            return Err(format!(
                "installing the seccomp filter failed: errno {}",
                errno()
            ));
        }
        if libc::prctl(libc::PR_GET_SECCOMP) != 2 {
            return Err("seccomp filter mode was not confirmed".to_owned());
        }
    }
    Ok(())
}

#[cfg(not(target_arch = "x86_64"))]
fn seccomp_program(_allow_exec: bool) -> Result<Vec<libc::sock_filter>, String> {
    Err(
        "the sandbox seccomp filter is implemented for x86_64 only; refusing to run unfiltered"
            .to_owned(),
    )
}

#[cfg(not(target_arch = "x86_64"))]
pub fn install_worker_seccomp() -> Result<(), String> {
    Err(
        "the worker seccomp filter is implemented for x86_64 only; refusing to run unfiltered"
            .to_owned(),
    )
}

/// Soft limit `secs` (SIGXCPU), hard limit one second later (SIGKILL); never raised.
fn lower_cpu(secs: u64) -> Result<(), String> {
    let mut current = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: valid out-parameter.
    if unsafe { libc::getrlimit(libc::RLIMIT_CPU, &mut current) } != 0 {
        return Err(format!("getrlimit failed: errno {}", errno()));
    }
    let limit = libc::rlimit {
        rlim_cur: secs.min(current.rlim_max),
        rlim_max: secs.saturating_add(1).min(current.rlim_max),
    };
    // SAFETY: valid in-parameter.
    if unsafe { libc::setrlimit(libc::RLIMIT_CPU, &limit) } != 0 {
        return Err(format!("setrlimit failed: errno {}", errno()));
    }
    Ok(())
}

fn lower_limit(resource: libc::__rlimit_resource_t, value: u64) -> Result<(), String> {
    let mut current = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: valid out-parameter.
    if unsafe { libc::getrlimit(resource, &mut current) } != 0 {
        return Err(format!("getrlimit failed: errno {}", errno()));
    }
    let target = value.min(current.rlim_max);
    let limit = libc::rlimit {
        rlim_cur: target,
        rlim_max: target,
    };
    // SAFETY: valid in-parameter.
    if unsafe { libc::setrlimit(resource, &limit) } != 0 {
        return Err(format!("setrlimit failed: errno {}", errno()));
    }
    Ok(())
}

fn current_limit(resource: libc::__rlimit_resource_t) -> u64 {
    let mut current = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: valid out-parameter.
    unsafe { libc::getrlimit(resource, &mut current) };
    current.rlim_cur
}

fn open_descriptors() -> u64 {
    // SAFETY: fcntl(F_GETFD) only inspects a descriptor number.
    (3..256)
        .filter(|fd| unsafe { libc::fcntl(*fd, libc::F_GETFD) } != -1)
        .count() as u64
}

fn worker_run() -> Result<(), String> {
    // 1. Drop every inherited descriptor except stdio.
    // SAFETY: close_range only closes descriptors this process owns.
    if unsafe {
        libc::syscall(
            libc::SYS_close_range,
            3 as libc::c_uint,
            libc::c_uint::MAX,
            0 as libc::c_uint,
        )
    } != 0
    {
        for fd in 3..4096 {
            // SAFETY: closing an arbitrary descriptor number is harmless.
            unsafe { libc::close(fd) };
        }
    }
    let inherited_open = open_descriptors();

    // 2. Header, then limits, then the filter, then the untrusted payload.
    let mut header = [0u8; WORKER_HEADER_BYTES];
    std::io::stdin()
        .lock()
        .read_exact(&mut header)
        .map_err(|e| format!("cannot read request header: {e}"))?;
    if &header[..8] != WORKER_REQUEST_MAGIC {
        return Err("bad request magic".to_owned());
    }
    let word =
        |i: usize| u64::from_le_bytes(header[8 + 8 * i..16 + 8 * i].try_into().unwrap_or([0; 8]));
    let (max_fds, cpu_ms, length) = (word(0), word(1), word(2));
    if length > super::expand::MAX_REQUEST_BYTES as u64 || max_fds < 3 || cpu_ms == 0 {
        return Err("request header declares invalid limits".to_owned());
    }
    lower_limit(libc::RLIMIT_FSIZE, 0)?;
    lower_limit(libc::RLIMIT_CORE, 0)?;
    lower_limit(libc::RLIMIT_NOFILE, max_fds)?;
    lower_cpu(cpu_ms.div_ceil(1000).max(1))?;
    install_worker_seccomp()?;
    let reported = vec![
        ("seccomp_mode".to_owned(), 2),
        ("no_new_privs".to_owned(), 1),
        ("rlimit_fsize".to_owned(), current_limit(libc::RLIMIT_FSIZE)),
        ("rlimit_core".to_owned(), current_limit(libc::RLIMIT_CORE)),
        (
            "rlimit_nofile".to_owned(),
            current_limit(libc::RLIMIT_NOFILE),
        ),
        ("rlimit_cpu_s".to_owned(), current_limit(libc::RLIMIT_CPU)),
        ("inherited_fds_open".to_owned(), inherited_open),
    ];

    let mut payload = vec![0u8; length as usize];
    std::io::stdin()
        .lock()
        .read_exact(&mut payload)
        .map_err(|e| format!("cannot read request payload: {e}"))?;

    // 3. Expand and answer. Budget/grammar errors are normal responses.
    let outcome = decode_request(&payload).and_then(|request| expand(&request));
    let mut response = Writer::new(WORKER_RESPONSE_MAGIC);
    write_pairs(&mut response, &reported);
    match outcome {
        Ok(expansion) => {
            response.u8(0);
            response.bytes(&encode_expansion(&expansion));
        }
        Err(error) => {
            response.u8(1);
            response.bytes(&encode_error(&error));
        }
    }
    let mut stdout = std::io::stdout().lock();
    stdout
        .write_all(&response.0)
        .and_then(|()| stdout.flush())
        .map_err(|e| format!("cannot write response: {e}"))
}

/// Entry point of the `khan-macro-worker` binary. Exit 0: a response was
/// written. Exit 70: the worker could not establish its restrictions and
/// refused to run (it never continues unfiltered).
pub fn worker_main() -> std::process::ExitCode {
    match worker_run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(message) => {
            let _ = writeln!(std::io::stderr(), "khan-macro-worker: {message}");
            std::process::ExitCode::from(70)
        }
    }
}
