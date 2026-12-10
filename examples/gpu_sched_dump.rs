//! Writes the LLVM IR the scheduled tile-matmul lowering emits for one schedule and shape, for
//! the compute-sanitizer sensitivity controls in `evidence/gpu-sched/racecheck-control/`.
//!
//! `cargo run --example gpu_sched_dump -- <schedule-id> <m> <k> <n> <relu 0|1> <right-transposed 0|1> <out.ll>`
use khan::{
    gpu::NvidiaArchitecture,
    gpu_tile::{self as tile, RightLayout},
    gpu_tile_opt_nvptx::lower_scheduled,
    gpu_tile_plan::MatmulShape,
    gpu_tile_sched::Schedule,
};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let schedule = Schedule::parse(&a[1]).expect("schedule id");
    let (m, k, n): (u32, u32, u32) = (
        a[2].parse().unwrap(),
        a[3].parse().unwrap(),
        a[4].parse().unwrap(),
    );
    let right = if a[6] == "1" {
        RightLayout::Transposed
    } else {
        RightLayout::Stored
    };
    let tile = tile::verify(tile::matmul_program(
        MatmulShape::rank2(m, k, n),
        a[5] == "1",
        right,
        ["a", "b", "c"],
    ))
    .unwrap();
    let program = lower_scheduled(&tile, &schedule, NvidiaArchitecture::Sm120).unwrap();
    std::fs::write(&a[7], program.kernels()[0].llvm_ir()).unwrap();
    println!("{}", program.kernels()[0].entry_point());
}
