//! Schedules for the tiled matmul beyond the fixed 8x8 baseline (P006-T02/T03/T04).
//!
//! A [`Schedule`] names one verified way to run a checked tile program: the 8x8 baseline,
//! a larger **exact** f32 tile (coalesced loads, padded shared layout, optionally a
//! double-buffered `cp.async` K pipeline) whose results are bit-identical to the baseline, or
//! a **specialized** tensor-core schedule (`mma.sync` with f16/bf16 inputs and f32
//! accumulation) that exists only as an explicit opt-in [`NumericMode`]. Nothing here runs a
//! device: it is the capability model, the legality checks, the static resource plan, the
//! analytic shared-memory bank-conflict model and the deterministic heuristic of
//! `docs/spec/gpu.md` ("Proposed choices, P006-T02..T04"). Selection is a pure function of
//! its inputs: no clock, hardware probe, file or network is consulted (K016-AC01).
use crate::gpu::NvidiaArchitecture;
use crate::gpu_tile::MAX_SHARED_BYTES;
use crate::gpu_tile_plan::{MatmulShape, plan_matmul};
use crate::source::{Diagnostic, Span};

/// Schedule legality and capability refusals. Never an accident of a tool failing.
fn refuse(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("E0517", message, Span::default())
}

/// Numeric contract of a schedule. `ExactF32` is the bit-exact default (ordered separate f32
/// multiply/add in ascending K, the contract of the baseline). The two mma modes round each f32
/// input to a 16-bit float (round-to-nearest-even) and accumulate in f32 in an order the
/// hardware defines, so they agree with a reference only within the tolerance contract of
/// [`mma_tolerance`]. A mode is never selected implicitly (K008-AC04: no silent downcast).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NumericMode {
    ExactF32,
    MmaF16F32,
    MmaBf16F32,
}
impl NumericMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ExactF32 => "exact-f32",
            Self::MmaF16F32 => "mma-f16-in-f32-acc",
            Self::MmaBf16F32 => "mma-bf16-in-f32-acc",
        }
    }
    pub fn is_exact(self) -> bool {
        self == Self::ExactF32
    }
    pub fn input(self) -> Option<MmaInput> {
        match self {
            Self::ExactF32 => None,
            Self::MmaF16F32 => Some(MmaInput::F16),
            Self::MmaBf16F32 => Some(MmaInput::Bf16),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MmaInput {
    F16,
    Bf16,
}
impl MmaInput {
    pub fn mode(self) -> NumericMode {
        match self {
            Self::F16 => NumericMode::MmaF16F32,
            Self::Bf16 => NumericMode::MmaBf16F32,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::F16 => "f16",
            Self::Bf16 => "bf16",
        }
    }
}

/// How the exact tiled kernel moves global tiles into shared memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CopyKind {
    /// Guarded `ld.global`, finite check, `st.shared`; one stage, two barriers per K block.
    Sync,
    /// Double-buffered `cp.async` (sm_80+): the next K block is in flight while the current one
    /// is multiplied; one barrier per K block.
    CpAsyncDoubleBuffer,
}
/// Shared tile row padding of the exact kernel. `Unpadded` is retained as the measured
/// control that shows the bank conflicts padding removes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Padding {
    Unpadded,
    Padded,
}

/// Exact f32 tile: `bm x bn` output tile, `bk` K block, `tm x tn` outputs per thread (strided so
/// consecutive lanes touch consecutive columns). Threads are `(bm/tm)*(bn/tn)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TiledSchedule {
    pub bm: u32,
    pub bn: u32,
    pub bk: u32,
    pub tm: u32,
    pub tn: u32,
    pub copy: CopyKind,
    pub padding: Padding,
}
/// Tensor-core tile: `bm x bn` output tile of `warps_m x warps_n` warps (each warp owns a
/// `(bm/warps_m) x (bn/warps_n)` sub-tile of `m16n8k16` operations), K block `bk` (16 or 32).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MmaSchedule {
    pub bm: u32,
    pub bn: u32,
    pub bk: u32,
    pub warps_m: u32,
    pub warps_n: u32,
    pub input: MmaInput,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Schedule {
    /// The Proposed baseline: 8x8 tile, 64 lanes, no pipelining (`gpu_tile_nvptx`).
    Baseline8x8,
    Tiled(TiledSchedule),
    Mma(MmaSchedule),
}

pub const MAX_SCHEDULED_THREADS: u32 = 256;
/// Elements one thread stages per K block (A plus B). Bounds the unrolled code size and the
/// prefetch registers so every admitted schedule fits the 1 MiB artifact budget.
pub const MAX_ELEMENTS_PER_THREAD: u32 = 32;
/// `m16n8k16` tiles per warp (accumulator registers are four times this).
pub const MAX_MMA_TILES_PER_WARP: u32 = 8;
pub const TILED_DIMS: [u32; 3] = [16, 32, 64];
pub const TILED_BKS: [u32; 3] = [8, 16, 32];
pub const MMA_BMS: [u32; 4] = [16, 32, 64, 128];
pub const MMA_BNS: [u32; 5] = [8, 16, 32, 64, 128];
pub const MMA_BKS: [u32; 2] = [16, 32];

