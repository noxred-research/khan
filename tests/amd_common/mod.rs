//! Shared fixture builders for the AMDGPU corpus tests.
#![allow(dead_code)]
use khan::{
    gpu::{LaunchLimits, NvidiaArchitecture},
    gpu_collective_dag as dag, gpu_collective_source as collective, gpu_histogram,
    gpu_native_collective as native, gpu_tile, gpu_tile_nvptx,
    gpu_tile_plan::MatmulShape,
    gpu_transpose as transpose,
};
use std::path::Path;

const HISTOGRAM: &str = include_str!("../../examples/gpu-ports/histogram.kh");
const REDUCE: &str = include_str!("../fixtures/collective-reduce.kh");
const SCAN: &str = include_str!("../fixtures/collective-scan.kh");
const TRANSPOSE: &str = include_str!("../fixtures/transpose-f32.kh");
const MATMUL: &str = include_str!("../../examples/gpu-ports/tile-matmul.kh");
const MATMUL_RELU: &str = include_str!("../../examples/gpu-ports/tile-matmul-relu.kh");
pub const NV: NvidiaArchitecture = NvidiaArchitecture::Sm80;

pub fn limits() -> collective::Limits {
    let mut limits = collective::Limits::default();
    limits.host.max_work = 1_000_000_000;
    limits.host.max_scratch_bytes = 512 * 1024 * 1024;
    limits.host.max_staging_bytes = 512 * 1024 * 1024;
    limits
}
pub fn launch() -> LaunchLimits {
    LaunchLimits {
        max_total_bytes: 134_217_728,
        ..LaunchLimits::default()
    }
}

/// One named corpus program in its checked NVPTX-side form, before any translation.
pub fn corpus() -> Vec<(&'static str, native::NativeProgram)> {
    let histogram = |length, bins| {
        let checked = gpu_histogram::compile(HISTOGRAM, length, bins, &limits()).unwrap();
        native::from_histogram(&checked, NV).unwrap()
    };
    let collective_program = |source, length| {
        let checked = collective::compile(source, length, &limits()).unwrap();
        native::from_collective(&checked, NV, &launch(), &dag::Limits::default()).unwrap()
    };
    let transpose_program = |rows, columns| {
        let options = transpose::SourceLimits {
            host: limits().host,
            ..Default::default()
        };
        let checked = transpose::compile(TRANSPOSE, rows, columns, &options).unwrap();
        native::from_transpose(&checked, NV, &launch(), &transpose::Limits::default()).unwrap()
    };
    let matmul = |source, m, k, n| {
        let checked =
            gpu_tile::compile(source, MatmulShape::rank2(m, k, n), &gpu_tile_limits()).unwrap();
        gpu_tile_nvptx::lower_source(&checked, NV).unwrap()
    };
    vec![
        ("histogram-1000x17", histogram(1000, 17)),
        ("reduce-1", collective_program(REDUCE, 1)),
        ("reduce-5000", collective_program(REDUCE, 5000)),
        ("scan-5000", collective_program(SCAN, 5000)),
        ("transpose-13x29", transpose_program(13, 29)),
        ("matmul-16x24x8", matmul(MATMUL, 16, 24, 8)),
        ("matmul-relu-9x5x7", matmul(MATMUL_RELU, 9, 5, 7)),
    ]
}
fn gpu_tile_limits() -> khan::gpu_collective_source::Limits {
    limits()
}

pub fn llc() -> &'static Path {
    Path::new("llc")
}
pub fn lld() -> &'static Path {
    Path::new("ld.lld")
}

/// One elementwise corpus kernel, named by its example file.
pub fn elementwise_sources() -> Vec<(&'static str, &'static str)> {
    vec![
        ("saxpy", include_str!("../../examples/saxpy.kh")),
        (
            "vector-add-f32",
            include_str!("../../examples/gpu-ports/vector-add-f32.kh"),
        ),
        (
            "vector-add-i32",
            include_str!("../../examples/gpu-ports/vector-add-i32.kh"),
        ),
        (
            "vector-add-u32",
            include_str!("../../examples/gpu-ports/vector-add-u32.kh"),
        ),
        (
            "saxpy-relu",
            include_str!("../../examples/gpu-ports/saxpy-relu.kh"),
        ),
        (
            "atomic-histogram-u32",
            include_str!("../../examples/gpu-ports/atomic-histogram-u32.kh"),
        ),
        (
            "atomic-scatter-add-i32",
            include_str!("../../examples/gpu-ports/atomic-scatter-add-i32.kh"),
        ),
        (
            "atomic-scatter-add-u32",
            include_str!("../../examples/gpu-ports/atomic-scatter-add-u32.kh"),
        ),
    ]
}

/// A real code object for one kernel of one corpus program on one target.
pub struct Image {
    pub program: &'static str,
    pub kernel: usize,
    pub architecture: khan::amdgpu::AmdArchitecture,
    /// Workgroup barriers in the translated IR (zero for elementwise kernels).
    pub ir_barriers: usize,
    pub lds_bytes: u32,
    pub compiled: khan::amdgpu::CompiledAmdArtifact,
}

/// Every corpus kernel compiled for every reviewed target with the pinned tools (once per
/// test process).
pub fn images() -> &'static [Image] {
    static IMAGES: std::sync::OnceLock<Vec<Image>> = std::sync::OnceLock::new();
    IMAGES.get_or_init(|| {
        use khan::amdgpu::{self, AmdArchitecture, AmdOptions};
        let mut out = Vec::new();
        for (name, nvptx) in corpus() {
            for architecture in AmdArchitecture::ALL {
                let program = amdgpu::corpus::port(&nvptx, architecture).unwrap();
                let compiled = program.compile(llc(), lld()).unwrap();
                for (kernel, (image, translated)) in
                    compiled.images().iter().zip(program.kernels()).enumerate()
                {
                    out.push(Image {
                        program: name,
                        kernel,
                        architecture,
                        ir_barriers: translated.barriers,
                        lds_bytes: translated.lds_bytes,
                        compiled: image.clone(),
                    });
                }
            }
        }
        for (name, source) in elementwise_sources() {
            let kernel = khan::gpu::compile(source, &Default::default(), &Default::default())
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            for architecture in AmdArchitecture::ALL {
                let artifact = amdgpu::emit(&kernel, &AmdOptions { architecture }).unwrap();
                out.push(Image {
                    program: name,
                    kernel: 0,
                    architecture,
                    ir_barriers: 0,
                    lds_bytes: 0,
                    compiled: artifact.compile_code_object(llc(), lld()).unwrap(),
                });
            }
        }
        out
    })
}
