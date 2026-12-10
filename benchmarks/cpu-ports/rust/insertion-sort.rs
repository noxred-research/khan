// Independently written Rust port of khan/insertion-sort.kh; Vec<i64> with bounds-checked indexing.
fn main() {
    let n = 9000usize;
    let mut a = vec![0i64; n];
    let mut state = 12345i64;
    for slot in a.iter_mut() {
        state = (state * 1103515245 + 12345) % 2147483648;
        *slot = state % 100003;
    }
    for i in 1..n {
        let key = a[i];
        let mut j = i as i64 - 1;
        while j >= 0 && a[j as usize] > key { a[(j + 1) as usize] = a[j as usize]; j -= 1; }
        a[(j + 1) as usize] = key;
    }
    let mut sum = 0i64;
    for (i, v) in a.iter().enumerate() { sum += (i as i64 + 1) * v; }
    println!("{}", sum);
}