impl Schedule {
    pub fn numeric(&self) -> NumericMode {
        match self {
            Self::Baseline8x8 | Self::Tiled(_) => NumericMode::ExactF32,
            Self::Mma(m) => m.input.mode(),
        }
    }
    pub fn threads(&self) -> u32 {
        match self {
            Self::Baseline8x8 => 64,
            Self::Tiled(t) => (t.bm / t.tm) * (t.bn / t.tn),
            Self::Mma(m) => 32 * m.warps_m * m.warps_n,
        }
    }
    /// Output tile (rows, columns).
    pub fn tile(&self) -> (u32, u32) {
        match self {
            Self::Baseline8x8 => (8, 8),
            Self::Tiled(t) => (t.bm, t.bn),
            Self::Mma(m) => (m.bm, m.bn),
        }
    }
    pub fn k_block(&self) -> u32 {
        match self {
            Self::Baseline8x8 => 8,
            Self::Tiled(t) => t.bk,
            Self::Mma(m) => m.bk,
        }
    }
    /// Stable, filesystem- and identifier-safe name.
    pub fn id(&self) -> String {
        match self {
            Self::Baseline8x8 => "baseline-8x8x8-w64".into(),
            Self::Tiled(t) => format!(
                "tiled-{}x{}x{}-t{}x{}-{}-{}",
                t.bm,
                t.bn,
                t.bk,
                t.tm,
                t.tn,
                match t.copy {
                    CopyKind::Sync => "sync",
                    CopyKind::CpAsyncDoubleBuffer => "cpasync2",
                },
                match t.padding {
                    Padding::Unpadded => "unpadded",
                    Padding::Padded => "padded",
                }
            ),
            Self::Mma(m) => format!(
                "mma-{}-{}x{}x{}-w{}x{}",
                m.input.name(),
                m.bm,
                m.bn,
                m.bk,
                m.warps_m,
                m.warps_n
            ),
        }
    }
    /// Specialized variants use target-specific instructions; the baseline and every exact
    /// tiled schedule are portable-exact (K008-AC04 distinguishes them in artifacts).
    pub fn class(&self) -> &'static str {
        match self {
            Self::Baseline8x8 => "portable-exact",
            Self::Tiled(t) if t.copy == CopyKind::Sync => "portable-exact",
            Self::Tiled(_) => "specialized-nvidia",
            Self::Mma(_) => "specialized-nvidia",
        }
    }
    /// Earliest base architecture that has every instruction of the schedule.
    pub fn minimum_architecture(&self) -> NvidiaArchitecture {
        match self {
            Self::Baseline8x8 => NvidiaArchitecture::Sm70,
            Self::Tiled(t) if t.copy == CopyKind::Sync => NvidiaArchitecture::Sm70,
            Self::Tiled(_) | Self::Mma(_) => NvidiaArchitecture::Sm80,
        }
    }
    /// Inverse of [`Self::id`]. Accepts exactly the strings `id` produces (including the
    /// unpadded control); anything else, and any dimension `id` could not have produced from a
    /// legal schedule, is `None`. Legality against a target is [`Self::check`]'s job.
    pub fn parse(id: &str) -> Option<Self> {
        fn pair(text: &str, prefix: &str) -> Option<(u32, u32)> {
            let (a, b) = text.strip_prefix(prefix)?.split_once('x')?;
            Some((a.parse().ok()?, b.parse().ok()?))
        }
        let parts: Vec<&str> = id.split('-').collect();
        let schedule = match parts.as_slice() {
            ["baseline", "8x8x8", "w64"] => Self::Baseline8x8,
            ["tiled", tile, micro, copy, padding] => {
                let mut dims = tile.split('x').map(|v| v.parse::<u32>().ok());
                let (bm, bn, bk) = (dims.next()??, dims.next()??, dims.next()??);
                if dims.next().is_some() {
                    return None;
                }
                let (tm, tn) = pair(micro, "t")?;
                Self::Tiled(TiledSchedule {
                    bm,
                    bn,
                    bk,
                    tm,
                    tn,
                    copy: match *copy {
                        "sync" => CopyKind::Sync,
                        "cpasync2" => CopyKind::CpAsyncDoubleBuffer,
                        _ => return None,
                    },
                    padding: match *padding {
                        "unpadded" => Padding::Unpadded,
                        "padded" => Padding::Padded,
                        _ => return None,
                    },
                })
            }
            ["mma", input, tile, warps] => {
                let mut dims = tile.split('x').map(|v| v.parse::<u32>().ok());
                let (bm, bn, bk) = (dims.next()??, dims.next()??, dims.next()??);
                if dims.next().is_some() {
                    return None;
                }
                let (warps_m, warps_n) = pair(warps, "w")?;
                Self::Mma(MmaSchedule {
                    bm,
                    bn,
                    bk,
                    warps_m,
                    warps_n,
                    input: match *input {
                        "f16" => MmaInput::F16,
                        "bf16" => MmaInput::Bf16,
                        _ => return None,
                    },
                })
            }
            _ => return None,
        };
        (schedule.id() == id).then_some(schedule)
    }
}

