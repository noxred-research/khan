// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Scalar runtime ABI shared by local native compiler experiments.
use std::io::{self, Write};
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};
mod buffers;
mod shared_native;
#[cfg(test)]
mod test_allocator;
static OUTPUT_BYTES: AtomicUsize = AtomicUsize::new(0);
static OUTPUT_LOCK: Mutex<()> = Mutex::new(());
#[cfg(test)]
static RUNTIME_TEST_LOCK: Mutex<()> = Mutex::new(());
#[cfg(unix)]
unsafe extern "C" {
    #[link_name = "write"]
    fn system_write(fd: i32, bytes: *const u8, length: usize) -> isize;
}
fn write_bytes(bytes: &[u8]) -> Result<(), i32> {
    let _guard = OUTPUT_LOCK.lock().map_err(|_| 104)?;
    #[cfg(unix)]
    {
        // std's standard-stream adapter can suppress EBADF for a closed stdout.
        // Direct writes preserve the language's explicit I/O-failure boundary.
        let mut offset = 0;
        while offset < bytes.len() {
            let remaining = &bytes[offset..];
            // SAFETY: this immutable slice is readable for length bytes; the OS
            // validates fd 1. No pointer or file descriptor ownership is retained.
            let written = unsafe { system_write(1, remaining.as_ptr(), remaining.len()) };
            if written < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(104);
            }
            let written = usize::try_from(written).map_err(|_| 104)?;
            if written == 0 || written > remaining.len() {
                return Err(104);
            }
            offset += written;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let mut output = io::stdout().lock();
        output.write_all(bytes).map_err(|_| 104)?;
        // LLVM/C entrypoints return through libc, without Rust main cleanup.
        output.flush().map_err(|_| 104)
    }
}
fn emit_octet_bytes(bytes: &[u8]) -> Result<(), i32> {
    OUTPUT_BYTES
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
            n.checked_add(bytes.len()).filter(|n| *n <= 1_048_576)
        })
        .map_err(|_| 104)?;
    write_bytes(bytes)
}
fn fail_octets(code: i32, offset: Option<usize>) -> ! {
    if !(201..=204).contains(&code) {
        khan_fail(code);
    }
    if code == 202 && offset.is_none() {
        khan_fail(106);
    }
    shared_native::terminal_prepare();
    buffers::terminal_cleanup();
    match code {
        201 => {
            let _ = writeln!(
                io::stderr().lock(),
                "TX101: byte/scalar index or range out of bounds"
            );
        }
        202 => {
            let _ = writeln!(
                io::stderr().lock(),
                "TX102: invalid UTF-8 at byte {}",
                offset.expect("validated failure offset")
            );
        }
        203 => {
            let _ = writeln!(
                io::stderr().lock(),
                "TX103: text slice splits a Unicode scalar"
            );
        }
        204 => {
            let _ = writeln!(
                io::stderr().lock(),
                "R100: text/bytes work budget exhausted"
            );
        }
        _ => unreachable!(),
    }
    std::process::exit(1)
}
fn emit(mut text: String, newline: bool) {
    if newline {
        text.push('\n');
    }
    if OUTPUT_BYTES
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
            n.checked_add(text.len()).filter(|n| *n <= 1_048_576)
        })
        .is_err()
    {
        khan_fail(102);
    }
    if write_bytes(text.as_bytes()).is_err() {
        khan_fail(104);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_print_i64(value: i64, newline: u8) {
    emit(value.to_string(), newline != 0);
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_print_i32(value: i32, newline: u8) {
    emit(value.to_string(), newline != 0);
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_print_bool(value: u8, newline: u8) {
    emit((value != 0).to_string(), newline != 0);
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_print_f32(value: f32, newline: u8) {
    emit(value.to_string(), newline != 0);
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_print_f64(value: f64, newline: u8) {
    emit(value.to_string(), newline != 0);
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_fail(code: i32) -> ! {
    shared_native::terminal_prepare();
    buffers::terminal_cleanup();
    let message = match code {
        1 => "division or remainder by zero",
        2 => "signed division or remainder overflow",
        3 => "shift count outside operand width",
        4 => "numeric conversion outside target range",
        5 => "buffer index out of bounds",
        12 => "explicit trap",
        102 => "output byte budget exhausted",
        104 => "output I/O failed",
        105 => "buffer allocation or resource budget exhausted",
        106 => "invalid or stale buffer ownership",
        107 => "null C ABI output pointer",
        108 => "null C ABI input array with nonzero length",
        109 => "C ABI output array capacity too small",
        120 => "shared allocation/layout failure",
        121 => "shared reference-count overflow",
        122 => "invalid or stale shared handle",
        123 => "unsupported shared target capability",
        124 => "shared identity/slot exhausted",
        125 => "shared runtime invariant failure",
        126 => "shared cleanup invariant failure",
        _ => "runtime failure",
    };
    let _ = writeln!(io::stderr().lock(), "R{code:03}: {message}");
    std::process::exit(1)
}

// --- Foreign-call boundary guard ---------------------------------------------
// Khan-emitted foreign calls are bracketed by `khan_foreign_enter`/`leave`, run
// under an unwind landing pad that reaches `khan_foreign_unwind`, and exports
// call `khan_foreign_entry_check`. A foreign implementation that unwinds
// (C++ exception, forced unwind), leaves by `longjmp` over Khan frames, or
// changes Khan's buffer ownership accounting therefore aborts the process
// deterministically (SIGABRT after an `R13x` line on stderr) instead of
// continuing with skipped cleanups. Foreign code is still trusted to use the
// declared prototype and not to corrupt memory outside this accounting.
const FOREIGN_NESTING: usize = 256;
// Plain `Cell` arrays have no destructor, so the stack stays readable from an
// `atexit` handler after the main thread's thread-local destructors have run.
struct ForeignStack {
    depth: std::cell::Cell<usize>,
    frame: [std::cell::Cell<usize>; FOREIGN_NESTING],
    bytes: [std::cell::Cell<u64>; FOREIGN_NESTING],
    handles: [std::cell::Cell<u64>; FOREIGN_NESTING],
}
impl ForeignStack {
    const EMPTY: Self = Self {
        depth: std::cell::Cell::new(0),
        frame: [const { std::cell::Cell::new(0) }; FOREIGN_NESTING],
        bytes: [const { std::cell::Cell::new(0) }; FOREIGN_NESTING],
        handles: [const { std::cell::Cell::new(0) }; FOREIGN_NESTING],
    };
    fn top(&self) -> Option<usize> {
        self.depth.get().checked_sub(1).map(|i| self.frame[i].get())
    }
}
thread_local! {
    static FOREIGN_STACK: ForeignStack = const { ForeignStack::EMPTY };
    static THREAD_TAG: u8 = const { 0 };
}
static FOREIGN_EXIT_HOOK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
// Buffer accounting is process-global, so it can only attribute a change to the
// foreign callee while one thread uses Khan. Once a second thread enters a
// foreign call, the accounting comparison is disabled for the process; the
// unwind and non-local-exit checks stay per thread and remain active.
static ACCOUNTING_THREAD: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static ACCOUNTING_SHARED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
unsafe extern "C" {
    fn atexit(callback: extern "C" fn()) -> i32;
}
fn foreign_violation(code: u32) -> ! {
    let message = match code {
        130 => "foreign code unwound through Khan frames",
        131 => "foreign code left Khan frames by a non-local exit (longjmp)",
        132 => "foreign call nesting limit exceeded",
        133 => "foreign code changed Khan runtime ownership accounting",
        _ => "foreign boundary violation",
    };
    let _ = writeln!(io::stderr().lock(), "R{code:03}: {message}");
    std::process::abort()
}
fn accounting_valid() -> bool {
    let me = THREAD_TAG.with(|tag| std::ptr::from_ref(tag) as usize);
    let first =
        match ACCOUNTING_THREAD.compare_exchange(0, me, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => me,
            Err(first) => first,
        };
    if first != me {
        ACCOUNTING_SHARED.store(true, Ordering::Relaxed);
    }
    !ACCOUNTING_SHARED.load(Ordering::Relaxed)
}
extern "C" fn foreign_exit_check() {
    if FOREIGN_STACK.with(|stack| stack.depth.get() != 0) {
        foreign_violation(131);
    }
}
/// Entered by every foreign call; `frame` is the calling Khan frame address.
#[unsafe(no_mangle)]
pub extern "C" fn khan_foreign_enter(frame: usize) {
    let valid = accounting_valid();
    let (bytes, handles) = if valid {
        (
            buffers::khan_runtime_live_buffer_bytes(),
            buffers::khan_runtime_live_buffer_handles(),
        )
    } else {
        (0, 0)
    };
    let violation = FOREIGN_STACK.with(|stack| {
        // The stack grows downward: a live earlier frame is strictly above this one.
        if stack.top().is_some_and(|top| top <= frame) {
            return Some(131);
        }
        let depth = stack.depth.get();
        if depth >= FOREIGN_NESTING {
            return Some(132);
        }
        stack.frame[depth].set(frame);
        stack.bytes[depth].set(bytes);
        stack.handles[depth].set(handles);
        stack.depth.set(depth + 1);
        None
    });
    if let Some(code) = violation {
        foreign_violation(code);
    }
    if !FOREIGN_EXIT_HOOK.swap(true, Ordering::Relaxed) {
        // SAFETY: registers a plain function with no captured state.
        unsafe { atexit(foreign_exit_check) };
    }
}
/// Normal return of a foreign call made from `frame`.
#[unsafe(no_mangle)]
pub extern "C" fn khan_foreign_leave(frame: usize) {
    let valid = accounting_valid();
    let (bytes, handles) = if valid {
        (
            buffers::khan_runtime_live_buffer_bytes(),
            buffers::khan_runtime_live_buffer_handles(),
        )
    } else {
        (0, 0)
    };
    let violation = FOREIGN_STACK.with(|stack| {
        let Some(depth) = stack.depth.get().checked_sub(1) else {
            return Some(131);
        };
        stack.depth.set(depth);
        if stack.frame[depth].get() != frame {
            return Some(131);
        }
        (valid && (stack.bytes[depth].get() != bytes || stack.handles[depth].get() != handles))
            .then_some(133)
    });
    if let Some(code) = violation {
        foreign_violation(code);
    }
}
/// Entry of a C export: a recorded foreign frame at or below this frame is dead.
#[unsafe(no_mangle)]
pub extern "C" fn khan_foreign_entry_check(frame: usize) {
    if FOREIGN_STACK.with(|stack| stack.top().is_some_and(|top| top <= frame)) {
        foreign_violation(131);
    }
}
/// Reached from the landing pad of a foreign call when the callee unwinds.
#[unsafe(no_mangle)]
pub extern "C" fn khan_foreign_unwind() -> ! {
    foreign_violation(130)
}
