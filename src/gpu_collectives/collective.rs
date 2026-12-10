use super::{Context, Fault, FaultKind, GpuType, Operation, Reduction, Scalar, Scan, TensorId};

const VALID: u8 = 1;
const FAILED: u8 = 2;

pub(super) fn execute(ctx: &mut Context<'_>, operation: &Operation) -> Result<(), Fault> {
    match *operation {
        Operation::WorkgroupReduce {
            input,
            valid,
            output,
            output_valid,
            width,
            kind,
        } => reduce(ctx, input, valid, output, output_valid, width, kind),
        Operation::WorkgroupScan {
            input,
            valid,
            output,
            output_valid,
            width,
            kind,
        } => scan(ctx, input, valid, output, output_valid, width, kind),
        Operation::SubgroupBallot {
            predicates,
            valid,
            output,
            width,
        } => ballot(ctx, predicates, valid, output, width),
        Operation::SubgroupShuffle {
            input,
            indices,
            valid,
            output,
            output_valid,
            width,
            fill,
        } => shuffle(
            ctx,
            [input, indices, valid],
            [output, output_valid],
            width,
            fill,
        ),
        _ => unreachable!("dispatch contract"),
    }
}

fn remember(first: &mut Option<Fault>, fault: Fault) {
    if first.is_none() {
        *first = Some(fault);
    }
}

fn mask(ctx: &Context<'_>, id: TensorId, index: u64, first: &mut Option<Fault>) -> bool {
    match ctx.mask(id, index) {
        Ok(value) => value,
        Err(fault) => {
            remember(first, fault);
            false
        }
    }
}

fn selected(
    ctx: &Context<'_>,
    id: TensorId,
    index: u64,
    phase: &'static str,
) -> Result<Scalar, Fault> {
    match ctx.get(id, index) {
        Scalar::F32(value) => ctx.finite(value, index, phase).map(Scalar::F32),
        value => Ok(value),
    }
}

fn zero(element: GpuType) -> Scalar {
    match element {
        GpuType::F32 => Scalar::F32(0.0),
        GpuType::I32 => Scalar::I32(0),
        GpuType::U32 => Scalar::U32(0),
        _ => unreachable!("checked structured storage type"),
    }
}

fn finish(first: Option<Fault>) -> Result<(), Fault> {
    match first {
        Some(fault) => Err(fault),
        None => Ok(()),
    }
}

fn reduce(
    ctx: &mut Context<'_>,
    input: TensorId,
    valid: TensorId,
    output: TensorId,
    output_valid: TensorId,
    width: u32,
    kind: Reduction,
) -> Result<(), Fault> {
    let len = ctx.len(input);
    if len == 0 {
        return Ok(());
    }
    let width = width as usize;
    let padded = width.next_power_of_two();
    let neutral = zero(ctx.tensors[input].element);
    let mut values = Vec::new();
    values
        .try_reserve_exact(padded)
        .map_err(|_| ctx.fault(0, "workgroup-scratch", FaultKind::AllocationFailure))?;
    values.resize(padded, neutral);
    let mut flags = Vec::new();
    flags
        .try_reserve_exact(padded)
        .map_err(|_| ctx.fault(0, "workgroup-scratch", FaultKind::AllocationFailure))?;
    flags.resize(padded, 0u8);
    let mut first = None;
    let mut base = 0;
    while base < len {
        // Tail callers and invalid payloads remain neutral participants in every tree level.
        for lane in 0..padded {
            values[lane] = neutral;
            flags[lane] = 0;
            let index = base + lane as u64;
            if lane < width && index < len && mask(ctx, valid, index, &mut first) {
                flags[lane] = VALID;
                match selected(ctx, input, index, "workgroup-input") {
                    Ok(value) => values[lane] = value,
                    Err(fault) => {
                        remember(&mut first, fault);
                        flags[lane] |= FAILED;
                    }
                }
            }
        }
        let mut active = padded;
        let mut stride = 1u64;
        while active > 1 {
            for pair in 0..active / 2 {
                let left = 2 * pair;
                let right = left + 1;
                let combined = flags[left] | flags[right];
                let index = base + left as u64 * stride;
                let value = if combined & FAILED != 0 {
                    Ok(neutral)
                } else {
                    combine(
                        ctx,
                        values[left],
                        values[right],
                        flags[left],
                        flags[right],
                        kind,
                        index,
                    )
                };
                flags[pair] = combined;
                match value {
                    Ok(value) => values[pair] = value,
                    Err(fault) => {
                        remember(&mut first, fault);
                        flags[pair] |= FAILED;
                        values[pair] = neutral;
                    }
                }
            }
            active /= 2;
            stride *= 2;
        }
        let any_valid = flags[0] & VALID != 0;
        for lane in 0..width {
            let index = base + lane as u64;
            if index < len {
                ctx.set(output, index, if any_valid { values[0] } else { neutral });
                ctx.set(output_valid, index, Scalar::U32(u32::from(any_valid)));
            }
        }
        base += width as u64;
    }
    finish(first)
}

