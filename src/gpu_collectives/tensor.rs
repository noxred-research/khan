use super::{Context, Fault, FaultKind, GpuType, Operation, Reduction, Scalar, Scan, TensorId};

pub(super) fn execute(ctx: &mut Context<'_>, operation: &Operation) -> Result<(), Fault> {
    match operation {
        Operation::Reduce {
            input,
            output,
            axis,
            kind,
        } => reduce(ctx, *input, *output, *axis, *kind),
        Operation::ExclusiveScan {
            input,
            output,
            axis,
            kind,
        } => scan(ctx, *input, *output, *axis, *kind),
        Operation::Transpose {
            input,
            output,
            permutation,
        } => transpose(ctx, *input, *output, permutation),
        Operation::Histogram { input, output } => histogram(ctx, *input, *output),
        Operation::ScatterModuloAdd {
            input,
            indices,
            mask,
            output,
        } => scatter(ctx, *input, *indices, *mask, *output),
        Operation::Matmul {
            left,
            right,
            output,
        } => matmul(ctx, *left, *right, *output, false),
        Operation::MatmulRelu {
            left,
            right,
            output,
        } => matmul(ctx, *left, *right, *output, true),
        Operation::MaskedSoftmax {
            input,
            mask,
            output,
            axis,
        } => softmax(ctx, *input, *mask, *output, *axis),
        Operation::Relu { input, output } => relu(ctx, *input, *output),
        Operation::LayerNorm {
            input,
            gamma,
            beta,
            output,
            axis,
            epsilon,
        } => layer_norm(ctx, *input, *gamma, *beta, *output, *axis, *epsilon),
        Operation::Attention {
            query,
            key,
            value,
            mask,
            output,
            scale,
        } => attention(ctx, *query, *key, *value, *mask, *output, *scale),
        Operation::FiniteDivide {
            left,
            right,
            output,
        } => divide(ctx, *left, *right, *output),
        Operation::FiniteSqrt { input, output } => sqrt(ctx, *input, *output),
        _ => unreachable!("dispatch contract"),
    }
}

/// Axis coordinates increase within each flattened non-axis coordinate.
/// Logical indexing stays independent of the descriptor's physical strides.
struct Lines {
    width: u64,
    inner: u64,
    rows: u64,
}

impl Lines {
    fn new(ctx: &Context<'_>, input: TensorId, axis: usize) -> Self {
        let width = ctx.shape(input)[axis];
        let inner = ctx.shape(input)[axis + 1..].iter().product();
        let rows = ctx.len(input).checked_div(width).unwrap_or(0);
        Self { width, inner, rows }
    }

    fn index(&self, row: u64, lane: u64) -> u64 {
        (row / self.inner * self.width + lane) * self.inner + row % self.inner
    }
}

fn integer_zero(ctx: &Context<'_>, input: TensorId) -> Scalar {
    match ctx.tensors[input].element {
        GpuType::I32 => Scalar::I32(0),
        GpuType::U32 => Scalar::U32(0),
        _ => unreachable!("checked modulo-add integer type"),
    }
}

fn modulo_add(left: Scalar, right: Scalar) -> Scalar {
    match (left, right) {
        (Scalar::I32(left), Scalar::I32(right)) => Scalar::I32(left.wrapping_add(right)),
        (Scalar::U32(left), Scalar::U32(right)) => Scalar::U32(left.wrapping_add(right)),
        _ => unreachable!("checked modulo-add matching integer types"),
    }
}

const WIDTH: usize = 64;

fn buffer<T: Copy>(
    ctx: &Context<'_>,
    count: usize,
    value: T,
    phase: &'static str,
) -> Result<Vec<T>, Fault> {
    let mut values = Vec::new();
    values
        .try_reserve_exact(count)
        .map_err(|_| ctx.fault(0, phase, FaultKind::AllocationFailure))?;
    values.resize(count, value);
    Ok(values)
}

fn as_f32(value: Scalar) -> f32 {
    let Scalar::F32(value) = value else {
        unreachable!("checked f32 intermediate")
    };
    value
}

fn scalar_add(
    ctx: &Context<'_>,
    left: Scalar,
    right: Scalar,
    index: u64,
    phase: &'static str,
) -> Result<Scalar, Fault> {
    match (left, right) {
        (Scalar::F32(left), Scalar::F32(right)) => {
            Ok(Scalar::F32(ctx.finite(left + right, index, phase)?))
        }
        (left, right) => Ok(modulo_add(left, right)),
    }
}

