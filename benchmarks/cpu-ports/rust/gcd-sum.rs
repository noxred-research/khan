// Independently written Rust port of cases/gcd-sum.kh: sum of Euclidean gcd(i, 12345) for the bound in main.
fn gcd(mut a: i64, mut b: i64) -> i64 {
    while b != 0 { let r = a % b; a = b; b = r; }
    a
}
fn main() {
    let mut sum = 0i64;
    let mut i = 1i64;
    while i <= 1000 { sum += gcd(i, 12345); i += 1; }
    println!("{}", sum);
}