fn combine(
    ctx: &Context<'_>,
    left: Scalar,
    right: Scalar,
    left_flags: u8,
    right_flags: u8,
    kind: Reduction,
    index: u64,
) -> Result<Scalar, Fault> {
    if left_flags & VALID == 0 {
        return Ok(right);
    }
    if right_flags & VALID == 0 {
        return Ok(left);
    }
    match (kind, left, right) {
        (Reduction::Sum, Scalar::F32(left), Scalar::F32(right)) => ctx
            .finite(left + right, index, "workgroup-reduce")
            .map(Scalar::F32),
        (Reduction::ModuloAdd, Scalar::U32(left), Scalar::U32(right)) => {
            Ok(Scalar::U32(left.wrapping_add(right)))
        }
        (Reduction::ModuloAdd, Scalar::I32(left), Scalar::I32(right)) => {
            Ok(Scalar::I32(left.wrapping_add(right)))
        }
        (Reduction::Max, Scalar::F32(left), Scalar::F32(right)) => {
            let value = if left >= right { left } else { right };
            Ok(Scalar::F32(value))
        }
        _ => unreachable!("checked workgroup reduction type"),
    }
}

fn scan(
    ctx: &mut Context<'_>,
    input: TensorId,
    valid: TensorId,
    output: TensorId,
    output_valid: TensorId,
    width: u32,
    kind: Scan,
) -> Result<(), Fault> {
    let len = ctx.len(input);
    if len == 0 {
        return Ok(());
    }
    let width = width as usize;
    let padded = width.next_power_of_two();
    let neutral = zero(ctx.tensors[input].element);
    let mut values = Vec::new();
    values
        .try_reserve_exact(padded)
        .map_err(|_| ctx.fault(0, "workgroup-scratch", FaultKind::AllocationFailure))?;
    values.resize(padded, neutral);
    let mut flags = Vec::new();
    flags
        .try_reserve_exact(padded)
        .map_err(|_| ctx.fault(0, "workgroup-scratch", FaultKind::AllocationFailure))?;
    flags.resize(padded, 0u8);
    let mut first = None;
    let mut base = 0;
    while base < len {
        for lane in 0..padded {
            values[lane] = neutral;
            flags[lane] = 0;
            let index = base + lane as u64;
            if lane < width && index < len && mask(ctx, valid, index, &mut first) {
                flags[lane] = VALID;
                match selected(ctx, input, index, "workgroup-input") {
                    Ok(value) => values[lane] = value,
                    Err(fault) => {
                        remember(&mut first, fault);
                        flags[lane] |= FAILED;
                    }
                }
            }
        }
        // Each stage visits the same padded tree, regardless of payload validity.
        let mut span = 2;
        while span <= padded {
            for right in (span - 1..padded).step_by(span) {
                let left = right - span / 2;
                let failed = (flags[left] | flags[right]) & FAILED;
                if failed != 0 {
                    values[right] = neutral;
                    flags[right] |= FAILED;
                    continue;
                }
                match scan_add(
                    ctx,
                    values[left],
                    values[right],
                    kind,
                    base + (right + 1 - span) as u64,
                    "workgroup-scan-upsweep",
                ) {
                    Ok(value) => values[right] = value,
                    Err(fault) => {
                        remember(&mut first, fault);
                        values[right] = neutral;
                        flags[right] |= FAILED;
                    }
                }
            }
            span *= 2;
        }
        // The exclusive root is independent of the total, even when that total faulted.
        values[padded - 1] = neutral;
        flags[padded - 1] &= VALID;
        span = padded;
        while span >= 2 {
            for right in (span - 1..padded).step_by(span) {
                let left = right - span / 2;
                let saved_left = values[left];
                let saved_failed = flags[left] & FAILED;
                let parent_prefix = values[right];
                let parent_failed = flags[right] & FAILED;
                values[left] = parent_prefix;
                flags[left] = (flags[left] & VALID) | parent_failed;
                flags[right] = (flags[right] & VALID) | parent_failed | saved_failed;
                if flags[right] & FAILED != 0 {
                    values[right] = neutral;
                    continue;
                }
                // Operand order is parent prefix followed by the saved left total.
                match scan_add(
                    ctx,
                    parent_prefix,
                    saved_left,
                    kind,
                    base + (right + 1 - span) as u64,
                    "workgroup-scan-downsweep",
                ) {
                    Ok(value) => values[right] = value,
                    Err(fault) => {
                        remember(&mut first, fault);
                        values[right] = neutral;
                        flags[right] |= FAILED;
                    }
                }
            }
            span /= 2;
        }
        for lane in 0..width {
            let index = base + lane as u64;
            if index < len {
                let is_valid = flags[lane] & VALID != 0;
                ctx.set(output, index, if is_valid { values[lane] } else { neutral });
                ctx.set(output_valid, index, Scalar::U32(u32::from(is_valid)));
            }
        }
        base += width as u64;
    }
    finish(first)
}