#[derive(Clone, Copy)]
struct Node {
    value: Scalar,
    valid: bool,
    index: u64,
}

impl Node {
    fn neutral(value: Scalar) -> Self {
        Self {
            value,
            valid: false,
            index: 0,
        }
    }
    fn selected(value: Scalar, index: u64) -> Self {
        Self {
            value,
            valid: true,
            index,
        }
    }
}

struct ReductionScratch {
    first: Vec<Node>,
    second: Vec<Node>,
}

impl ReductionScratch {
    fn new(ctx: &Context<'_>, width: u64, zero: Scalar) -> Result<Self, Fault> {
        let count = width.div_ceil(WIDTH as u64) as usize;
        Ok(Self {
            first: buffer(ctx, count, Node::neutral(zero), "reduction_scratch")?,
            second: buffer(ctx, count, Node::neutral(zero), "reduction_scratch")?,
        })
    }

    fn reduce(
        &mut self,
        ctx: &Context<'_>,
        width: u64,
        kind: Reduction,
        zero: Scalar,
        phase: &'static str,
        mut fetch: impl FnMut(u64) -> Result<Node, Fault>,
    ) -> Result<Node, Fault> {
        if width == 0 {
            return Ok(Node::neutral(zero));
        }
        let mut count = width.div_ceil(WIDTH as u64) as usize;
        for (chunk, slot) in self.first.iter_mut().enumerate().take(count) {
            let mut lanes = [Node::neutral(zero); WIDTH];
            let start = chunk as u64 * WIDTH as u64;
            for lane in 0..(width - start).min(WIDTH as u64) {
                lanes[lane as usize] = fetch(start + lane)?;
            }
            *slot = collapse(ctx, &mut lanes, kind, phase)?;
        }
        let mut in_first = true;
        while count > 1 {
            let (source, target) = if in_first {
                (&self.first, &mut self.second)
            } else {
                (&self.second, &mut self.first)
            };
            let next = count.div_ceil(WIDTH);
            for (chunk, target) in target.iter_mut().enumerate().take(next) {
                let mut lanes = [Node::neutral(zero); WIDTH];
                let start = chunk * WIDTH;
                let length = (count - start).min(WIDTH);
                lanes[..length].copy_from_slice(&source[start..start + length]);
                *target = collapse(ctx, &mut lanes, kind, phase)?;
            }
            count = next;
            in_first = !in_first;
        }
        Ok(if in_first {
            self.first[0]
        } else {
            self.second[0]
        })
    }
}

fn collapse(
    ctx: &Context<'_>,
    lanes: &mut [Node; WIDTH],
    kind: Reduction,
    phase: &'static str,
) -> Result<Node, Fault> {
    let mut stride = 1;
    while stride < WIDTH {
        for left in (0..WIDTH).step_by(2 * stride) {
            let a = lanes[left];
            let b = lanes[left + stride];
            lanes[left] = if kind == Reduction::Max {
                if !a.valid {
                    b
                } else if !b.valid || as_f32(a.value) >= as_f32(b.value) {
                    a
                } else {
                    b
                }
            } else {
                let index = if a.valid { a.index } else { b.index };
                Node {
                    value: scalar_add(ctx, a.value, b.value, index, phase)?,
                    valid: a.valid || b.valid,
                    index,
                }
            };
        }
        stride *= 2;
    }
    Ok(lanes[0])
}

fn reduce(
    ctx: &mut Context<'_>,
    input: TensorId,
    output: TensorId,
    axis: usize,
    kind: Reduction,
) -> Result<(), Fault> {
    let lines = Lines::new(ctx, input, axis);
    if ctx.len(output) == 0 {
        return Ok(());
    }
    if lines.width == 0 && kind == Reduction::Max {
        return Err(ctx.fault(0, "reduce_max", FaultKind::EmptyMaximum));
    }
    let zero = if kind == Reduction::ModuloAdd {
        integer_zero(ctx, input)
    } else {
        Scalar::F32(0.0)
    };
    let mut scratch = ReductionScratch::new(ctx, lines.width, zero)?;
    for row in 0..ctx.len(output) {
        let result = scratch.reduce(ctx, lines.width, kind, zero, "reduce_tree", |lane| {
            let index = lines.index(row, lane);
            let value = if kind == Reduction::ModuloAdd {
                ctx.get(input, index)
            } else {
                Scalar::F32(ctx.f32(input, index, "reduce_input")?)
            };
            Ok(Node::selected(value, index))
        })?;
        ctx.set(output, row, result.value);
    }
    Ok(())
}