/// What a target can run. Built from the architecture alone ([`Self::for_architecture`]) or
/// refined with the actual device's limits ([`Self::with_device`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TargetCaps {
    pub architecture: NvidiaArchitecture,
    /// `cp.async` (sm_80+).
    pub cp_async: bool,
    /// `mma.sync.aligned.m16n8k16` for f16 and bf16 inputs with f32 accumulation (sm_80+).
    pub mma_m16n8k16: bool,
    pub max_threads_per_block: u32,
    pub max_shared_bytes_per_block: u32,
    /// Multiprocessor count; zero when unknown (the heuristic then assumes
    /// [`ASSUMED_MULTIPROCESSORS`], recorded in the decision).
    pub multiprocessors: u32,
}
pub const ASSUMED_MULTIPROCESSORS: u32 = 16;
impl TargetCaps {
    pub fn for_architecture(architecture: NvidiaArchitecture) -> Self {
        let modern = architecture >= NvidiaArchitecture::Sm80;
        Self {
            architecture,
            cp_async: modern,
            mma_m16n8k16: modern,
            max_threads_per_block: 1024,
            max_shared_bytes_per_block: MAX_SHARED_BYTES,
            multiprocessors: 0,
        }
    }
    /// Tighten to the actual device. Limits can only shrink what the architecture allows.
    pub fn with_device(
        mut self,
        multiprocessors: u32,
        max_threads_per_block: u32,
        max_shared_bytes_per_block: u32,
    ) -> Self {
        self.multiprocessors = multiprocessors;
        self.max_threads_per_block = self.max_threads_per_block.min(max_threads_per_block);
        self.max_shared_bytes_per_block = self
            .max_shared_bytes_per_block
            .min(max_shared_bytes_per_block);
        self
    }
    pub fn effective_multiprocessors(&self) -> u32 {
        if self.multiprocessors == 0 {
            ASSUMED_MULTIPROCESSORS
        } else {
            self.multiprocessors
        }
    }
    fn record(&self) -> String {
        format!(
            "{}|cp.async={}|mma.m16n8k16={}|threads<={}|shared<={}|sms={}",
            self.architecture.name(),
            self.cp_async,
            self.mma_m16n8k16,
            self.max_threads_per_block,
            self.max_shared_bytes_per_block,
            self.multiprocessors
        )
    }
}

/// Static resource plan of a schedule: what the planner promises before any assembler runs.
/// `ptxas --verbose` (`CompiledPtxArtifact::resource_report`) reports what the assembler
/// actually produced; tests compare the two (shared bytes must agree exactly).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResourcePlan {
    pub threads: u32,
    pub shared_bytes: u32,
    pub stages: u32,
    pub barriers_per_k_block: u32,
    /// Elements each thread moves from global to shared per K block (A + B).
    pub global_elements_per_thread_per_k_block: u32,
    /// `cp.async.commit_group` / `cp.async.wait_group` per K block (zero for synchronous schedules).
    pub async_groups_per_k_block: u32,
    pub accumulator_registers_per_thread: u32,
}

impl TiledSchedule {
    pub fn stages(&self) -> u32 {
        match self.copy {
            CopyKind::Sync => 1,
            CopyKind::CpAsyncDoubleBuffer => 2,
        }
    }
    /// Row padding of the A and B shared tiles, in words. `Unpadded` is 0. `Padded` is chosen by
    /// the analytic bank model ([`tiled_bank_model_with`]): for each operand the smallest pad in
    /// `0..=8` that minimizes the worst conflict degree over every access pattern and both
    /// right-operand layouts, so the pad is a pure function of the tile shape.
    pub fn pads(&self) -> (u32, u32) {
        if self.padding == Padding::Unpadded {
            return (0, 0);
        }
        // The search is a pure function of the tile shape; memoize it (it runs the bank model).
        type Memo = std::sync::Mutex<std::collections::HashMap<[u32; 5], (u32, u32)>>;
        static MEMO: std::sync::OnceLock<Memo> = std::sync::OnceLock::new();
        let key = [self.bm, self.bn, self.bk, self.tm, self.tn];
        let memo = MEMO.get_or_init(Memo::default);
        if let Some(&pads) = memo.lock().unwrap().get(&key) {
            return pads;
        }
        let worst = |pad_a: u32, pad_b: u32| -> (u32, u32) {
            let mut a = 0;
            let mut b = 0;
            for transposed in [false, true] {
                let m = tiled_bank_model_with(self, transposed, pad_a, pad_b);
                a = a.max(m.a_read.max(m.a_store));
                b = b.max(m.b_read.max(m.b_store));
            }
            (a, b)
        };
        let pad_a = (0..=8).min_by_key(|&p| (worst(p, 0).0, p)).unwrap();
        let pad_b = (0..=8).min_by_key(|&p| (worst(0, p).1, p)).unwrap();
        memo.lock().unwrap().insert(key, (pad_a, pad_b));
        (pad_a, pad_b)
    }
    pub fn pad_a(&self) -> u32 {
        self.pads().0
    }
    pub fn pad_b(&self) -> u32 {
        self.pads().1
    }
    /// Words of one A stage: `[bm][bk + pad]`.
    pub fn a_stage_words(&self) -> u32 {
        self.bm * (self.bk + self.pads().0)
    }
    /// Words of one B stage: `[bk][bn + pad]`.
    pub fn b_stage_words(&self) -> u32 {
        self.bk * (self.bn + self.pads().1)
    }
}
impl MmaSchedule {
    /// Words per operand panel row: eight 32-bit words hold one 16-wide K panel of f16/bf16.
    pub fn a_stage_words(&self) -> u32 {
        (self.bk / 16) * mma_panel_stride(self.bm)
    }
    pub fn b_stage_words(&self) -> u32 {
        (self.bk / 16) * mma_panel_stride(self.bn)
    }
    pub fn warp_tile(&self) -> (u32, u32) {
        (self.bm / self.warps_m, self.bn / self.warps_n)
    }
    pub fn mma_tiles(&self) -> (u32, u32) {
        let (wm, wn) = self.warp_tile();
        (wm / 16, wn / 8)
    }
}

