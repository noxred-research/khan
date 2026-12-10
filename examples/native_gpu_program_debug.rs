//! Explicit private source/LLVM/PTX/cubin/SASS inspection of a native GPU program
//! (`native-program-lines-v1`). This does not launch a GPU and is not a profiler result.
//!
//! ```sh
//! native_gpu_program_debug histogram  <arch> <new-dir> <source.kh> <length> <bins>
//! native_gpu_program_debug reduce     <arch> <new-dir> <source.kh> <length>
//! native_gpu_program_debug scan       <arch> <new-dir> <source.kh> <length>
//! native_gpu_program_debug transpose  <arch> <new-dir> <source.kh> <rows> <columns>
//! native_gpu_program_debug tile-matmul <arch> <new-dir> <source.kh> <m> <k> <n> [baseline|tiled-cpasync|mma-f16]
//! native_gpu_program_debug softmax    <arch> <new-dir> <rows> <columns>
//! ```
use khan::{
    gpu::{LaunchLimits, NvidiaArchitecture},
    gpu_collective_dag as dag, gpu_collective_source as source, gpu_histogram,
    gpu_native_collective::{self as native, NativeProgram},
    gpu_softmax::{self, SoftmaxShape},
    gpu_tile, gpu_tile_nvptx, gpu_tile_opt_nvptx,
    gpu_tile_plan::MatmulShape,
    gpu_tile_sched::{CopyKind, MmaInput, MmaSchedule, Padding, Schedule, TiledSchedule},
    gpu_transpose,
};
use std::{path::Path, process::ExitCode};

fn number(args: &[String], index: usize) -> Result<u32, String> {
    args.get(index)
        .ok_or_else(|| "missing extent argument".to_owned())?
        .parse::<u32>()
        .map_err(|error| error.to_string())
}

fn lower(
    family: &str,
    architecture: NvidiaArchitecture,
    args: &[String],
    text: Option<&str>,
) -> Result<NativeProgram, String> {
    let text = || text.ok_or_else(|| "this family needs a Khan source file".to_owned());
    let launch = LaunchLimits::default();
    match family {
        "histogram" => {
            let checked = gpu_histogram::compile(
                text()?,
                number(args, 0)?,
                number(args, 1)?,
                &Default::default(),
            )
            .map_err(|e| e.to_string())?;
            native::from_histogram(&checked, architecture)
        }
        "reduce" | "scan" => {
            let checked = source::compile(text()?, number(args, 0)?, &Default::default())
                .map_err(|e| e.to_string())?;
            native::from_collective(&checked, architecture, &launch, &dag::Limits::default())
        }
        "transpose" => {
            let checked = gpu_transpose::compile(
                text()?,
                number(args, 0)?,
                number(args, 1)?,
                &Default::default(),
            )
            .map_err(|e| e.to_string())?;
            native::from_transpose(
                &checked,
                architecture,
                &launch,
                &gpu_transpose::Limits::default(),
            )
        }
        "tile-matmul" => {
            let shape = MatmulShape::rank2(number(args, 0)?, number(args, 1)?, number(args, 2)?);
            let checked = gpu_tile::compile(text()?, shape, &Default::default())
                .map_err(|e| e.to_string())?;
            match args.get(3).map(String::as_str).unwrap_or("baseline") {
                "baseline" => gpu_tile_nvptx::lower_source(&checked, architecture),
                "tiled-cpasync" => gpu_tile_opt_nvptx::lower_scheduled_source(
                    &checked,
                    &Schedule::Tiled(TiledSchedule {
                        bm: 32,
                        bn: 32,
                        bk: 16,
                        tm: 2,
                        tn: 2,
                        copy: CopyKind::CpAsyncDoubleBuffer,
                        padding: Padding::Padded,
                    }),
                    architecture,
                ),
                "mma-f16" => gpu_tile_opt_nvptx::lower_scheduled_source(
                    &checked,
                    &Schedule::Mma(MmaSchedule {
                        bm: 32,
                        bn: 32,
                        bk: 16,
                        warps_m: 2,
                        warps_n: 2,
                        input: MmaInput::F16,
                    }),
                    architecture,
                ),
                other => return Err(format!("unknown tile schedule {other}")),
            }
        }
        "softmax" => gpu_softmax::lower(
            SoftmaxShape {
                rows: number(args, 0)?,
                cols: number(args, 1)?,
            },
            architecture,
        ),
        other => return Err(format!("unknown family {other}")),
    }
    .map_err(|e| e.to_string())
}

fn run() -> Result<(), String> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args.len() < 4 {
        return Err("usage: native_gpu_program_debug <family> <sm_70|sm_80|sm_90|sm_120> <new-private-directory> [<source.kh>] <extents...>".into());
    }
    let family = args[0].as_str();
    let architecture = NvidiaArchitecture::parse(&args[1]).map_err(|e| e.to_string())?;
    let (source_path, extents) = if family == "softmax" {
        (None, &args[3..])
    } else {
        (Some(&args[3]), &args[4..])
    };
    let text = source_path
        .map(|path| std::fs::read_to_string(path).map_err(|e| e.to_string()))
        .transpose()?;
    let program = lower(family, architecture, extents, text.as_deref())?;
    let debug = program.debug_profile().map_err(|e| e.to_string())?;
    let compiled = debug
        .compile(Path::new("llc"), Path::new("ptxas"))
        .map_err(|e| e.to_string())?;
    let inspection = compiled
        .inspect_debug(Path::new("nvdisasm"))
        .map_err(|e| e.to_string())?;
    // A trusted compiler is still allowed to touch its inputs: never publish a source
    // snapshot that changed during compilation or inspection.
    if let (Some(path), Some(text)) = (source_path, &text)
        && std::fs::read(path).map_err(|e| e.to_string())? != text.as_bytes()
    {
        return Err("source changed during native program debug compilation".into());
    }
    compiled
        .publish_debug_bundle(Path::new(&args[2]), &inspection)
        .map_err(|e| e.to_string())?;
    for (index, image) in compiled.images().iter().enumerate() {
        let resources = image.assembler_resources().expect("explicit debug profile");
        println!(
            "kernel {index} {}: registers={}; stack={} bytes; spill stores={} bytes; spill loads={} bytes; cubin {}",
            image.artifact().entry_point(),
            resources.registers,
            resources.stack_frame_bytes,
            resources.spill_store_bytes,
            resources.spill_load_bytes,
            image.cubin_sha256()
        );
    }
    println!(
        "private native program inspection: {}; family={family}; architecture={}; program {}; no device/profiler qualification",
        args[2],
        architecture.name(),
        compiled.sha256()
    );
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
