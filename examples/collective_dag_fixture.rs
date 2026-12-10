//! Emit one actual sealed collective package for cross-language and device checks.
use khan::gpu::{Access, GpuType};
use khan::gpu_collective_dag::{Limits, emit};
use khan::gpu_collectives::{
    self as host, Guard, Operation, Program, Reduction, Scan, Shape, Step, TensorDesc, TileShape,
};
use khan::source::Span;
use std::io::Write;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let operation = args
        .next()
        .ok_or("usage: collective_dag_fixture reduce|scan length [--reference-work limit]")?;
    if !matches!(operation.as_str(), "reduce" | "scan") {
        return Err(
            "usage: collective_dag_fixture reduce|scan length [--reference-work limit]".into(),
        );
    }
    let length: u32 = args.next().ok_or("missing logical length")?.parse()?;
    let mut reference_limits = host::Limits::default();
    if let Some(option) = args.next() {
        if option != "--reference-work" {
            return Err("unexpected extra argument".into());
        }
        reference_limits.max_work = args.next().ok_or("missing reference work limit")?.parse()?;
        if reference_limits.max_work > 1_000_000_000 || args.next().is_some() {
            return Err("fixture reference work limit must be at most 1000000000".into());
        }
    }
    let output = if operation == "reduce" { 1 } else { length };
    let tensors = [(length, Access::Read), (output, Access::InOut)]
        .into_iter()
        .enumerate()
        .map(|(index, (length, access))| {
            Ok(TensorDesc::contiguous(
                index as u64 + 1,
                GpuType::U32,
                access,
                Shape::new(&[u64::from(length)])?,
                true,
            ))
        })
        .collect::<Result<Vec<_>, khan::source::Diagnostic>>()
        .map_err(|diagnostic| format!("{diagnostic:?}"))?;
    let operation = if operation == "reduce" {
        Operation::Reduce {
            input: 0,
            output: 1,
            axis: 0,
            kind: Reduction::ModuloAdd,
        }
    } else {
        Operation::ExclusiveScan {
            input: 0,
            output: 1,
            axis: 0,
            kind: Scan::ModuloAdd,
        }
    };
    let tile = TileShape::new(&[1]).map_err(|diagnostic| format!("{diagnostic:?}"))?;
    let program = host::verify(
        Program {
            tensors,
            steps: vec![Step {
                operation,
                tile,
                guard: Guard::Uniform,
                span: Span::default(),
            }],
        },
        &reference_limits,
    )
    .map_err(|diagnostic| format!("{diagnostic:?}"))?;
    let artifact =
        emit(&program, &Limits::default()).map_err(|diagnostic| format!("{diagnostic:?}"))?;
    std::io::stdout()
        .lock()
        .write_all(artifact.package_bytes())?;
    Ok(())
}
