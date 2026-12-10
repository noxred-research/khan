// Rust counterpart of khan/refuse-overflow-stride.kh: the wrapped product is an invalid index and panics.
use std::hint::black_box;
fn main() {
    println!("5");
    let v = vec![0i64; 8];
    let index = black_box(3i64).wrapping_mul(4611686018427387904);
    println!("{}", v[index as usize]);
}