fn scan(
    ctx: &mut Context<'_>,
    input: TensorId,
    output: TensorId,
    axis: usize,
    kind: Scan,
) -> Result<(), Fault> {
    let lines = Lines::new(ctx, input, axis);
    if lines.rows == 0 {
        return Ok(());
    }
    let zero = if kind == Scan::ModuloAdd {
        integer_zero(ctx, input)
    } else {
        Scalar::F32(0.0)
    };
    // Portable u32 lengths need at most seven levels, including the input.
    let mut counts = [0usize; 8];
    let mut offsets = [0usize; 8];
    let mut levels = 1;
    counts[0] = lines.width as usize;
    while counts[levels - 1] > 1 {
        counts[levels] = counts[levels - 1].div_ceil(WIDTH);
        offsets[levels] = offsets[levels - 1] + counts[levels - 1];
        levels += 1;
    }
    let total = offsets[levels - 1] + counts[levels - 1];
    let mut prefixes = buffer(ctx, total, zero, "scan_scratch")?;
    for row in 0..lines.rows {
        for lane in 0..lines.width {
            let index = lines.index(row, lane);
            prefixes[lane as usize] = if kind == Scan::ModuloAdd {
                ctx.get(input, index)
            } else {
                Scalar::F32(ctx.f32(input, index, "scan_input")?)
            };
        }
        let mut span = 1u64;
        for level in 0..levels {
            let count = counts[level];
            let offset = offsets[level];
            for chunk in 0..count.div_ceil(WIDTH) {
                let start = chunk * WIDTH;
                let length = (count - start).min(WIDTH);
                let mut lanes = [zero; WIDTH];
                lanes[..length].copy_from_slice(&prefixes[offset + start..offset + start + length]);
                let mut stride = 1;
                while stride < WIDTH {
                    for right in (2 * stride - 1..WIDTH).step_by(2 * stride) {
                        let lane = ((start + right) as u64 * span).min(lines.width - 1);
                        lanes[right] = scalar_add(
                            ctx,
                            lanes[right - stride],
                            lanes[right],
                            lines.index(row, lane),
                            "scan_upsweep",
                        )?;
                    }
                    stride *= 2;
                }
                if level + 1 < levels {
                    prefixes[offsets[level + 1] + chunk] = lanes[WIDTH - 1];
                }
                lanes[WIDTH - 1] = zero;
                stride = WIDTH / 2;
                loop {
                    for right in (2 * stride - 1..WIDTH).step_by(2 * stride) {
                        let saved_left = lanes[right - stride];
                        lanes[right - stride] = lanes[right];
                        let lane = ((start + right) as u64 * span).min(lines.width - 1);
                        lanes[right] = scalar_add(
                            ctx,
                            lanes[right],
                            saved_left,
                            lines.index(row, lane),
                            "scan_downsweep",
                        )?;
                    }
                    if stride == 1 {
                        break;
                    }
                    stride /= 2;
                }
                prefixes[offset + start..offset + start + length].copy_from_slice(&lanes[..length]);
            }
            span *= WIDTH as u64;
        }
        for level in (0..levels - 1).rev() {
            for lane in 0..counts[level] {
                let carry = prefixes[offsets[level + 1] + lane / WIDTH];
                let index = lines.index(row, (lane as u64).min(lines.width - 1));
                prefixes[offsets[level] + lane] = scalar_add(
                    ctx,
                    carry,
                    prefixes[offsets[level] + lane],
                    index,
                    "scan_carry",
                )?;
            }
        }
        for lane in 0..lines.width {
            ctx.set(output, lines.index(row, lane), prefixes[lane as usize]);
        }
    }
    Ok(())
}

