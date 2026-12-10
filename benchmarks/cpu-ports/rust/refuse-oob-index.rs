// Rust counterpart of khan/refuse-oob-index.kh: bounds-checked Vec indexing panics.
use std::hint::black_box;
fn main() {
    println!("7");
    let v = vec![0i64; 4];
    println!("{}", v[black_box(4usize)]);
}
