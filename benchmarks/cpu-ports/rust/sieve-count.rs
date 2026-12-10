// Independently written Rust port of khan/sieve-count.kh over a Vec<i64>, bounds-checked indexing.
fn count(n: i64) -> i64 {
    let mut flags = vec![0i64; n as usize + 1];
    let mut primes = 0i64;
    let mut p = 2i64;
    while p <= n {
        if flags[p as usize] == 0 {
            primes += 1;
            let mut m = p * p;
            while m <= n { flags[m as usize] = 1; m += p; }
        }
        p += 1;
    }
    primes
}
fn main() {
    println!("{}", count(2000000));
}