fn transpose(
    ctx: &mut Context<'_>,
    input: TensorId,
    output: TensorId,
    permutation: &[usize],
) -> Result<(), Fault> {
    let rank = permutation.len();
    let mut strides = [1u64; 3];
    for axis in (0..rank.saturating_sub(1)).rev() {
        strides[axis] = strides[axis + 1] * ctx.shape(input)[axis + 1];
    }
    for index in 0..ctx.len(output) {
        let mut rest = index;
        let mut source = 0;
        for axis in (0..rank).rev() {
            let extent = ctx.shape(output)[axis];
            source += (rest % extent) * strides[permutation[axis]];
            rest /= extent;
        }
        let value = ctx.get(input, source);
        if let Scalar::F32(value) = value {
            ctx.finite(value, source, "transpose_input")?;
        }
        ctx.set(output, index, value);
    }
    Ok(())
}

fn zero_u32(ctx: &mut Context<'_>, output: TensorId) {
    for index in 0..ctx.len(output) {
        ctx.set(output, index, Scalar::U32(0));
    }
}

fn histogram(ctx: &mut Context<'_>, input: TensorId, output: TensorId) -> Result<(), Fault> {
    zero_u32(ctx, output);
    for index in 0..ctx.len(input) {
        let bin = u64::from(ctx.u32(input, index));
        if bin >= ctx.len(output) {
            return Err(ctx.fault(index, "histogram_index", FaultKind::IndexOutOfBounds));
        }
        let count = ctx.u32(output, bin).wrapping_add(1);
        ctx.set(output, bin, Scalar::U32(count));
    }
    Ok(())
}

fn scatter(
    ctx: &mut Context<'_>,
    input: TensorId,
    indices: TensorId,
    mask: TensorId,
    output: TensorId,
) -> Result<(), Fault> {
    for index in 0..ctx.len(input) {
        if ctx.mask(mask, index)? && u64::from(ctx.u32(indices, index)) >= ctx.len(output) {
            return Err(ctx.fault(index, "scatter_index", FaultKind::IndexOutOfBounds));
        }
    }
    zero_u32(ctx, output);
    for destination in 0..ctx.len(output) {
        let mut sum = 0u32;
        for index in 0..ctx.len(input) {
            if ctx.mask(mask, index)? && u64::from(ctx.u32(indices, index)) == destination {
                sum = sum.wrapping_add(ctx.u32(input, index));
            }
        }
        ctx.set(output, destination, Scalar::U32(sum));
    }
    Ok(())
}

fn matmul(
    ctx: &mut Context<'_>,
    left: TensorId,
    right: TensorId,
    output: TensorId,
    with_relu: bool,
) -> Result<(), Fault> {
    let rank = ctx.shape(left).len();
    let m = ctx.shape(left)[rank - 2];
    let k = ctx.shape(left)[rank - 1];
    let n = ctx.shape(right)[rank - 1];
    for index in 0..ctx.len(output) {
        let row = index / n;
        let batch = row / m;
        let column = index % n;
        let mut sum = 0.0f32;
        for inner in 0..k {
            let a = ctx.f32(left, row * k + inner, "matmul_left")?;
            let b = ctx.f32(right, (batch * k + inner) * n + column, "matmul_right")?;
            let product = ctx.finite(a * b, index, "matmul_product")?;
            sum = ctx.finite(sum + product, index, "matmul_sum")?;
        }
        if with_relu && sum <= 0.0 {
            sum = 0.0;
        }
        ctx.set(output, index, Scalar::F32(sum));
    }
    Ok(())
}

fn exp_weight(ctx: &Context<'_>, value: f32, maximum: f32, index: u64) -> Result<f32, Fault> {
    let delta = ctx.finite(value - maximum, index, "softmax_subtract")?;
    if delta < -80.0 {
        Ok(0.0)
    } else {
        ctx.finite(delta.exp(), index, "softmax_exp")
    }
}

