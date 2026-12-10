// Independently written Rust port of cases/sum-squares.kh: sum of i*i for the bound in main, i64 arithmetic.
fn main() {
    let mut sum = 0i64;
    let mut i = 1i64;
    while i <= 30000 { sum += i * i; i += 1; }
    println!("{}", sum);
}
