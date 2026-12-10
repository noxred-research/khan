//! Isolated macro expansion worker. It reads one framed request on stdin,
//! lowers its own limits, installs its seccomp filter, and writes one framed
//! response. It takes no arguments and is meant to be run only by
//! `khan::macros::host` inside the reviewed sandbox.

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn main() -> std::process::ExitCode {
    khan::macros::host::worker_main()
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn main() -> std::process::ExitCode {
    eprintln!("khan-macro-worker: the isolated worker is implemented for Linux/glibc only");
    std::process::ExitCode::from(70)
}