fn scan_add(
    ctx: &Context<'_>,
    left: Scalar,
    right: Scalar,
    kind: Scan,
    index: u64,
    phase: &'static str,
) -> Result<Scalar, Fault> {
    match (kind, left, right) {
        (Scan::Sum, Scalar::F32(left), Scalar::F32(right)) => {
            ctx.finite(left + right, index, phase).map(Scalar::F32)
        }
        (Scan::ModuloAdd, Scalar::U32(left), Scalar::U32(right)) => {
            Ok(Scalar::U32(left.wrapping_add(right)))
        }
        (Scan::ModuloAdd, Scalar::I32(left), Scalar::I32(right)) => {
            Ok(Scalar::I32(left.wrapping_add(right)))
        }
        _ => unreachable!("checked workgroup scan type"),
    }
}

fn ballot(
    ctx: &mut Context<'_>,
    predicates: TensorId,
    valid: TensorId,
    output: TensorId,
    width: u32,
) -> Result<(), Fault> {
    let words = width.div_ceil(32) as usize;
    let mut first = None;
    let mut base = 0;
    while base < ctx.len(predicates) {
        let mut bits = [0u32; 32];
        for lane in 0..width {
            let index = base + u64::from(lane);
            if mask(ctx, valid, index, &mut first) && mask(ctx, predicates, index, &mut first) {
                bits[lane as usize / 32] |= 1u32 << (lane % 32);
            }
        }
        for lane in 0..width {
            let caller = base + u64::from(lane);
            for (word, &value) in bits[..words].iter().enumerate() {
                ctx.set(
                    output,
                    caller * words as u64 + word as u64,
                    Scalar::U32(value),
                );
            }
        }
        base += u64::from(width);
    }
    finish(first)
}

fn shuffle(
    ctx: &mut Context<'_>,
    inputs: [TensorId; 3],
    outputs: [TensorId; 2],
    width: u32,
    fill: Scalar,
) -> Result<(), Fault> {
    let [input, indices, valid] = inputs;
    let [output, output_valid] = outputs;
    let len = ctx.len(input);
    if len == 0 {
        return Ok(());
    }
    let mut validity = Vec::new();
    validity
        .try_reserve_exact(width as usize)
        .map_err(|_| ctx.fault(0, "subgroup-scratch", FaultKind::AllocationFailure))?;
    validity.resize(width as usize, 0u8);
    let mut first = None;
    let mut base = 0;
    while base < len {
        // Read every caller's mask before consulting any source lane's validity.
        for lane in 0..width {
            validity[lane as usize] =
                u8::from(mask(ctx, valid, base + u64::from(lane), &mut first));
        }
        for lane in 0..width {
            let index = base + u64::from(lane);
            let mut value = fill;
            let mut is_valid = false;
            let source = ctx.u32(indices, index);
            if source < width && validity[source as usize] != 0 {
                match selected(
                    ctx,
                    input,
                    base + u64::from(source),
                    "subgroup-shuffle-input",
                ) {
                    Ok(selected) => {
                        value = selected;
                        is_valid = true;
                    }
                    Err(fault) => remember(&mut first, fault),
                }
            }
            ctx.set(output, index, value);
            ctx.set(output_valid, index, Scalar::U32(u32::from(is_valid)));
        }
        base += u64::from(width);
    }
    finish(first)
}
