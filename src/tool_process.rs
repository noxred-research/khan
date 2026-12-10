//! Owned native-tool process groups and inherited, never-raised file quotas.
//! Linux-only supervision; this is not a sandbox for privileged or escaping tools.
use std::io;
use std::process::{Child, Command, ExitStatus};

pub(crate) struct ToolChild {
    child: Option<Child>,
}

#[cfg(target_os = "linux")]
impl ToolChild {
    pub(crate) fn spawn(command: &mut Command, file_limit: u64) -> io::Result<Self> {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
        // Only async-signal-safe libc operations run between fork and exec.
        // Both file limits are only lowered; these policies affect the child.
        unsafe {
            command.pre_exec(move || {
                let mut limit = std::mem::MaybeUninit::<libc::rlimit>::uninit();
                if libc::getrlimit(libc::RLIMIT_FSIZE, limit.as_mut_ptr()) != 0 {
                    return Err(io::Error::last_os_error());
                }
                let mut limit = limit.assume_init();
                limit.rlim_cur = limit.rlim_cur.min(file_limit);
                limit.rlim_max = limit.rlim_max.min(file_limit);
                if libc::setrlimit(libc::RLIMIT_FSIZE, &limit) != 0 {
                    return Err(io::Error::last_os_error());
                }
                // An inherited ignored/blocked signal must not let a tool hide
                // an exhausted quota by ignoring EFBIG and returning success.
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = libc::SIG_DFL;
                libc::sigemptyset(&mut action.sa_mask);
                if libc::sigaction(libc::SIGXFSZ, &action, std::ptr::null_mut()) != 0 {
                    return Err(io::Error::last_os_error());
                }
                let mut signals = std::mem::MaybeUninit::<libc::sigset_t>::uninit();
                libc::sigemptyset(signals.as_mut_ptr());
                libc::sigaddset(signals.as_mut_ptr(), libc::SIGXFSZ);
                if libc::sigprocmask(libc::SIG_UNBLOCK, signals.as_ptr(), std::ptr::null_mut()) != 0
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        command.spawn().map(|child| Self { child: Some(child) })
    }

    fn exited_without_reaping(&mut self) -> io::Result<bool> {
        let child = self.child.as_ref().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "tool child already reaped")
        })?;
        let mut status = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
        // WNOWAIT keeps the leader PID reserved until group cleanup completes.
        // No caller receives the Child, so there is only one owning reaper.
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                child.id(),
                status.as_mut_ptr(),
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if result != 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                return Ok(false);
            }
            if error.raw_os_error() == Some(libc::ECHILD) {
                // An external reaper invalidated ownership. Never signal a
                // possibly reused numeric PID or process-group identifier.
                self.child.take();
            }
            return Err(error);
        }
        Ok(unsafe { status.assume_init().si_pid() } != 0)
    }

    pub(crate) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        if !self.exited_without_reaping()? {
            return Ok(None);
        }
        self.terminate().map(Some)
    }

    pub(crate) fn terminate(&mut self) -> io::Result<ExitStatus> {
        self.exited_without_reaping()?;
        let child = self.child.as_ref().expect("owned child was just observed");
        let pid = child.id() as libc::pid_t;
        // Kill the group while the unreaped leader still reserves its PID.
        // This also closes inherited tool descriptors on ordinary descendants.
        if unsafe { libc::kill(-pid, libc::SIGKILL) } != 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::ESRCH) {
                return Err(error);
            }
        }
        // Also terminate the owned leader if it changed its group. This does
        // not make detached descendants part of the supervision contract.
        if let Err(error) = self.child.as_mut().expect("owned child").kill()
            && error.raw_os_error() != Some(libc::ESRCH)
        {
            return Err(error);
        }
        self.child.take().expect("owned child").wait()
    }
}

#[cfg(not(target_os = "linux"))]
impl ToolChild {
    pub(crate) fn spawn(_command: &mut Command, _file_limit: u64) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "native tool supervision requires Linux",
        ))
    }
    pub(crate) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "native tool supervision requires Linux",
        ))
    }
    pub(crate) fn terminate(&mut self) -> io::Result<ExitStatus> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "native tool supervision requires Linux",
        ))
    }
}

impl ToolChild {
    /// Consume the input pipe without letting backpressure outlive supervision.
    pub(crate) fn write_stdin_until(
        &mut self,
        chunks: &[&[u8]],
        deadline: std::time::Instant,
    ) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        {
            use std::io::Write;
            use std::os::fd::AsRawFd;
            let mut input = self
                .child
                .as_mut()
                .and_then(|child| child.stdin.take())
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "tool input pipe unavailable")
                })?;
            let flags = unsafe { libc::fcntl(input.as_raw_fd(), libc::F_GETFL) };
            if flags < 0
                || unsafe {
                    libc::fcntl(input.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK)
                } < 0
            {
                return Err(io::Error::last_os_error());
            }
            for chunk in chunks {
                let mut remaining = *chunk;
                while !remaining.is_empty() {
                    if std::time::Instant::now() >= deadline {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "tool input deadline exceeded",
                        ));
                    }
                    match input.write(remaining) {
                        Ok(0) => {
                            return Err(io::Error::new(
                                io::ErrorKind::WriteZero,
                                "tool input pipe closed",
                            ));
                        }
                        Ok(count) => remaining = &remaining[count..],
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            if self.try_wait()?.is_some() {
                                return Err(io::Error::new(
                                    io::ErrorKind::BrokenPipe,
                                    "tool exited before reading input",
                                ));
                            }
                            std::thread::sleep(std::time::Duration::from_millis(20).min(
                                deadline.saturating_duration_since(std::time::Instant::now()),
                            ));
                        }
                        Err(error) => return Err(error),
                    }
                }
            }
            Ok(())
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (chunks, deadline);
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "native tool supervision requires Linux",
            ))
        }
    }
}

impl Drop for ToolChild {
    fn drop(&mut self) {
        if self.child.is_some() {
            let _ = self.terminate();
        }
    }
}

pub(crate) fn file_limit_exhausted(status: ExitStatus) -> bool {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::ExitStatusExt;
        status.signal() == Some(libc::SIGXFSZ)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = status;
        false
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::ToolChild;
    use std::{
        io,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };

    #[test]
    fn bounded_stdin_expires_when_real_child_never_reads() {
        let mut command = Command::new("/bin/sleep");
        command
            .arg("60")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = ToolChild::spawn(&mut command, 1024 * 1024).unwrap();
        let bytes = vec![0; 2 * 1024 * 1024];
        let error = child
            .write_stdin_until(&[&bytes], Instant::now() + Duration::from_millis(50))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(!child.terminate().unwrap().success());
    }
}
