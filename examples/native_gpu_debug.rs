//! Explicit private source/LLVM/PTX/cubin/SASS inspection; this does not launch a GPU.
use khan::gpu::{self, NvidiaArchitecture, NvptxOptions};
use std::{path::Path, process::ExitCode};

fn run() -> Result<(), String> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args.len() != 3 {
        return Err("usage: native_gpu_debug <source.kh> <sm_70|sm_80|sm_90|sm_120> <new-private-directory>".into());
    }
    let source = std::fs::read_to_string(&args[0]).map_err(|error| error.to_string())?;
    let architecture = NvidiaArchitecture::parse(&args[1]).map_err(|error| error.to_string())?;
    let checked = gpu::compile(&source, &Default::default(), &Default::default())
        .map_err(|error| error.to_string())?;
    let artifact = gpu::emit_nvptx_debug(&checked, &NvptxOptions { architecture }, &source)
        .map_err(|error| error.to_string())?;
    let image = artifact
        .compile_ptx(Path::new("llc"))
        .and_then(|ptx| ptx.compile_cubin(Path::new("ptxas")))
        .map_err(|error| error.to_string())?;
    let inspection = image
        .inspect_debug(Path::new("nvdisasm"))
        .map_err(|error| error.to_string())?;
    // A trusted compiler is still allowed to touch its inputs. Do not publish a
    // source snapshot which changed during compilation or inspection.
    if std::fs::read(&args[0]).map_err(|error| error.to_string())? != source.as_bytes() {
        return Err("source changed during native debug compilation".into());
    }
    image
        .publish_debug_bundle(Path::new(&args[2]), &inspection)
        .map_err(|error| error.to_string())?;
    let resources = image.assembler_resources().expect("explicit debug profile");
    println!(
        "private native inspection: {}; architecture={}; registers={}; stack={} bytes; spill stores={} bytes; spill loads={} bytes; no device/profiler qualification",
        args[2],
        architecture.name(),
        resources.registers,
        resources.stack_frame_bytes,
        resources.spill_store_bytes,
        resources.spill_load_bytes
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
