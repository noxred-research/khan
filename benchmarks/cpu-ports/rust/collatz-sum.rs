// Independently written Rust port of khan/collatz-sum.kh.
fn steps(start: i64) -> i64 {
    let (mut count, mut v) = (0i64, start);
    while v != 1 {
        if v % 2 == 0 { v /= 2 } else { v = v * 3 + 1 }
        count += 1;
    }
    count
}
fn main() {
    let mut sum = 0i64;
    let mut i = 1i64;
    while i <= 600000 { sum += steps(i); i += 1; }
    println!("{}", sum);
}