impl Schedule {
    /// Geometry and capability legality. Every failure is E0517 with the reason; a schedule
    /// that passes can be lowered. Target refusals never fall back to another numeric mode.
    pub fn check(&self, caps: &TargetCaps) -> Result<ResourcePlan, Diagnostic> {
        let id = self.id();
        if caps.architecture < self.minimum_architecture() {
            let what = match self {
                Self::Mma(_) => "mma.sync.aligned.m16n8k16 tensor-core instructions",
                _ => "cp.async",
            };
            return Err(refuse(format!(
                "schedule {id} needs {what}, unavailable on {} (requires {} or newer); no silent fallback to another numeric mode or schedule",
                caps.architecture.name(),
                self.minimum_architecture().name()
            )));
        }
        match self {
            Self::Tiled(t) if t.copy == CopyKind::CpAsyncDoubleBuffer && !caps.cp_async => {
                return Err(refuse(format!(
                    "schedule {id} needs cp.async which the target does not provide"
                )));
            }
            Self::Mma(_) if !caps.mma_m16n8k16 => {
                return Err(refuse(format!(
                    "schedule {id} needs m16n8k16 tensor-core instructions which the target does not provide"
                )));
            }
            _ => {}
        }
        let plan = match self {
            Self::Baseline8x8 => ResourcePlan {
                threads: 64,
                shared_bytes: 512,
                stages: 1,
                barriers_per_k_block: 2,
                global_elements_per_thread_per_k_block: 2,
                async_groups_per_k_block: 0,
                accumulator_registers_per_thread: 1,
            },
            Self::Tiled(t) => {
                if !TILED_DIMS.contains(&t.bm)
                    || !TILED_DIMS.contains(&t.bn)
                    || !TILED_BKS.contains(&t.bk)
                    || ![1, 2, 4].contains(&t.tm)
                    || ![1, 2, 4].contains(&t.tn)
                    || t.bm % t.tm != 0
                    || t.bn % t.tn != 0
                {
                    return Err(refuse(format!(
                        "schedule {id} is outside the tiled schedule space (tiles {TILED_DIMS:?}, K blocks {TILED_BKS:?}, micro tiles 1/2/4)"
                    )));
                }
                let threads = (t.bm / t.tm) * (t.bn / t.tn);
                if threads % 32 != 0 || threads > MAX_SCHEDULED_THREADS {
                    return Err(refuse(format!(
                        "schedule {id} uses {threads} threads; need a multiple of 32 up to {MAX_SCHEDULED_THREADS}"
                    )));
                }
                let (a, b) = (t.bm * t.bk, t.bk * t.bn);
                if a % threads != 0 || b % threads != 0 {
                    return Err(refuse(format!(
                        "schedule {id}: {threads} threads cannot evenly cooperatively load a {}x{} A tile and {}x{} B tile",
                        t.bm, t.bk, t.bk, t.bn
                    )));
                }
                if (a + b) / threads > MAX_ELEMENTS_PER_THREAD {
                    return Err(refuse(format!(
                        "schedule {id} stages {} elements per thread per K block; at most {MAX_ELEMENTS_PER_THREAD}",
                        (a + b) / threads
                    )));
                }
                ResourcePlan {
                    threads,
                    shared_bytes: 4 * t.stages() * (t.a_stage_words() + t.b_stage_words()),
                    stages: t.stages(),
                    barriers_per_k_block: if t.stages() == 2 { 1 } else { 2 },
                    global_elements_per_thread_per_k_block: (a + b) / threads,
                    async_groups_per_k_block: u32::from(t.stages() == 2),
                    accumulator_registers_per_thread: t.tm * t.tn,
                }
            }
            Self::Mma(m) => {
                if !MMA_BMS.contains(&m.bm)
                    || !MMA_BNS.contains(&m.bn)
                    || !MMA_BKS.contains(&m.bk)
                    || ![1, 2, 4].contains(&m.warps_m)
                    || ![1, 2, 4].contains(&m.warps_n)
                    || m.bm % (16 * m.warps_m) != 0
                    || m.bn % (8 * m.warps_n) != 0
                {
                    return Err(refuse(format!(
                        "schedule {id} is outside the mma schedule space (m16n8k16 warp tiles must tile the block)"
                    )));
                }
                let threads = 32 * m.warps_m * m.warps_n;
                if threads > MAX_SCHEDULED_THREADS {
                    return Err(refuse(format!(
                        "schedule {id} uses {threads} threads; at most {MAX_SCHEDULED_THREADS}"
                    )));
                }
                let (a, b) = (m.bm * m.bk, m.bk * m.bn);
                if a % threads != 0 || b % threads != 0 {
                    return Err(refuse(format!(
                        "schedule {id}: {threads} threads cannot evenly cooperatively load the operand tiles"
                    )));
                }
                let (mt, nt) = m.mma_tiles();
                if mt * nt > MAX_MMA_TILES_PER_WARP || (a + b) / threads > MAX_ELEMENTS_PER_THREAD {
                    return Err(refuse(format!(
                        "schedule {id} holds {} mma tiles per warp and stages {} elements per thread; at most {MAX_MMA_TILES_PER_WARP} and {MAX_ELEMENTS_PER_THREAD}",
                        mt * nt,
                        (a + b) / threads
                    )));
                }
                ResourcePlan {
                    threads,
                    shared_bytes: 4 * 2 * (m.a_stage_words() + m.b_stage_words()),
                    stages: 2,
                    barriers_per_k_block: 1,
                    global_elements_per_thread_per_k_block: (a + b) / threads,
                    async_groups_per_k_block: 0,
                    accumulator_registers_per_thread: 4 * mt * nt,
                }
            }
        };
        if plan.threads > caps.max_threads_per_block {
            return Err(refuse(format!(
                "schedule {id} needs {} threads; the target allows {}",
                plan.threads, caps.max_threads_per_block
            )));
        }
        if plan.shared_bytes > caps.max_shared_bytes_per_block {
            return Err(refuse(format!(
                "schedule {id} needs {} bytes of static shared memory; the target allows {}",
                plan.shared_bytes, caps.max_shared_bytes_per_block
            )));
        }
        Ok(plan)
    }
}

