// Independently written Rust port of khan/matmul.kh over bounds-checked Vec<i64>.
const N: usize = 256;
fn main() {
    let mut a = vec![0i64; N * N];
    let mut b = vec![0i64; N * N];
    let mut c = vec![0i64; N * N];
    for k in 0..N * N {
        let (i, j) = ((k / N) as i64, (k % N) as i64);
        a[k] = (i * 31 + j * 17) % 101;
        b[k] = (i * 13 + j * 7) % 103;
    }
    for i in 0..N {
        for j in 0..N {
            let mut s = 0i64;
            for k in 0..N { s += a[i * N + k] * b[k * N + j]; }
            c[i * N + j] = s;
        }
    }
    let total: i64 = c.iter().sum();
    let trace: i64 = (0..N).map(|k| c[k * N + k]).sum();
    println!("{}\n{}", total, trace);
}
