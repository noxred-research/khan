// Same algorithm as khan/collatz-sum.kh: sum of Collatz step counts for 1..=n, i32 arithmetic.
#![no_std]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! { core::arch::wasm32::unreachable() }
fn collatz(start: i32) -> i32 {
    let (mut steps, mut v) = (0i32, start);
    while v != 1 {
        if v % 2 == 0 { v /= 2 } else { v = v * 3 + 1 }
        steps += 1;
    }
    steps
}
#[unsafe(no_mangle)]
pub extern "C" fn run(n: i32) -> i32 {
    let mut sum = 0i32;
    let mut i = 1i32;
    while i <= n { sum += collatz(i); i += 1; }
    sum
}