/// Every schedule of the exact (bit-identical) family in a fixed order: the baseline, then
/// every legal padded tiled schedule (synchronous before `cp.async`). The unpadded control is
/// not part of any search space.
pub fn exact_space(caps: &TargetCaps) -> Vec<Schedule> {
    let mut out = vec![Schedule::Baseline8x8];
    for copy in [CopyKind::Sync, CopyKind::CpAsyncDoubleBuffer] {
        for bm in TILED_DIMS {
            for bn in TILED_DIMS {
                for bk in TILED_BKS {
                    for (tm, tn) in [(2, 2), (4, 2), (2, 4), (4, 4)] {
                        let schedule = Schedule::Tiled(TiledSchedule {
                            bm,
                            bn,
                            bk,
                            tm,
                            tn,
                            copy,
                            padding: Padding::Padded,
                        });
                        if schedule.check(caps).is_ok() {
                            out.push(schedule);
                        }
                    }
                }
            }
        }
    }
    out
}
/// Every legal tensor-core schedule for one input type, in a fixed order.
pub fn mma_space(caps: &TargetCaps, input: MmaInput) -> Vec<Schedule> {
    let mut out = Vec::new();
    for bm in MMA_BMS {
        for bn in MMA_BNS {
            for bk in MMA_BKS {
                for (warps_m, warps_n) in [
                    (1, 1),
                    (2, 1),
                    (1, 2),
                    (2, 2),
                    (4, 1),
                    (1, 4),
                    (4, 2),
                    (2, 4),
                ] {
                    let schedule = Schedule::Mma(MmaSchedule {
                        bm,
                        bn,
                        bk,
                        warps_m,
                        warps_n,
                        input,
                    });
                    if schedule.check(caps).is_ok() {
                        out.push(schedule);
                    }
                }
            }
        }
    }
    out
}
/// The search space of a numeric mode on a target. Empty only when the mode is unavailable
/// (an mma mode on a target without tensor cores) — a refusal, never a fallback.
pub fn space(mode: NumericMode, caps: &TargetCaps) -> Vec<Schedule> {
    match mode.input() {
        None => exact_space(caps),
        Some(input) => mma_space(caps, input),
    }
}

// ------------------------------------------------------------------ bank-conflict model

/// Worst shared-memory bank conflict degree over the given 32-bit word addresses of one warp
/// access: the maximum number of **distinct words** that map to one of the 32 banks (identical
/// words broadcast and do not conflict). One means conflict free.
pub fn bank_conflict_degree(words: &[u32]) -> u32 {
    let mut banks: [Vec<u32>; 32] = std::array::from_fn(|_| Vec::new());
    for &word in words {
        let bank = &mut banks[(word % 32) as usize];
        if !bank.contains(&word) {
            bank.push(word);
        }
    }
    banks
        .iter()
        .map(|b| b.len() as u32)
        .max()
        .unwrap_or(0)
        .max(1)
}
/// Predicted worst-case degrees of the four shared-memory access patterns of the exact tiled
/// kernel over every warp of the block, every K step and every micro-tile slot. The patterns
/// are the same index formulas the lowering emits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SharedAccessModel {
    pub a_read: u32,
    pub b_read: u32,
    pub a_store: u32,
    pub b_store: u32,
}
/// `right_transposed` selects the `[N][K]` right operand whose global reads run along K.
pub fn tiled_bank_model(t: &TiledSchedule, right_transposed: bool) -> SharedAccessModel {
    let (pad_a, pad_b) = t.pads();
    tiled_bank_model_with(t, right_transposed, pad_a, pad_b)
}
/// As [`tiled_bank_model`] for explicit row paddings (the search space of [`TiledSchedule::pads`]).
pub fn tiled_bank_model_with(
    t: &TiledSchedule,
    right_transposed: bool,
    pad_a: u32,
    pad_b: u32,
) -> SharedAccessModel {
    let threads = (t.bm / t.tm) * (t.bn / t.tn);
    let tx_count = t.bn / t.tn;
    let ty_count = t.bm / t.tm;
    let (sa, sb) = (t.bk + pad_a, t.bn + pad_b);
    let mut model = SharedAccessModel {
        a_read: 1,
        b_read: 1,
        a_store: 1,
        b_store: 1,
    };
    for warp in 0..threads.div_ceil(32) {
        let lanes: Vec<u32> = (warp * 32..(warp * 32 + 32).min(threads)).collect();
        for kk in 0..t.bk {
            for i in 0..t.tm {
                let a: Vec<u32> = lanes
                    .iter()
                    .map(|&tid| (tid / tx_count + i * ty_count) * sa + kk)
                    .collect();
                model.a_read = model.a_read.max(bank_conflict_degree(&a));
            }
            for j in 0..t.tn {
                let b: Vec<u32> = lanes
                    .iter()
                    .map(|&tid| kk * sb + tid % tx_count + j * tx_count)
                    .collect();
                model.b_read = model.b_read.max(bank_conflict_degree(&b));
            }
        }
        for it in 0..(t.bm * t.bk) / threads {
            let a: Vec<u32> = lanes
                .iter()
                .map(|&tid| {
                    let e = tid + it * threads;
                    (e / t.bk) * sa + e % t.bk
                })
                .collect();
            model.a_store = model.a_store.max(bank_conflict_degree(&a));
        }
        for it in 0..(t.bk * t.bn) / threads {
            let b: Vec<u32> = lanes
                .iter()
                .map(|&tid| {
                    let e = tid + it * threads;
                    if right_transposed {
                        // Global `[n][k]`: consecutive lanes run along k, stored at `k*sb + n`.
                        let (n, k) = (e / t.bk, e % t.bk);
                        k * sb + n
                    } else {
                        let (k, n) = (e / t.bn, e % t.bn);
                        k * sb + n
                    }
                })
                .collect();
            model.b_store = model.b_store.max(bank_conflict_degree(&b));
        }
    }
    model
}

