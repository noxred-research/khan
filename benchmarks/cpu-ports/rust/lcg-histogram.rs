// Independently written Rust port of khan/lcg-histogram.kh; Vec<i64> with bounds-checked indexing.
fn main() {
    let mut buckets = vec![0i64; 4096];
    let mut state = 12345i64;
    let mut i = 0i64;
    while i < 8000000 {
        state = (state * 1103515245 + 12345) % 2147483648;
        buckets[(state / 65536 % 4096) as usize] += 1;
        i += 1;
    }
    let mut sum = 0i64;
    let mut j = 0usize;
    while j < 4096 { sum += (j as i64 + 1) * buckets[j]; j += 1; }
    println!("{}", sum);
}
