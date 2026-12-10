// Independently written Rust port of khan/modpow-sum.kh.
fn modpow(base: i64) -> i64 {
    let (mut result, mut b, mut e) = (1i64, base, 65537i64);
    while e != 0 {
        if e % 2 == 1 { result = result * b % 1000003; }
        b = b * b % 1000003;
        e /= 2;
    }
    result
}
fn main() {
    let mut sum = 0i64;
    let mut i = 1i64;
    while i <= 1000000 { sum += modpow(i); i += 1; }
    println!("{}", sum);
}