/// Swizzle of the tensor-core operand panels: `f(j)` for `j = (row >> 2) & 7` rotates the low
/// bit of `j` to bit 2 so that rows `g` and `g + 4` of an `m16n8k16` fragment read disjoint
/// 4-word groups while 32 consecutive rows still write 32 distinct banks.
pub fn mma_swizzle(row: u32) -> u32 {
    let j = (row >> 2) & 7;
    ((j & 1) << 2) | (j >> 1)
}
/// Word index of K-pair `kp` (0..8) of `row` inside one 16-wide K panel of `rows` rows.
/// Words between consecutive 16-wide K panels of an operand with `rows` rows: the panel itself
/// plus one eight-word pad, so a warp's 16-bit stores that straddle two panels (when the K block
/// is 32) land in different banks.
pub fn mma_panel_stride(rows: u32) -> u32 {
    rows * 8 + 8
}
pub fn mma_panel_word(row: u32, kp: u32) -> u32 {
    row * 8 + (kp ^ mma_swizzle(row))
}
/// Predicted worst-case degrees of the tensor-core operand accesses: fragment loads
/// (32-bit words per lane) and the 16-bit element stores that fill the panels.
pub fn mma_bank_model(m: &MmaSchedule, right_transposed: bool) -> SharedAccessModel {
    let threads = 32 * m.warps_m * m.warps_n;
    let (mt, nt) = m.mma_tiles();
    let (wtm, wtn) = m.warp_tile();
    let mut model = SharedAccessModel {
        a_read: 1,
        b_read: 1,
        a_store: 1,
        b_store: 1,
    };
    for warp in 0..m.warps_m * m.warps_n {
        let (wy, wx) = (warp / m.warps_n, warp % m.warps_n);
        for panel in 0..m.bk / 16 {
            let a_base = panel * mma_panel_stride(m.bm);
            let b_base = panel * mma_panel_stride(m.bn);
            for tile in 0..mt {
                for reg in 0..4u32 {
                    let words: Vec<u32> = (0..32u32)
                        .map(|lane| {
                            let (g, t) = (lane >> 2, lane & 3);
                            let row = wy * wtm + tile * 16 + g + if reg & 1 == 1 { 8 } else { 0 };
                            let kp = t + if reg & 2 == 2 { 4 } else { 0 };
                            a_base + mma_panel_word(row, kp)
                        })
                        .collect();
                    model.a_read = model.a_read.max(bank_conflict_degree(&words));
                }
            }
            for tile in 0..nt {
                for reg in 0..2u32 {
                    let words: Vec<u32> = (0..32u32)
                        .map(|lane| {
                            let (g, t) = (lane >> 2, lane & 3);
                            let row = wx * wtn + tile * 8 + g;
                            b_base + mma_panel_word(row, t + 4 * reg)
                        })
                        .collect();
                    model.b_read = model.b_read.max(bank_conflict_degree(&words));
                }
            }
        }
    }
    // Stores: a 16-bit element lands in the word of its K pair; two lanes that hit the same
    // word (different halves) are one word access, not a conflict.
    for warp in 0..threads / 32 {
        let lanes: Vec<u32> = (warp * 32..warp * 32 + 32).collect();
        for it in 0..(m.bm * m.bk) / threads {
            let words: Vec<u32> = lanes
                .iter()
                .map(|&tid| {
                    let e = tid + it * threads;
                    let (row, k) = (e / m.bk, e % m.bk);
                    (k / 16) * mma_panel_stride(m.bm) + mma_panel_word(row, (k % 16) / 2)
                })
                .collect();
            model.a_store = model.a_store.max(bank_conflict_degree(&words));
        }
        for it in 0..(m.bk * m.bn) / threads {
            let words: Vec<u32> = lanes
                .iter()
                .map(|&tid| {
                    let e = tid + it * threads;
                    let (n, k) = if right_transposed {
                        (e / m.bk, e % m.bk)
                    } else {
                        (e % m.bn, e / m.bn)
                    };
                    (k / 16) * mma_panel_stride(m.bn) + mma_panel_word(n, (k % 16) / 2)
                })
                .collect();
            model.b_store = model.b_store.max(bank_conflict_degree(&words));
        }
    }
    model
}

// ------------------------------------------------------------------ deterministic heuristic