fn normalize_row(
    ctx: &Context<'_>,
    values: &mut [f32],
    mask: TensorId,
    index: impl Fn(u64) -> u64,
    scratch: &mut ReductionScratch,
) -> Result<(), Fault> {
    let width = values.len() as u64;
    let maximum = scratch.reduce(
        ctx,
        width,
        Reduction::Max,
        Scalar::F32(0.0),
        "softmax_max",
        |lane| {
            let logical = index(lane);
            if ctx.mask(mask, logical)? {
                Ok(Node::selected(
                    Scalar::F32(ctx.finite(values[lane as usize], logical, "softmax_input")?),
                    logical,
                ))
            } else {
                Ok(Node::neutral(Scalar::F32(0.0)))
            }
        },
    )?;
    if !maximum.valid {
        values.fill(0.0);
        return Ok(());
    }
    let maximum = as_f32(maximum.value);
    for lane in 0..width {
        let logical = index(lane);
        values[lane as usize] = if ctx.mask(mask, logical)? {
            exp_weight(ctx, values[lane as usize], maximum, logical)?
        } else {
            0.0
        };
    }
    let denominator = scratch.reduce(
        ctx,
        width,
        Reduction::Sum,
        Scalar::F32(0.0),
        "softmax_sum",
        |lane| {
            let logical = index(lane);
            Ok(if ctx.mask(mask, logical)? {
                Node::selected(Scalar::F32(values[lane as usize]), logical)
            } else {
                Node::neutral(Scalar::F32(0.0))
            })
        },
    )?;
    let denominator = as_f32(denominator.value);
    for lane in 0..width {
        let logical = index(lane);
        if ctx.mask(mask, logical)? {
            values[lane as usize] = ctx.finite(
                values[lane as usize] / denominator,
                logical,
                "softmax_divide",
            )?;
        }
    }
    Ok(())
}

fn softmax(
    ctx: &mut Context<'_>,
    input: TensorId,
    mask: TensorId,
    output: TensorId,
    axis: usize,
) -> Result<(), Fault> {
    let lines = Lines::new(ctx, input, axis);
    if lines.rows == 0 {
        return Ok(());
    }
    let mut values = buffer(ctx, lines.width as usize, 0.0f32, "softmax_scratch")?;
    let mut scratch = ReductionScratch::new(ctx, lines.width, Scalar::F32(0.0))?;
    for row in 0..lines.rows {
        for lane in 0..lines.width {
            let index = lines.index(row, lane);
            values[lane as usize] = if ctx.mask(mask, index)? {
                ctx.f32(input, index, "softmax_input")?
            } else {
                0.0
            };
        }
        normalize_row(
            ctx,
            &mut values,
            mask,
            |lane| lines.index(row, lane),
            &mut scratch,
        )?;
        for lane in 0..lines.width {
            ctx.set(
                output,
                lines.index(row, lane),
                Scalar::F32(values[lane as usize]),
            );
        }
    }
    Ok(())
}

fn relu(ctx: &mut Context<'_>, input: TensorId, output: TensorId) -> Result<(), Fault> {
    for index in 0..ctx.len(output) {
        let value = ctx.f32(input, index, "relu_input")?;
        ctx.set(
            output,
            index,
            Scalar::F32(if value > 0.0 { value } else { 0.0 }),
        );
    }
    Ok(())
}

fn layer_norm(
    ctx: &mut Context<'_>,
    input: TensorId,
    gamma: TensorId,
    beta: TensorId,
    output: TensorId,
    axis: usize,
    epsilon: f32,
) -> Result<(), Fault> {
    let lines = Lines::new(ctx, input, axis);
    if lines.rows == 0 {
        return Ok(());
    }
    let mut scratch = ReductionScratch::new(ctx, lines.width, Scalar::F32(0.0))?;
    for row in 0..lines.rows {
        let first = lines.index(row, 0);
        let sum = scratch.reduce(
            ctx,
            lines.width,
            Reduction::Sum,
            Scalar::F32(0.0),
            "layernorm_sum",
            |lane| {
                let index = lines.index(row, lane);
                Ok(Node::selected(
                    Scalar::F32(ctx.f32(input, index, "layernorm_input")?),
                    index,
                ))
            },
        )?;
        let mean = ctx.finite(
            as_f32(sum.value) / lines.width as f32,
            first,
            "layernorm_mean",
        )?;
        let squared_sum = scratch.reduce(
            ctx,
            lines.width,
            Reduction::Sum,
            Scalar::F32(0.0),
            "layernorm_variance_sum",
            |lane| {
                let index = lines.index(row, lane);
                let value = ctx.f32(input, index, "layernorm_input")?;
                let delta = ctx.finite(value - mean, index, "layernorm_subtract")?;
                let square = ctx.finite(delta * delta, index, "layernorm_square")?;
                Ok(Node::selected(Scalar::F32(square), index))
            },
        )?;
        let variance = ctx.finite(
            as_f32(squared_sum.value) / lines.width as f32,
            first,
            "layernorm_variance",
        )?;
        let stabilized = ctx.finite(variance + epsilon, first, "layernorm_epsilon")?;
        let deviation = ctx.finite(stabilized.sqrt(), first, "layernorm_sqrt")?;
        for lane in 0..lines.width {
            let index = lines.index(row, lane);
            let value = ctx.f32(input, index, "layernorm_input")?;
            let delta = ctx.finite(value - mean, index, "layernorm_subtract")?;
            let normalized = ctx.finite(delta / deviation, index, "layernorm_divide")?;
            let scale = ctx.f32(gamma, lane, "layernorm_gamma")?;
            let shift = ctx.f32(beta, lane, "layernorm_beta")?;
            let scaled = ctx.finite(normalized * scale, index, "layernorm_scale")?;
            let result = ctx.finite(scaled + shift, index, "layernorm_shift")?;
            ctx.set(output, index, Scalar::F32(result));
        }
    }
    Ok(())
}

