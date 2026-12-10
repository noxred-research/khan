//! Unprivileged discovery and termination of the descendants of a launched agent (Linux `/proc`).
//!
//! A process is killed only when it is **proven** to belong to the launch, by at least one of:
//!
//! 1. it is in the launched leader's process group (`pgrp` equals the leader's pid, which the
//!    client created with `process_group(0)`);
//! 2. its parent chain, read from `/proc/<pid>/stat`, reaches the launched leader. The leader is
//!    made a *child subreaper* at spawn, so a descendant that double-forks (or `setsid`s and is
//!    orphaned) re-parents to the leader instead of to init and stays in this chain while the
//!    leader lives;
//! 3. its initial environment (`/proc/<pid>/environ`) carries this launch's random 128-bit token
//!    [`LAUNCH_TOKEN_VAR`]. This finds descendants that detached and outlived the leader.
//!
//! Matching names, executables or arguments is never used. Identity is `(pid, starttime)`;
//! signals go through `pidfd_send_signal` after the identity is re-verified, so a recycled pid is
//! not signalled.
//!
//! Not guaranteed: a descendant that both scrubbed the token from its environment and was
//! orphaned after the leader died (or detached from the leader's tree some other way, e.g. by
//! asking a service manager to start it); processes owned by another uid; a kernel without
//! `/proc`. This is supervision, not a sandbox.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Read;
use std::time::{Duration, Instant};

/// Environment variable carrying the per-launch token. The environment policy cannot set it.
pub const LAUNCH_TOKEN_VAR: &str = "KHAN_ACP_LAUNCH_TOKEN";
/// TEST-PROFILE DEFAULT, pending owner approval: processes inspected per scan.
pub const MAX_SCANNED_PROCESSES: usize = 65_536;
/// TEST-PROFILE DEFAULT, pending owner approval: freeze rounds before the kill.
pub const MAX_SWEEP_ROUNDS: usize = 8;
/// TEST-PROFILE DEFAULT, pending owner approval: how long to wait for killed descendants to die.
pub const SWEEP_SETTLE_WAIT: Duration = Duration::from_millis(1000);
const MAX_ENVIRON_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProcId {
    pub pid: u32,
    pub starttime: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcStat {
    pub pid: u32,
    pub state: u8,
    pub ppid: u32,
    pub pgrp: u32,
    pub starttime: u64,
}

impl ProcStat {
    pub fn id(&self) -> ProcId {
        ProcId {
            pid: self.pid,
            starttime: self.starttime,
        }
    }

    fn dead(&self) -> bool {
        matches!(self.state, b'Z' | b'X')
    }
}

/// Parse `/proc/<pid>/stat`. The command name is parenthesised and may itself contain spaces and
/// parentheses, so fields are taken after the LAST `)`.
pub fn parse_stat(text: &str) -> Option<ProcStat> {
    let pid = text.split(' ').next()?.parse().ok()?;
    let rest = &text[text.rfind(')')? + 1..];
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // fields[0] is field 3 (state); starttime is field 22.
    Some(ProcStat {
        pid,
        state: *fields.first()?.as_bytes().first()?,
        ppid: fields.get(1)?.parse().ok()?,
        pgrp: fields.get(2)?.parse().ok()?,
        starttime: fields.get(19)?.parse().ok()?,
    })
}

pub fn read_stat(pid: u32) -> Option<ProcStat> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    parse_stat(&text)
}

fn scan() -> Vec<ProcStat> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .take(MAX_SCANNED_PROCESSES)
        .filter_map(read_stat)
        .collect()
}

fn environ_has_token(pid: u32, token: &str) -> bool {
    let Ok(file) = std::fs::File::open(format!("/proc/{pid}/environ")) else {
        return false;
    };
    let mut bytes = Vec::new();
    if file
        .take(MAX_ENVIRON_BYTES)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return false;
    }
    let wanted = format!("{LAUNCH_TOKEN_VAR}={token}");
    bytes
        .split(|b| *b == 0)
        .any(|entry| entry == wanted.as_bytes())
}

/// Everything currently proven to belong to the launch, excluding `root` itself, this process,
/// and already-dead (zombie) entries. `root` is the launched leader when it is still ours.
pub fn proven_members(root: Option<u32>, token: &str) -> BTreeMap<u32, ProcStat> {
    let me = std::process::id();
    let stats = scan();
    let mut children: HashMap<u32, Vec<&ProcStat>> = HashMap::new();
    for stat in &stats {
        children.entry(stat.ppid).or_default().push(stat);
    }
    let mut found: BTreeMap<u32, ProcStat> = BTreeMap::new();
    if let Some(root) = root {
        // Parent chain reaching the leader.
        let mut queue = vec![root];
        let mut seen = BTreeSet::from([root]);
        while let Some(parent) = queue.pop() {
            for child in children.get(&parent).into_iter().flatten() {
                if seen.insert(child.pid) {
                    found.insert(child.pid, **child);
                    queue.push(child.pid);
                }
            }
        }
        // Leader's process group.
        for stat in stats.iter().filter(|s| s.pgrp == root) {
            found.insert(stat.pid, *stat);
        }
    }
    for stat in &stats {
        if !found.contains_key(&stat.pid) && !stat.dead() && environ_has_token(stat.pid, token) {
            found.insert(stat.pid, *stat);
        }
    }
    found.retain(|pid, stat| *pid != me && Some(*pid) != root && !stat.dead());
    found
}

