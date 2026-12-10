// Same algorithm as khan/gcd-sum.kh: sum of Euclid gcd(i, 12345) for i in 1..=n, i32 arithmetic.
#![no_std]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! { core::arch::wasm32::unreachable() }
#[unsafe(no_mangle)]
pub extern "C" fn run(n: i32) -> i32 {
    let mut sum = 0i32;
    let mut i = 1i32;
    while i <= n {
        let (mut a, mut b) = (i, 12345i32);
        while b != 0 { let t = a % b; a = b; b = t; }
        sum += a;
        i += 1;
    }
    sum
}
