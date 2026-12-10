//! Writes the LLVM IR of the native softmax kernel for the sanitizer controls in
//! `evidence/gpu-softmax/racecheck-control/`. `cargo run --example gpu_softmax_dump -- out.ll`
use khan::{
    gpu::NvidiaArchitecture,
    gpu_softmax::{SoftmaxShape, lower},
};

fn main() {
    let path = std::env::args().nth(1).expect("output path");
    let program = lower(SoftmaxShape { rows: 1, cols: 1 }, NvidiaArchitecture::Sm120).unwrap();
    std::fs::write(path, program.kernels()[0].llvm_ir()).unwrap();
    println!("{}", program.kernels()[0].entry_point());
}