fn attention(
    ctx: &mut Context<'_>,
    query: TensorId,
    key: TensorId,
    value: TensorId,
    mask: TensorId,
    output: TensorId,
    scale: f32,
) -> Result<(), Fault> {
    let m = ctx.shape(query)[1];
    let k = ctx.shape(query)[2];
    let n = ctx.shape(key)[1];
    let d = ctx.shape(value)[2];
    let score_count = ctx.len(mask);
    for index in 0..score_count {
        ctx.mask(mask, index)?;
    }
    if score_count == 0 && ctx.len(output) == 0 {
        return Ok(());
    }
    // Every score is complete before softmax starts. Softmax then replaces
    // scores with probabilities in the same initialized, still-leased buffer.
    let mut scores = buffer(ctx, score_count as usize, 0.0f32, "attention_scratch")?;
    let mut scratch = ReductionScratch::new(ctx, n, Scalar::F32(0.0))?;
    for index in 0..score_count {
        let row = index / n;
        let column = index % n;
        let batch = row / m;
        let mut score = 0.0f32;
        for inner in 0..k {
            let q = ctx.f32(query, row * k + inner, "attention_query")?;
            let key_value = ctx.f32(key, (batch * n + column) * k + inner, "attention_key")?;
            let product = ctx.finite(q * key_value, index, "attention_product")?;
            score = ctx.finite(score + product, index, "attention_score_sum")?;
        }
        scores[index as usize] = score;
    }
    for index in 0..score_count {
        scores[index as usize] =
            ctx.finite(scores[index as usize] * scale, index, "attention_scale")?;
    }
    if let Some(rows) = score_count.checked_div(n) {
        for row in 0..rows {
            let start = (row * n) as usize;
            normalize_row(
                ctx,
                &mut scores[start..start + n as usize],
                mask,
                |lane| row * n + lane,
                &mut scratch,
            )?;
        }
    }
    for index in 0..ctx.len(output) {
        let row = index / d;
        let column = index % d;
        let batch = row / m;
        let mut sum = 0.0f32;
        for source in 0..n {
            let probability = scores[(row * n + source) as usize];
            let payload = ctx.f32(value, (batch * n + source) * d + column, "attention_value")?;
            let product = ctx.finite(probability * payload, index, "attention_weighted_product")?;
            sum = ctx.finite(sum + product, index, "attention_output_sum")?;
        }
        ctx.set(output, index, Scalar::F32(sum));
    }
    Ok(())
}

fn divide(
    ctx: &mut Context<'_>,
    left: TensorId,
    right: TensorId,
    output: TensorId,
) -> Result<(), Fault> {
    for index in 0..ctx.len(output) {
        let numerator = ctx.f32(left, index, "divide_left")?;
        let denominator = ctx.f32(right, index, "divide_right")?;
        if denominator == 0.0 {
            return Err(ctx.fault(index, "divide", FaultKind::DivideByZero));
        }
        let result = ctx.finite(numerator / denominator, index, "divide")?;
        ctx.set(output, index, Scalar::F32(result));
    }
    Ok(())
}

fn sqrt(ctx: &mut Context<'_>, input: TensorId, output: TensorId) -> Result<(), Fault> {
    for index in 0..ctx.len(output) {
        let value = ctx.f32(input, index, "sqrt_input")?;
        if value < 0.0 {
            return Err(ctx.fault(index, "sqrt", FaultKind::NegativeSqrt));
        }
        let result = ctx.finite(value.sqrt(), index, "sqrt")?;
        ctx.set(output, index, Scalar::F32(result));
    }
    Ok(())
}
