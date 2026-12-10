// Rust counterpart of khan/refuse-min-divide.kh: i64::MIN / -1 always panics, also in release builds.
use std::hint::black_box;
fn main() {
    println!("3");
    println!("{}", black_box(i64::MIN) / black_box(-1i64));
}
