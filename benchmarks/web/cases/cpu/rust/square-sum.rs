// Same algorithm as khan/square-sum.kh: sum of i*i for i in 1..=n, i32 arithmetic.
#![no_std]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! { core::arch::wasm32::unreachable() }
#[unsafe(no_mangle)]
pub extern "C" fn run(n: i32) -> i32 {
    let mut sum = 0i32;
    let mut i = 1i32;
    while i <= n { sum += i * i; i += 1; }
    sum
}