/// What the heuristic decides from. Everything that can change the choice is here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub shape: MatmulShape,
    pub relu: bool,
    pub right_transposed: bool,
    pub mode: NumericMode,
}
/// A recorded decision. `record()` is the canonical text that identifies it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decision {
    pub request: Request,
    pub caps: TargetCaps,
    pub schedule: Schedule,
    /// Why this schedule: one short fixed token per rule that fired.
    pub reason: &'static str,
    /// Admissible candidates that were scored, in score order (best first), capped.
    pub ranked: Vec<Schedule>,
}
/// Work below this many multiply-accumulates is launch-bound: the baseline is chosen.
pub const SMALL_WORK_MACS: u64 = 1 << 15;
/// Tile waste (padded minus useful output elements, per mille of padded) above which a
/// candidate falls into the worst class.
pub const MAX_WASTE_PERMILLE: u64 = 250;
/// Workgroups wanted per multiprocessor before a candidate counts as filling the device.
pub const WORKGROUPS_PER_MULTIPROCESSOR: u64 = 1;
/// K block the exploratory RTX 5090 sweep (`rtx5090-exploratory-schedule-timing-2026-11-14.json`)
/// favoured among otherwise equal tiles; ties are broken by distance to it.
pub const PREFERRED_K_BLOCK: u32 = 16;
/// Warps per block preferred among otherwise equal tensor-core tiles (same sweep).
pub const PREFERRED_WARPS: u32 = 8;
pub const RANKED_KEPT: usize = 8;

