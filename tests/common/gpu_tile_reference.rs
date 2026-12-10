//! Shared reference helpers for the tile-matmul tests: deterministic data, an independent naive
//! oracle (separate multiply and add in ascending k, no tiling and no masks), a brute-force
//! reference fault key and the ragged shape corpus.
#![allow(dead_code)]
use khan::gpu_collective_source::Limits;
use khan::gpu_tile_plan::MatmulShape;

/// Deterministic xorshift64*; no external generator and no host-dependent seeds.
pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> u32 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) as u32
    }
}
/// Finite data with exact zeros, -0.0 and both signs, so ReLU zero signs and cancellation
/// to exactly zero are exercised.
pub fn data(count: usize, seed: u64) -> Vec<f32> {
    let mut rng = Rng(seed | 1);
    (0..count)
        .map(|i| match i % 13 {
            0 => 0.0,
            1 => -0.0,
            _ => f32::from(rng.next() as i16) / 2048.0,
        })
        .collect()
}
pub fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.host.max_work = 1_000_000_000;
    limits
}

/// Independent oracle: separate multiply and add in ascending k, no tiling, no masks.
pub fn naive(shape: MatmulShape, a: &[f32], b: &[f32], relu: bool, bt: bool) -> Vec<f32> {
    let (batch, m, k, n) = (
        shape.batch as usize,
        shape.m as usize,
        shape.k as usize,
        shape.n as usize,
    );
    let mut c = vec![0.0f32; batch * m * n];
    for z in 0..batch {
        for i in 0..m {
            for j in 0..n {
                let mut sum = 0.0f32;
                for p in 0..k {
                    let left = a[(z * m + i) * k + p];
                    let right = if bt {
                        b[(z * n + j) * k + p]
                    } else {
                        b[(z * k + p) * n + j]
                    };
                    let product = left * right;
                    sum += product;
                }
                if relu && sum <= 0.0 {
                    sum = 0.0;
                }
                c[(z * m + i) * n + j] = sum;
            }
        }
    }
    c
}
pub fn bits(values: &[f32]) -> Vec<u32> {
    values.iter().map(|v| v.to_bits()).collect()
}
/// Brute-force first faulting output in ascending order (the reference fault key).
pub fn first_fault(shape: MatmulShape, a: &[f32], b: &[f32], bt: bool) -> Option<u32> {
    let (batch, m, k, n) = (
        shape.batch as usize,
        shape.m as usize,
        shape.k as usize,
        shape.n as usize,
    );
    for z in 0..batch {
        for i in 0..m {
            for j in 0..n {
                let mut sum = 0.0f32;
                for p in 0..k {
                    let left = a[(z * m + i) * k + p];
                    let right = if bt {
                        b[(z * n + j) * k + p]
                    } else {
                        b[(z * k + p) * n + j]
                    };
                    let product = left * right;
                    let next = sum + product;
                    if !left.is_finite()
                        || !right.is_finite()
                        || !product.is_finite()
                        || !next.is_finite()
                    {
                        return Some(((z * m + i) * n + j) as u32);
                    }
                    sum = next;
                }
            }
        }
    }
    None
}

pub const SHAPES: [(u32, u32, u32, u32); 24] = [
    (1, 1, 1, 1),
    (1, 1, 5, 1),
    (1, 1, 0, 1),
    (1, 0, 5, 5),
    (1, 5, 5, 0),
    (1, 7, 9, 5),
    (1, 8, 8, 8),
    (1, 9, 9, 9),
    (1, 16, 17, 15),
    (1, 17, 7, 33),
    (1, 1, 64, 1),
    (1, 64, 1, 64),
    (1, 33, 129, 31),
    (1, 1, 8, 1),
    (1, 1, 9, 1),
    (1, 3, 2, 2),
    (1, 40, 3, 1),
    (3, 5, 7, 9),
    (2, 1, 1, 1),
    (4, 0, 3, 3),
    (0, 3, 3, 3),
    (2, 9, 0, 9),
    (2, 17, 9, 10),
    (1, 130, 129, 131),
];
pub fn shape_of((batch, m, k, n): (u32, u32, u32, u32)) -> MatmulShape {
    if batch == 1 {
        MatmulShape::rank2(m, k, n)
    } else {
        MatmulShape::rank3(batch, m, k, n)
    }
}

/// `(batch, m, k, n)` plus `(tensor, element index, replacement value)` edits that plant a
/// NaN/infinity or overflowing operand.
pub type FaultCase = ((u32, u32, u32, u32), Vec<(char, usize, f32)>);
