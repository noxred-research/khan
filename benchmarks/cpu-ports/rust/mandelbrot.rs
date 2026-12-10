// Independently written Rust port of khan/mandelbrot.kh; Rust never fuses multiply-add.
fn iterations(cx: f64, cy: f64) -> i64 {
    let (mut x, mut y, mut k) = (0.0f64, 0.0f64, 0i64);
    while k < 150 && x * x + y * y <= 4.0 {
        let nx = x * x - y * y + cx;
        let ny = 2.0 * x * y + cy;
        x = nx; y = ny; k += 1;
    }
    k
}
fn main() {
    let mut total = 0i64;
    for py in 0..320i64 {
        for px in 0..320i64 {
            total += iterations(px as f64 / 128.0 - 2.0, py as f64 / 128.0 - 1.25);
        }
    }
    println!("{}", total);
}