impl Decision {
    pub fn record(&self) -> String {
        let s = &self.request.shape;
        format!(
            "khan-tile-schedule-decision-v1|shape={}x{}x{}x{}|relu={}|right_transposed={}|mode={}|caps={}|schedule={}|class={}|reason={}|ranked=[{}]",
            s.batch,
            s.m,
            s.k,
            s.n,
            self.request.relu,
            self.request.right_transposed,
            self.request.mode.as_str(),
            self.caps.record(),
            self.schedule.id(),
            self.schedule.class(),
            self.reason,
            self.ranked
                .iter()
                .map(Schedule::id)
                .collect::<Vec<_>>()
                .join(",")
        )
    }
    pub fn identity(&self) -> String {
        crate::digest::sha256_hex(self.record().as_bytes())
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Score {
    class: u8,
    // Smaller is better in every field; larger-is-better quantities are stored negated.
    primary: i128,
    secondary: i128,
    tertiary: i128,
    index: usize,
}
fn ceil_div(a: u64, b: u64) -> u64 {
    a.div_ceil(b)
}
fn score(schedule: &Schedule, shape: &MatmulShape, caps: &TargetCaps, index: usize) -> Score {
    let (bm, bn) = schedule.tile();
    let (bm, bn) = (u64::from(bm), u64::from(bn));
    let (m, n, batch) = (
        u64::from(shape.m),
        u64::from(shape.n),
        u64::from(shape.batch),
    );
    let (tiles_m, tiles_n) = (ceil_div(m, bm), ceil_div(n, bn));
    let tiles = tiles_m * tiles_n * batch;
    let padded = tiles_m * bm * tiles_n * bn * batch;
    let useful = m * n * batch;
    let waste = (padded - useful) * 1000 / padded;
    let wanted = u64::from(caps.effective_multiprocessors()) * WORKGROUPS_PER_MULTIPROCESSOR;
    // Second tie-break key: the micro tile (exact) or the distance to the preferred warp count
    // (tensor core); smaller is better after negation/absolute value below.
    let micro = match schedule {
        Schedule::Tiled(t) => -i128::from(t.tm * t.tn),
        Schedule::Mma(m) => {
            i128::from(m.warps_m * m.warps_n).abs_diff(i128::from(PREFERRED_WARPS)) as i128
        }
        Schedule::Baseline8x8 => 0,
    };
    let k_distance = i128::from(schedule.k_block().abs_diff(PREFERRED_K_BLOCK));
    let area = i128::from(bm * bn);
    if waste <= MAX_WASTE_PERMILLE && tiles >= wanted {
        // Fills the device with low waste: the largest tile amortizes the most global traffic.
        Score {
            class: 0,
            primary: -area,
            secondary: micro,
            tertiary: k_distance * 1000 + i128::from(waste),
            index,
        }
    } else if waste <= MAX_WASTE_PERMILLE {
        // Cannot fill the device: the most workgroups.
        Score {
            class: 1,
            primary: -i128::from(tiles),
            secondary: i128::from(waste),
            tertiary: -area,
            index,
        }
    } else {
        Score {
            class: 2,
            primary: i128::from(waste),
            secondary: -i128::from(tiles),
            tertiary: -area,
            index,
        }
    }
}

/// Deterministic, hardware-free schedule choice (K016-AC01). The same `(request, caps)`
/// always yields the same decision; the numeric mode is only ever what the caller asked for.
///
/// * Empty output: there is nothing to launch; the baseline plan is recorded.
/// * Exact mode: the baseline for `K = 0` or launch-bound work (under [`SMALL_WORK_MACS`]
///   multiply-accumulates); otherwise the best-scoring admissible tiled schedule. The K block
///   never exceeds the next power of two of `K`; `cp.async` pipelines are admitted only on
///   targets that provide them and only when at least two K blocks exist.
/// * Mma mode: the best-scoring admissible tensor-core schedule of the requested input type.
///   A target without tensor cores is a refusal (E0517), never an f32 fallback.
pub fn select(request: &Request, caps: &TargetCaps) -> Result<Decision, Diagnostic> {
    let plan = plan_matmul(request.shape)?;
    let shape = request.shape;
    let finish = |schedule: Schedule, reason: &'static str, ranked: Vec<Schedule>| Decision {
        request: *request,
        caps: *caps,
        schedule,
        reason,
        ranked,
    };
    if request.mode.input().is_some() && !caps.mma_m16n8k16 {
        return Err(refuse(format!(
            "numeric mode {} needs m16n8k16 tensor-core instructions, unavailable on {}; the exact f32 mode is not substituted",
            request.mode.as_str(),
            caps.architecture.name()
        )));
    }
    if plan.is_none() {
        // Empty output dispatches nothing whichever schedule is named.
        return Ok(finish(
            if request.mode.is_exact() {
                Schedule::Baseline8x8
            } else {
                space(request.mode, caps)[0]
            },
            "empty-output",
            Vec::new(),
        ));
    }
    let macs =
        u64::from(shape.batch) * u64::from(shape.m) * u64::from(shape.n) * u64::from(shape.k);
    if request.mode.is_exact() {
        if shape.k == 0 {
            return Ok(finish(Schedule::Baseline8x8, "k-zero", Vec::new()));
        }
        if macs < SMALL_WORK_MACS {
            return Ok(finish(Schedule::Baseline8x8, "launch-bound", Vec::new()));
        }
    }
    let k_cap = shape.k.max(1).next_power_of_two();
    let mut candidates: Vec<Schedule> = space(request.mode, caps)
        .into_iter()
        .filter(|s| match s {
            Schedule::Baseline8x8 => false,
            Schedule::Tiled(t) => {
                t.bk <= k_cap.max(8)
                    && (t.copy == CopyKind::Sync || u64::from(shape.k) >= 2 * u64::from(t.bk))
            }
            Schedule::Mma(m) => m.bk <= k_cap.max(16),
        })
        .collect();
    if candidates.is_empty() {
        // Unreachable for the fixed spaces, kept as a real branch: never an empty choice.
        return Ok(finish(
            Schedule::Baseline8x8,
            "no-admissible-candidate",
            Vec::new(),
        ));
    }
    let mut scored: Vec<(Score, Schedule)> = candidates
        .drain(..)
        .enumerate()
        .map(|(index, s)| (score(&s, &shape, caps, index), s))
        .collect();
    scored.sort_by(|a, b| a.0.cmp(&b.0));
    let ranked: Vec<Schedule> = scored.iter().take(RANKED_KEPT).map(|(_, s)| *s).collect();
    let reason = match scored[0].0.class {
        0 => "fills-device-low-waste-largest-tile",
        1 => "cannot-fill-device-most-workgroups",
        _ => "every-candidate-wasteful-least-waste",
    };
    Ok(finish(scored[0].1, reason, ranked))
}

// ------------------------------------------------------------------ mma tolerance contract

/// Tolerance contract of the tensor-core modes. Let `a'`, `b'` be the inputs rounded to the
/// 16-bit type (round to nearest even; a result that rounds to infinity is a fault). For one
/// output, the exact value of the rounded dot product is `p = sum_k a'_k b'_k`. The device
/// accumulates in f32 in an order the hardware defines, with truncating intermediate additions,
/// so the contract is the normwise bound
///
/// `|c - p| <= (K + 1) * 2^-23 * sum_k |a'_k b'_k| + 2^-126`
///
/// (`K` the reduction extent; the last term covers f32 underflow). This is a reduction-order
/// policy of "unspecified order, error bounded by the standard `gamma_K` bound at twice the
/// unit roundoff", and it is **not** a bit-identity promise: results may differ between
/// targets, and the exact mode is the only bit-identical one. `abs_dot` is the double-precision
/// `sum |a'_k b'_k|`.
pub fn mma_tolerance(k: u32, abs_dot: f64) -> f64 {
    (f64::from(k) + 1.0) * f64::powi(2.0, -23) * abs_dot + f64::powi(2.0, -126)
}

/// Round an f32 to the 16-bit input type with round-to-nearest-even, returning the exact value
/// as f64, or `None` when it overflows to infinity (or the input is NaN/infinite) — the
/// device faults on exactly those inputs. Independent of any device or crate rounding helper.
pub fn round_input(input: MmaInput, value: f32) -> Option<f64> {
    if !value.is_finite() {
        return None;
    }
    let (mantissa_bits, max_exp, min_normal_exp): (i32, i32, i32) = match input {
        MmaInput::F16 => (10, 15, -14),
        MmaInput::Bf16 => (7, 127, -126),
    };
    if value == 0.0 {
        return Some(f64::from(value));
    }
    let x = f64::from(value);
    let exp = (x.abs().log2().floor()) as i32;
    // Correct the floor for exact powers of two and float rounding of log2.
    let exp = {
        let mut e = exp;
        while f64::powi(2.0, e) > x.abs() {
            e -= 1;
        }
        while f64::powi(2.0, e + 1) <= x.abs() {
            e += 1;
        }
        e
    };
    let quantum_exp = exp.max(min_normal_exp) - mantissa_bits;
    let quantum = f64::powi(2.0, quantum_exp);
    let scaled = x / quantum;
    let floor = scaled.floor();
    let diff = scaled - floor;
    let rounded = if diff > 0.5 || (diff == 0.5 && floor % 2.0 != 0.0) {
        floor + 1.0
    } else {
        floor
    };
    let result = rounded * quantum;
    // A tiny negative input rounds to -0.0, like the hardware conversion.
    let result = if result == 0.0 {
        0.0f64.copysign(x)
    } else {
        result
    };
    let largest = (2.0 - f64::powi(2.0, -mantissa_bits)) * f64::powi(2.0, max_exp);
    // Overflow threshold of round-to-nearest-even: halfway between the largest finite value and
    // the next (unrepresentable) one.
    let halfway = largest + f64::powi(2.0, max_exp - mantissa_bits - 1);
    if result.abs() > largest && x.abs() >= halfway {
        None
    } else if result.abs() > largest {
        Some(largest.copysign(x))
    } else {
        Some(result)
    }
}