/// Send `sig` to exactly the process `id` (re-verified); `false` if it is gone or was replaced.
pub fn signal(id: ProcId, sig: libc::c_int) -> bool {
    // SAFETY: pidfd_open takes plain integers and returns a descriptor or -1.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_pidfd_open,
            id.pid as libc::c_long,
            0 as libc::c_long,
        )
    };
    if fd >= 0 {
        let fd = fd as libc::c_int;
        let same = read_stat(id.pid).is_some_and(|s| s.starttime == id.starttime && !s.dead());
        // SAFETY: `fd` is a pidfd we own; a null siginfo is permitted; the fd is closed once.
        let sent = same
            && unsafe {
                libc::syscall(
                    libc::SYS_pidfd_send_signal,
                    fd as libc::c_long,
                    sig as libc::c_long,
                    std::ptr::null::<libc::siginfo_t>(),
                    0 as libc::c_long,
                )
            } == 0;
        // SAFETY: closing the descriptor opened above.
        unsafe { libc::close(fd) };
        return sent;
    }
    if std::io::Error::last_os_error().raw_os_error() != Some(libc::ENOSYS) {
        return false;
    }
    // Kernel without pidfd: verify identity, then kill by number (a small recycle window remains).
    read_stat(id.pid).is_some_and(|s| s.starttime == id.starttime && !s.dead())
        // SAFETY: plain kill(2) of a verified pid.
        && unsafe { libc::kill(id.pid as libc::pid_t, sig) } == 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SweepReport {
    /// Distinct descendants that were sent SIGKILL.
    pub killed: usize,
    /// Proven members still alive after the settle wait.
    pub survivors: usize,
}

/// Freeze (SIGSTOP) the proven members until the set stops growing, SIGKILL them, then wait for
/// them to die. `root` must be the launched leader only while it is still unreaped; the caller
/// should already have stopped the leader so it cannot fork during the sweep.
pub fn sweep(root: Option<u32>, token: &str) -> SweepReport {
    let mut frozen: BTreeSet<ProcId> = BTreeSet::new();
    for _ in 0..MAX_SWEEP_ROUNDS {
        let fresh: Vec<ProcId> = proven_members(root, token)
            .values()
            .map(ProcStat::id)
            .filter(|id| !frozen.contains(id))
            .collect();
        if fresh.is_empty() {
            break;
        }
        for id in fresh {
            if signal(id, libc::SIGSTOP) {
                frozen.insert(id);
            }
        }
    }
    let mut killed: BTreeSet<ProcId> = BTreeSet::new();
    let deadline = Instant::now() + SWEEP_SETTLE_WAIT;
    loop {
        let members = proven_members(root, token);
        if members.is_empty() {
            return SweepReport {
                killed: killed.len(),
                survivors: 0,
            };
        }
        for stat in members.values() {
            if signal(stat.id(), libc::SIGKILL) {
                killed.insert(stat.id());
            }
        }
        if Instant::now() >= deadline {
            return SweepReport {
                killed: killed.len(),
                survivors: proven_members(root, token).len(),
            };
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_parsing_survives_hostile_command_names() {
        let line = "4242 (a) b ) (c d) S 17 4242 99 0 -1 4194560 1 0 0 0 0 0 0 0 20 0 1 0 987654 1000 10 18446744073709551615 0 0 0 0 0 0 0 0 0 0 0 0 17 0 0 0 0 0 0";
        let stat = parse_stat(line).unwrap();
        assert_eq!(
            (stat.pid, stat.state, stat.ppid, stat.pgrp, stat.starttime),
            (4242, b'S', 17, 4242, 987654)
        );
        assert!(parse_stat("garbage").is_none());
        assert!(parse_stat("1 (x) S 1 1").is_none());
    }

    #[test]
    fn own_process_is_readable_and_never_a_member_of_an_unknown_launch() {
        let me = read_stat(std::process::id()).unwrap();
        assert_eq!(me.pid, std::process::id());
        assert!(proven_members(None, "no-such-token-0123456789abcdef").is_empty());
    }
}
