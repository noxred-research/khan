//! Progressive CPU feature sets for `wasm32-web` (ADR-K019, ADR-K025).
//!
//! Each artifact belongs to one feature set: the scalar `mvp` baseline, an
//! optional `simd128` artifact, or an optional `threads` artifact that imports a
//! shared memory. [`inspect`] decodes the actual module bytes, including every
//! instruction, and reports the optional proposals used. [`verify`] rejects a
//! module that uses anything outside its set, so a baseline can never carry an
//! accidental SIMD, atomics, shared-memory or memory64 construct. The
//! instruction table in `web/wasm-opcodes.json` is shared with the browser
//! loader (`web/wasm-features.mjs`).
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::LazyLock;

const TABLE_JSON: &str = include_str!("../web/wasm-opcodes.json");
const MAX_MODULE_BYTES: usize = 8 * 1024 * 1024;
const MAX_NAME_BYTES: usize = 65536;
/// Custom sections any feature-set artifact may carry; `web/abi/wasm-profile-pins.json` pins the same list per feature set.
pub const CUSTOM_SECTIONS: [&str; 3] = ["khan.abi", "name", "target_features"];

/// One independently packaged and independently probed CPU feature set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum FeatureSet {
    Mvp,
    Simd128,
    Threads,
}

impl FeatureSet {
    pub const ALL: [FeatureSet; 3] = [FeatureSet::Mvp, FeatureSet::Simd128, FeatureSet::Threads];

    pub fn name(self) -> &'static str {
        match self {
            Self::Mvp => "mvp",
            Self::Simd128 => "simd128",
            Self::Threads => "threads",
        }
    }

    /// `memory64` is recognized only to be refused with a stable diagnostic.
    pub fn parse(name: &str) -> Result<Self, String> {
        match name {
            "mvp" => Ok(Self::Mvp),
            "simd128" => Ok(Self::Simd128),
            "threads" => Ok(Self::Threads),
            "memory64" => Err("F004: feature set memory64 is refused: it needs a separate wasm64 data layout and ABI that are not specified; no memory64 artifact exists".into()),
            other => Err(format!("F004: unknown Wasm feature set {other}; expected mvp, simd128 or threads")),
        }
    }

    /// Optional proposals an artifact of this set may use.
    pub fn allowed(self) -> &'static [&'static str] {
        match self {
            Self::Mvp => &[],
            Self::Simd128 => &["simd128"],
            Self::Threads => &["atomics", "bulk-memory", "shared-memory"],
        }
    }

    /// Proposals an artifact of this set must actually use.
    pub fn required(self) -> &'static [&'static str] {
        match self {
            Self::Threads => &["shared-memory"],
            Self::Mvp | Self::Simd128 => &[],
        }
    }

    /// Probes a loader must pass before selecting this set.
    pub fn requires(self) -> &'static [&'static str] {
        match self {
            Self::Mvp => &[],
            Self::Simd128 => &["simd128"],
            Self::Threads => &[
                "atomics",
                "bulk-memory",
                "cross-origin-isolated",
                "shared-memory",
            ],
        }
    }

    /// `target_features` names the linker may record for this set.
    pub fn target_features(self) -> &'static [&'static str] {
        match self {
            Self::Mvp => &[],
            Self::Simd128 => &["simd128"],
            Self::Threads => &["atomics", "bulk-memory", "bulk-memory-opt"],
        }
    }

    /// Extra compiler/linker arguments after the common `-mcpu=mvp` baseline.
    pub fn link_arguments(self) -> &'static [&'static str] {
        match self {
            Self::Mvp => &[],
            Self::Simd128 => &["-msimd128"],
            Self::Threads => &[
                "-matomics",
                "-mbulk-memory",
                "-Wl,--shared-memory",
                "-Wl,--import-memory",
            ],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Imm {
    None,
    BlockType,
    U32,
    U32x2,
    BrTable,
    SelectT,
    MemArg,
    MemArgLane,
    S32,
    S64,
    F32,
    F64,
    Bytes16,
    Byte,
    HeapType,
}

#[derive(Clone, Debug)]
struct Row {
    imm: Imm,
    feature: Option<String>,
}

struct Table {
    valtypes: HashMap<u8, Option<String>>,
    single: HashMap<u32, Row>,
    prefixed: HashMap<u8, HashMap<u32, Row>>,
    probes: BTreeMap<String, Vec<u8>>,
}

fn imm(name: &str) -> Imm {
    match name {
        "none" => Imm::None,
        "blocktype" => Imm::BlockType,
        "u32" => Imm::U32,
        "u32x2" => Imm::U32x2,
        "br_table" => Imm::BrTable,
        "select_t" => Imm::SelectT,
        "memarg" => Imm::MemArg,
        "memarg_lane" => Imm::MemArgLane,
        "s32" => Imm::S32,
        "s64" => Imm::S64,
        "f32" => Imm::F32,
        "f64" => Imm::F64,
        "v128" | "shuffle" => Imm::Bytes16,
        "lane" | "fence" => Imm::Byte,
        "heaptype" => Imm::HeapType,
        other => unreachable!("wasm-opcodes.json: unknown immediate {other}"),
    }
}

fn rows(value: &Value) -> HashMap<u32, Row> {
    let mut map = HashMap::new();
    for row in value.as_array().expect("opcode rows") {
        let (low, high) = match &row["op"] {
            Value::Array(range) => (range[0].as_u64().unwrap(), range[1].as_u64().unwrap()),
            single => (single.as_u64().unwrap(), single.as_u64().unwrap()),
        };
        let parsed = Row {
            imm: imm(row["imm"].as_str().expect("immediate")),
            feature: row["feature"].as_str().map(str::to_owned),
        };
        for op in low..=high {
            assert!(
                map.insert(op as u32, parsed.clone()).is_none(),
                "duplicate opcode row {op}"
            );
        }
    }
    map
}

fn hex_bytes(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).expect("probe hex"))
        .collect()
}

static TABLE: LazyLock<Table> = LazyLock::new(|| {
    let json: Value = serde_json::from_str(TABLE_JSON).expect("wasm-opcodes.json");
    assert_eq!(json["kind"], "khan-wasm-feature-table");
    let valtypes = json["valtypes"]
        .as_object()
        .expect("valtypes")
        .iter()
        .map(|(key, feature)| {
            (
                u8::from_str_radix(key.trim_start_matches("0x"), 16).expect("valtype key"),
                feature.as_str().map(str::to_owned),
            )
        })
        .collect();
    let prefixed = [(0xfc, "fc"), (0xfd, "fd"), (0xfe, "fe")]
        .into_iter()
        .map(|(prefix, key)| (prefix, rows(&json[key])))
        .collect();
    let probes = json["probes"]
        .as_object()
        .expect("probes")
        .iter()
        .map(|(name, hex)| (name.clone(), hex_bytes(hex.as_str().expect("probe hex"))))
        .collect();
    Table {
        valtypes,
        single: rows(&json["single"]),
        prefixed,
        probes,
    }
});

fn table() -> &'static Table {
    &TABLE
}

/// Minimal executable probe modules, keyed by feature name.
pub fn probe_modules() -> &'static BTreeMap<String, Vec<u8>> {
    &table().probes
}

/// A declared or imported linear memory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Memory {
    pub imported: bool,
    pub shared: bool,
    pub memory64: bool,
    pub minimum: u64,
    pub maximum: Option<u64>,
}

/// Facts recovered from the module bytes themselves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inspection {
    /// Sorted names of optional proposals the module actually uses.
    pub features: BTreeSet<String>,
    pub memories: Vec<Memory>,
    pub custom_sections: Vec<String>,
    /// `+name` entries of the `target_features` custom section, if present.
    pub target_features: Vec<String>,
    pub has_start: bool,
    /// Every import as `(module, name, kind)`; kind 0 is a function.
    pub imports: Vec<(String, String, u8)>,
    /// Type-section index of each function import, aligned with `imports` (`None` for other kinds).
    pub import_types: Vec<Option<u32>>,
    /// Every function type as `(parameter value types, result value types)`.
    pub types: Vec<(Vec<u8>, Vec<u8>)>,
    /// Every export as `(name, kind, index)`; kind 0 function, 1 table, 2 memory, 3 global.
    pub exports: Vec<(String, u8, u64)>,
    /// Custom sections as `(name, payload start, payload end)` byte offsets.
    pub custom_ranges: Vec<(String, usize, usize)>,
    /// Constants passed immediately before each `call env.khan_fail`.
    pub fail_codes: BTreeSet<i64>,
    /// `call env.khan_fail` sites whose argument is not an immediately preceding `i32.const`.
    pub unresolved_fail_calls: u32,
}

/// Tracks which function index is `env.khan_fail` and the codes passed to it.
#[derive(Default)]
struct FailTrace {
    fail_index: Option<u64>,
    codes: BTreeSet<i64>,
    unresolved: u32,
}

struct Bytes<'a> {
    bytes: &'a [u8],
    at: usize,
    end: usize,
}

impl<'a> Bytes<'a> {
    fn new(bytes: &'a [u8], at: usize, end: usize) -> Self {
        Self { bytes, at, end }
    }

    fn done(&self) -> bool {
        self.at >= self.end
    }

    fn u8(&mut self) -> Result<u8, String> {
        if self.at >= self.end {
            return Err("F013: truncated Wasm module".into());
        }
        self.at += 1;
        Ok(self.bytes[self.at - 1])
    }

    fn leb(&mut self, max_bytes: u32) -> Result<u64, String> {
        let mut value = 0u64;
        for i in 0..max_bytes {
            let byte = self.u8()?;
            if i < 9 {
                value |= u64::from(byte & 127) << (7 * i);
            }
            if byte & 128 == 0 {
                return Ok(value);
            }
        }
        Err("F013: oversized LEB128 integer in Wasm module".into())
    }

    /// Signed LEB128 of at most `max_bytes` bytes (sign-extended).
    fn sleb(&mut self, max_bytes: u32) -> Result<i64, String> {
        let mut value = 0i64;
        let mut shift = 0u32;
        for _ in 0..max_bytes {
            let byte = self.u8()?;
            value |= i64::from(byte & 127) << shift;
            shift += 7;
            if byte & 128 == 0 {
                if shift < 64 && byte & 64 != 0 {
                    value |= -1i64 << shift;
                }
                return Ok(value);
            }
        }
        Err("F013: oversized LEB128 integer in Wasm module".into())
    }

    fn skip(&mut self, count: usize) -> Result<(), String> {
        if count > self.end - self.at {
            return Err("F013: truncated Wasm module".into());
        }
        self.at += count;
        Ok(())
    }

    fn count(&mut self) -> Result<u64, String> {
        let count = self.leb(5)?;
        if count > (self.end - self.at) as u64 {
            return Err("F013: Wasm item count exceeds section size".into());
        }
        Ok(count)
    }

    fn name(&mut self) -> Result<String, String> {
        let length = self.leb(5)? as usize;
        if length > MAX_NAME_BYTES || length > self.end - self.at {
            return Err("F013: Wasm name budget exhausted".into());
        }
        let text = std::str::from_utf8(&self.bytes[self.at..self.at + length])
            .map_err(|_| "F013: Wasm name is not UTF-8".to_string())?
            .to_owned();
        self.at += length;
        Ok(text)
    }
}

type Found = BTreeSet<String>;

fn value_type(byte: u8, found: &mut Found) -> Result<(), String> {
    match table().valtypes.get(&byte) {
        None => Err(format!("F010: unrecognized Wasm value type 0x{byte:x}")),
        Some(feature) => {
            found.extend(feature.iter().cloned());
            Ok(())
        }
    }
}

// funcref is the one MVP table element type; every other reference type is a proposal.
fn table_element_type(r: &mut Bytes, found: &mut Found) -> Result<(), String> {
    let kind = r.u8()?;
    if kind == 0x70 {
        Ok(())
    } else {
        value_type(kind, found)
    }
}

fn block_type(r: &mut Bytes, found: &mut Found) -> Result<(), String> {
    let first = r.u8()?;
    if first == 0x40 {
        return Ok(());
    }
    if table().valtypes.contains_key(&first) {
        return value_type(first, found);
    }
    // A signed type index: a block with parameters or several results.
    found.insert("multivalue".into());
    let mut byte = first;
    for _ in 0..4 {
        if byte & 128 == 0 {
            break;
        }
        byte = r.u8()?;
    }
    if byte & 128 != 0 {
        return Err("F013: oversized block type".into());
    }
    Ok(())
}

fn mem_arg(r: &mut Bytes, found: &mut Found) -> Result<(), String> {
    let alignment = r.leb(5)?;
    if alignment & 0x40 != 0 {
        found.insert("multi-memory".into());
        r.leb(5)?;
    }
    r.leb(10)?;
    Ok(())
}

fn scan_instructions(
    r: &mut Bytes,
    found: &mut Found,
    constant: bool,
    mut trace: Option<&mut FailTrace>,
) -> Result<(), String> {
    let table = table();
    let mut depth = 0u32;
    let mut last_const: Option<i64> = None;
    loop {
        let op = r.u8()?;
        let prior_const = last_const.take();
        let (row, sub) = if let Some(rows) = table.prefixed.get(&op) {
            let sub = r.leb(5)? as u32;
            (rows.get(&sub), Some(sub))
        } else {
            (table.single.get(&u32::from(op)), None)
        };
        let Some(row) = row else {
            return Err(match sub {
                Some(sub) => format!("F010: unrecognized Wasm opcode 0x{op:x} sub-opcode {sub}"),
                None => format!("F010: unrecognized Wasm opcode 0x{op:x}"),
            });
        };
        found.extend(row.feature.iter().cloned());
        let constant_op = matches!(op, 0x0b | 0x23 | 0x41..=0x44 | 0xd0 | 0xd2)
            || (op == 0xfd && sub == Some(12));
        if constant && !constant_op {
            if !matches!(op, 0x6a | 0x6b | 0x6c | 0x7c | 0x7d | 0x7e) {
                return Err("F011: non-constant instruction in a Wasm initializer".into());
            }
            found.insert("extended-const".into());
        }
        match row.imm {
            Imm::None => {}
            Imm::BlockType => block_type(r, found)?,
            Imm::U32 => {
                let value = r.leb(5)?;
                if op == 0x10
                    && let Some(t) = trace.as_deref_mut()
                    && t.fail_index == Some(value)
                {
                    match prior_const {
                        Some(code) => {
                            t.codes.insert(code);
                        }
                        None => t.unresolved += 1,
                    }
                }
            }
            Imm::U32x2 => {
                r.leb(5)?;
                r.leb(5)?;
            }
            Imm::BrTable => {
                for _ in 0..=r.count()? {
                    r.leb(5)?;
                }
            }
            Imm::SelectT => {
                for _ in 0..r.count()? {
                    let kind = r.u8()?;
                    value_type(kind, found)?;
                }
            }
            Imm::MemArg => mem_arg(r, found)?,
            Imm::MemArgLane => {
                mem_arg(r, found)?;
                r.u8()?;
            }
            Imm::S32 | Imm::HeapType => {
                let value = r.sleb(5)?;
                if op == 0x41 {
                    last_const = Some(value);
                }
            }
            Imm::S64 => {
                r.leb(10)?;
            }
            Imm::F32 => r.skip(4)?,
            Imm::F64 => r.skip(8)?,
            Imm::Bytes16 => r.skip(16)?,
            Imm::Byte => {
                r.u8()?;
            }
        }
        match op {
            0x0b | 0x18 => {
                if depth == 0 {
                    return Ok(());
                }
                depth -= 1;
            }
            0x02..=0x04 | 0x06 => depth += 1,
            _ => {}
        }
    }
}

fn limits(r: &mut Bytes, found: &mut Found, table_limits: bool) -> Result<Memory, String> {
    let flags = r.leb(5)?;
    if flags > 7 || (table_limits && flags & 2 != 0) {
        return Err(format!("F012: unsupported Wasm limits flags {flags}"));
    }
    let shared = flags & 2 != 0;
    let memory64 = flags & 4 != 0;
    if shared {
        found.insert("shared-memory".into());
    }
    if memory64 {
        found.insert("memory64".into());
    }
    let minimum = r.leb(10)?;
    let maximum = if flags & 1 != 0 {
        Some(r.leb(10)?)
    } else {
        None
    };
    Ok(Memory {
        imported: false,
        shared,
        memory64,
        minimum,
        maximum,
    })
}

/// Decode a module's declarations and every instruction, reporting the optional
/// proposals it actually uses. This is a feature detector, not a validator;
/// malformed input and any opcode, type or section outside the table is an error.
pub fn inspect(input: &[u8]) -> Result<Inspection, String> {
    if input.len() < 8 || input.len() > MAX_MODULE_BYTES {
        return Err("F013: invalid Wasm byte budget".into());
    }
    if input[..8] != [0, 0x61, 0x73, 0x6d, 1, 0, 0, 0] {
        return Err("F013: invalid Wasm header".into());
    }
    let mut found = Found::new();
    let mut memories = Vec::new();
    let mut custom_sections = Vec::new();
    let mut target_features = Vec::new();
    let mut globals: Vec<u8> = Vec::new();
    let mut has_start = false;
    let mut imports = Vec::new();
    let mut import_types: Vec<Option<u32>> = Vec::new();
    let mut types: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    let mut exports: Vec<(String, u8, u64)> = Vec::new();
    let mut custom_ranges: Vec<(String, usize, usize)> = Vec::new();
    let mut trace = FailTrace::default();
    let mut function_imports = 0u64;
    let mut module = Bytes::new(input, 8, input.len());
    while !module.done() {
        let id = module.u8()?;
        let size = module.leb(5)? as usize;
        if size > module.end - module.at {
            return Err("F013: truncated Wasm section".into());
        }
        let mut r = Bytes::new(input, module.at, module.at + size);
        module.at += size;
        match id {
            0 => {
                let name = r.name()?;
                if name == "target_features" {
                    for _ in 0..r.count()? {
                        let prefix = char::from(r.u8()?);
                        target_features.push(format!("{prefix}{}", r.name()?));
                    }
                }
                custom_ranges.push((name.clone(), r.at, r.end));
                custom_sections.push(name);
                r.at = r.end;
            }
            1 => {
                for _ in 0..r.count()? {
                    if r.u8()? != 0x60 {
                        return Err("F010: unrecognized Wasm type form".into());
                    }
                    let mut sides: [Vec<u8>; 2] = [Vec::new(), Vec::new()];
                    for (part, side) in sides.iter_mut().enumerate() {
                        let arity = r.count()?;
                        if part == 1 && arity > 1 {
                            found.insert("multivalue".into());
                        }
                        for _ in 0..arity {
                            let kind = r.u8()?;
                            value_type(kind, &mut found)?;
                            side.push(kind);
                        }
                    }
                    let [params, results] = sides;
                    types.push((params, results));
                }
            }
            2 => {
                for _ in 0..r.count()? {
                    let import_module = r.name()?;
                    let import_name = r.name()?;
                    let import_kind = r.u8()?;
                    let function_type = if import_kind == 0 {
                        Some(r.leb(5)? as u32)
                    } else {
                        None
                    };
                    if import_kind == 0 {
                        if import_module == "env" && import_name == "khan_fail" {
                            trace.fail_index = Some(function_imports);
                        }
                        function_imports += 1;
                    }
                    import_types.push(function_type);
                    imports.push((import_module, import_name, import_kind));
                    match import_kind {
                        0 => {}
                        1 => {
                            table_element_type(&mut r, &mut found)?;
                            limits(&mut r, &mut found, true)?;
                        }
                        2 => {
                            let mut memory = limits(&mut r, &mut found, false)?;
                            memory.imported = true;
                            memories.push(memory);
                        }
                        3 => {
                            let kind = r.u8()?;
                            value_type(kind, &mut found)?;
                            let mutable = r.u8()?;
                            if mutable > 1 {
                                return Err("F012: invalid global mutability".into());
                            }
                            if mutable == 1 {
                                found.insert("mutable-globals".into());
                            }
                            globals.push(mutable);
                        }
                        4 => {
                            found.insert("exception-handling".into());
                            r.u8()?;
                            r.leb(5)?;
                        }
                        kind => {
                            return Err(format!("F010: unrecognized Wasm import kind {kind}"));
                        }
                    }
                }
            }
            3 => {
                for _ in 0..r.count()? {
                    r.leb(5)?;
                }
            }
            4 => {
                let count = r.count()?;
                if count > 1 {
                    found.insert("reference-types".into());
                }
                for _ in 0..count {
                    table_element_type(&mut r, &mut found)?;
                    limits(&mut r, &mut found, true)?;
                }
            }
            5 => {
                let count = r.count()?;
                if count > 1 {
                    found.insert("multi-memory".into());
                }
                for _ in 0..count {
                    memories.push(limits(&mut r, &mut found, false)?);
                }
            }
            6 => {
                for _ in 0..r.count()? {
                    let kind = r.u8()?;
                    value_type(kind, &mut found)?;
                    globals.push(r.u8()?);
                    scan_instructions(&mut r, &mut found, true, None)?;
                }
            }
            7 => {
                for _ in 0..r.count()? {
                    let export_name = r.name()?;
                    let kind = r.u8()?;
                    let index = r.leb(5)? as usize;
                    exports.push((export_name, kind, index as u64));
                    if kind == 3 && globals.get(index) == Some(&1) {
                        found.insert("mutable-globals".into());
                    }
                    if kind == 4 {
                        found.insert("exception-handling".into());
                    }
                }
            }
            8 => {
                r.leb(5)?;
                has_start = true;
            }
            9 => {
                for _ in 0..r.count()? {
                    let flags = r.leb(5)?;
                    if flags > 7 {
                        return Err(format!("F012: unsupported element segment flags {flags}"));
                    }
                    if flags & 3 != 0 {
                        found.insert("bulk-memory".into());
                    }
                    if flags & 4 != 0 {
                        found.insert("reference-types".into());
                    }
                    if flags & 2 != 0 && flags & 1 == 0 {
                        r.leb(5)?; // explicit table index
                    }
                    if flags & 1 == 0 {
                        scan_instructions(&mut r, &mut found, true, None)?; // active offset
                    }
                    if flags & 3 != 0 {
                        // element kind (funcref) or reference type
                        let kind = r.u8()?;
                        if flags & 4 != 0 {
                            value_type(kind, &mut found)?;
                        } else if kind != 0 {
                            return Err("F010: unrecognized element kind".into());
                        }
                    }
                    for _ in 0..r.count()? {
                        if flags & 4 != 0 {
                            scan_instructions(&mut r, &mut found, true, None)?;
                        } else {
                            r.leb(5)?;
                        }
                    }
                }
            }
            10 => {
                for _ in 0..r.count()? {
                    let length = r.leb(5)? as usize;
                    if length > r.end - r.at {
                        return Err("F013: truncated Wasm function body".into());
                    }
                    let mut body = Bytes::new(input, r.at, r.at + length);
                    r.at += length;
                    let mut locals = 0u64;
                    for _ in 0..body.count()? {
                        locals += body.leb(5)?;
                        if locals > 50000 {
                            return Err("F013: Wasm local budget exhausted".into());
                        }
                        let kind = body.u8()?;
                        value_type(kind, &mut found)?;
                    }
                    scan_instructions(&mut body, &mut found, false, Some(&mut trace))?;
                    if !body.done() {
                        return Err("F013: trailing Wasm function body bytes".into());
                    }
                }
            }
            11 => {
                for _ in 0..r.count()? {
                    let flags = r.leb(5)?;
                    if flags > 2 {
                        return Err(format!("F012: unsupported data segment flags {flags}"));
                    }
                    if flags == 1 {
                        found.insert("bulk-memory".into());
                    }
                    if flags == 2 {
                        found.insert("multi-memory".into());
                        r.leb(5)?;
                    }
                    if flags != 1 {
                        scan_instructions(&mut r, &mut found, true, None)?;
                    }
                    let length = r.leb(5)? as usize;
                    r.skip(length)?;
                }
            }
            12 => {
                r.leb(5)?;
                found.insert("bulk-memory".into());
            }
            13 => {
                found.insert("exception-handling".into());
                r.at = r.end;
            }
            other => return Err(format!("F010: unrecognized Wasm section {other}")),
        }
        if !r.done() {
            return Err("F013: trailing Wasm section bytes".into());
        }
    }
    Ok(Inspection {
        features: found,
        memories,
        custom_sections,
        target_features,
        has_start,
        imports,
        import_types,
        types,
        exports,
        custom_ranges,
        fail_codes: trace.codes,
        unresolved_fail_calls: trace.unresolved,
    })
}

/// Reject a module that uses more, or less, than its feature set permits.
pub fn verify(inspection: &Inspection, set: FeatureSet) -> Result<(), String> {
    let name = set.name();
    let extra: Vec<&str> = inspection
        .features
        .iter()
        .map(String::as_str)
        .filter(|feature| !set.allowed().contains(feature))
        .collect();
    if !extra.is_empty() {
        return Err(format!(
            "F001: {name} module uses optional features outside its feature set: {}",
            extra.join(", ")
        ));
    }
    let missing: Vec<&str> = set
        .required()
        .iter()
        .copied()
        .filter(|feature| !inspection.features.contains(*feature))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "F001: {name} module lacks required features: {}",
            missing.join(", ")
        ));
    }
    if inspection.has_start {
        return Err("F005: feature-set modules may not contain start sections".into());
    }
    let unlisted: Vec<&str> = inspection
        .custom_sections
        .iter()
        .map(String::as_str)
        .filter(|section| !CUSTOM_SECTIONS.contains(section))
        .collect();
    if !unlisted.is_empty() {
        return Err(format!(
            "F002: custom sections outside the allowlist: {}",
            unlisted.join(", ")
        ));
    }
    if set == FeatureSet::Mvp
        && inspection
            .custom_sections
            .iter()
            .any(|s| s == "target_features")
    {
        return Err("F002: the mvp baseline carries no target_features section".into());
    }
    let claimed: Vec<&str> = inspection
        .target_features
        .iter()
        .map(String::as_str)
        .filter(|entry| {
            !entry
                .strip_prefix('+')
                .is_some_and(|feature| set.target_features().contains(&feature))
        })
        .collect();
    if !claimed.is_empty() {
        return Err(format!(
            "F002: target_features outside {name}: {}",
            claimed.join(", ")
        ));
    }
    Ok(())
}

/// Inspect and verify in one step, returning the observed feature names.
pub fn verify_module(bytes: &[u8], set: FeatureSet) -> Result<Inspection, String> {
    let inspection = inspect(bytes)?;
    verify(&inspection, set)?;
    Ok(inspection)
}

const PINS_JSON: &str = include_str!("../web/abi/wasm-profile-pins.json");
const ERROR_TABLE_JSON: &str = include_str!("../web/bindings/error-table.json");

static PINS: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(PINS_JSON).expect("wasm-profile-pins.json"));

/// Error codes the ABI may raise through `env.khan_fail` (every non-`binding` row of the shared error table).
static ABI_ERROR_CODES: LazyLock<BTreeSet<i64>> = LazyLock::new(|| {
    let table: Value = serde_json::from_str(ERROR_TABLE_JSON).expect("error-table.json");
    table["errors"]
        .as_array()
        .expect("errors")
        .iter()
        .filter(|row| row["origin"] != "binding")
        .filter_map(|row| row["code"].as_i64())
        .collect()
});

/// Text of `web/bindings/error-table.json` as embedded in this build, for the pin consistency check.
pub fn error_table_json() -> &'static str {
    ERROR_TABLE_JSON
}

/// The pinned per-profile release contract (`web/abi/wasm-profile-pins.json`).
pub fn profile_pins() -> &'static Value {
    &PINS
}

/// Options of [`release_scan`].
#[derive(Clone, Debug, Default)]
pub struct ScanOptions {
    /// Build-time gate: also require the pinned memory and fixed exports to be present.
    pub release: bool,
    /// Exact build-host strings (source directory, output directory, home) that must not occur anywhere in the module.
    pub host_paths: Vec<String>,
}

/// What a passing [`release_scan`] observed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanReport {
    pub profile: String,
    pub feature_set: String,
    pub exports: Vec<String>,
    pub custom_sections: Vec<String>,
    pub fail_codes: BTreeSet<i64>,
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

fn remove_occurrences(haystack: &[u8], needle: &[u8]) -> Vec<u8> {
    if needle.is_empty() {
        return haystack.to_vec();
    }
    let mut out = Vec::with_capacity(haystack.len());
    let mut at = 0;
    while at < haystack.len() {
        if haystack[at..].starts_with(needle) {
            at += needle.len();
        } else {
            out.push(haystack[at]);
            at += 1;
        }
    }
    out
}

fn value_name(byte: u8) -> &'static str {
    match byte {
        0x7f => "i32",
        0x7e => "i64",
        0x7d => "f32",
        0x7c => "f64",
        _ => "other",
    }
}

fn kind_name(kind: u8) -> &'static str {
    ["function", "table", "memory", "global", "tag"]
        .get(usize::from(kind))
        .copied()
        .unwrap_or("other")
}

fn strings(value: &Value) -> Vec<&str> {
    value
        .as_array()
        .map(|items| items.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// Consolidated release-artifact scan against the pinned contract of the manifest's profile
/// (`web/abi/wasm-profile-pins.json`). It is the Rust twin of `scanReleaseArtifact` in `web/wasm-binary.mjs` and returns the
/// same `F020`..`F026` codes: F020 export list or profile, F021 private debug/linking section, F022 absolute host path,
/// F023 memory, F024 import, F025 custom-section allowlist, F026 start section. `F027` rejects a `khan_fail` code that is
/// not an `abi` row of the error table, or one the scanner cannot read as an immediate constant. The feature-set
/// instruction scan ([`verify`]) runs last.
pub fn release_scan(
    bytes: &[u8],
    manifest: &Value,
    options: &ScanOptions,
) -> Result<ScanReport, String> {
    let pins = &*PINS;
    let rules = &pins["release_scan"];
    let abi = manifest["abi_version"].as_str().unwrap_or("");
    let feature = manifest["feature_set"].as_str().unwrap_or("");
    let profile = &pins["profiles"][abi];
    if profile.is_null() || profile["manifest"]["schema_version"] != manifest["schema_version"] {
        return Err(format!(
            "F020: no pinned release profile for schema {} ABI {abi}",
            manifest["schema_version"]
        ));
    }
    let pin = &profile["feature_sets"][feature];
    if pin.is_null() {
        return Err(format!(
            "F020: profile {abi} has no pinned {feature} feature set"
        ));
    }
    let inspection = inspect(bytes)?;
    let shared_profile = profile["kind"] == "shared";
    let mut allowed_custom: Vec<&str> = if shared_profile {
        strings(&profile["custom_sections"])
    } else {
        let mut list = strings(&rules["custom_sections"]["all"]);
        list.extend(strings(&rules["custom_sections"][feature]));
        list
    };
    allowed_custom.dedup();
    let host_prefixes = strings(&rules["host_path_prefixes"]);
    let debug_names = strings(&rules["debug_section_names"]);
    let debug_prefixes = strings(&rules["debug_section_prefixes"]);
    for (name, start, end) in &inspection.custom_ranges {
        if debug_names.contains(&name.as_str())
            || debug_prefixes.iter().any(|p| name.starts_with(p))
        {
            return Err(format!(
                "F021: private debug/linking section {name} in a release artifact"
            ));
        }
        // The original source names of a shared package are bound by its contract; they are not scanned as build-host paths.
        let mut masked = bytes[*start..*end].to_vec();
        if shared_profile && name == "khan.abi" {
            for source in manifest["sources"].as_array().into_iter().flatten() {
                if let Some(text) = source["name"].as_str() {
                    masked = remove_occurrences(&masked, text.as_bytes());
                }
            }
        }
        let payload = masked.as_slice();
        if let Some(found) = host_prefixes
            .iter()
            .find(|p| contains_bytes(payload, p.as_bytes()))
        {
            return Err(format!(
                "F022: absolute host path {found:?} in custom section {name}"
            ));
        }
        if !allowed_custom.contains(&name.as_str()) {
            return Err(format!("F025: custom section {name} outside the allowlist"));
        }
    }
    let names = inspection
        .imports
        .iter()
        .flat_map(|(module, name, _)| [module.as_str(), name.as_str()])
        .chain(inspection.exports.iter().map(|(name, _, _)| name.as_str()));
    for item in names {
        if let Some(found) = host_prefixes.iter().find(|p| item.contains(**p)) {
            return Err(format!(
                "F022: absolute host path {found:?} in an import/export name"
            ));
        }
    }
    for path in &options.host_paths {
        if path.is_empty() {
            return Err("F022: host path must be a non-empty string".into());
        }
        if contains_bytes(bytes, path.as_bytes()) {
            return Err(format!(
                "F022: build-host path {path:?} occurs in the artifact"
            ));
        }
    }
    if inspection.has_start && profile["start_section"] != "tls-initializer" {
        return Err("F026: release artifacts may not contain a start section".into());
    }
    if shared_profile && manifest["memory"] != profile["memory_contract"] {
        return Err("F023: shared manifest memory contract differs from its pin".into());
    }
    let page = pins["page_bytes"].as_u64().unwrap_or(65536);
    let profile_ceiling = profile["memory_ceiling_bytes"].as_u64().unwrap_or(0);
    let ceiling = if shared_profile {
        manifest["memory"]["maximum_pages"].as_u64().unwrap_or(0) * page
    } else {
        manifest["max_memory_bytes"].as_u64().unwrap_or(0)
    };
    if ceiling == 0 || ceiling % page != 0 || ceiling > profile_ceiling {
        return Err(format!(
            "F023: manifest memory ceiling {ceiling} is not a page multiple within the profile ceiling {profile_ceiling}"
        ));
    }
    let threads = pin["memory"] == "imported-shared";
    if inspection.memories.len() > 1 {
        return Err("F023: more than one linear memory".into());
    }
    if options.release && inspection.memories.len() != 1 {
        return Err("F023: a release artifact declares exactly one linear memory".into());
    }
    for memory in &inspection.memories {
        if memory.memory64 {
            return Err("F023: memory64 is not part of any pinned profile".into());
        }
        if memory.imported != threads || memory.shared != threads {
            return Err(format!(
                "F023: {feature} artifacts {} memory",
                if threads {
                    "import a shared"
                } else {
                    "declare a private"
                }
            ));
        }
        match memory.maximum {
            Some(maximum) if maximum * page == ceiling => {}
            other => {
                return Err(format!(
                    "F023: declared memory maximum {} differs from the pinned ceiling {ceiling}",
                    other.map_or("absent".to_owned(), |m| (m * page).to_string())
                ));
            }
        }
        if memory.minimum > memory.maximum.unwrap_or(0) {
            return Err("F023: memory minimum exceeds maximum".into());
        }
        if shared_profile && Some(memory.minimum) != manifest["memory"]["initial_pages"].as_u64() {
            return Err("F023: memory minimum differs from the shared manifest".into());
        }
    }
    let pinned_imports = &profile["imports"];
    for (index, (module, name, kind)) in inspection.imports.iter().enumerate() {
        if *kind == 2 {
            if module == "env" && name == "memory" && threads {
                continue;
            }
            return Err(format!("F024: unauthorized memory import {module}.{name}"));
        }
        if module != "env" || *kind != 0 {
            return Err(format!(
                "F024: unauthorized {} import {module}.{name}",
                kind_name(*kind)
            ));
        }
        let expected = &pinned_imports[name.as_str()];
        if expected.is_null() {
            return Err(format!(
                "F024: import env.{name} is outside the pinned {abi} import set"
            ));
        }
        let signature = inspection.import_types[index]
            .and_then(|t| inspection.types.get(t as usize))
            .map(|(params, results)| {
                (
                    params.iter().map(|&b| value_name(b)).collect::<Vec<_>>(),
                    results.iter().map(|&b| value_name(b)).collect::<Vec<_>>(),
                )
            });
        let pinned = (strings(&expected["params"]), strings(&expected["results"]));
        if signature.as_ref() != Some(&pinned) {
            return Err(format!(
                "F024: import env.{name} has a signature that differs from its pin"
            ));
        }
    }
    let declared: BTreeMap<&str, &str> = manifest["functions"]
        .as_object()
        .map(|functions| {
            functions
                .iter()
                .filter_map(|(name, f)| Some((f["export"].as_str()?, name.as_str())))
                .collect()
        })
        .unwrap_or_default();
    let pinned_exports: Vec<(&str, &str)> = pin["exports"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|x| Some((x["name"].as_str()?, x["kind"].as_str()?)))
                .collect()
        })
        .unwrap_or_default();
    let mut seen = BTreeSet::new();
    for (name, kind, _) in &inspection.exports {
        let kind = kind_name(*kind);
        if !seen.insert(name.as_str()) {
            return Err(format!("F020: duplicate export {name}"));
        }
        if declared.contains_key(name.as_str()) {
            if kind != "function" {
                return Err(format!("F020: declared export {name} is a {kind}"));
            }
            continue;
        }
        if !pinned_exports.contains(&(name.as_str(), kind)) {
            return Err(format!(
                "F020: export {kind} {name} is outside the pinned {abi}/{feature} export list"
            ));
        }
    }
    for (export, name) in &declared {
        if !seen.contains(export) {
            return Err(format!(
                "F020: declared function {name} ({export}) is not exported"
            ));
        }
    }
    if options.release || shared_profile {
        for required in pin["required_exports"].as_array().into_iter().flatten() {
            let (name, kind) = (
                required["name"].as_str().unwrap_or(""),
                required["kind"].as_str().unwrap_or(""),
            );
            if !inspection
                .exports
                .iter()
                .any(|(n, k, _)| n == name && kind_name(*k) == kind)
            {
                return Err(format!("F020: pinned export {kind} {name} is missing"));
            }
        }
    }
    if inspection.unresolved_fail_calls > 0 {
        return Err(format!(
            "F027: {} call(s) to env.khan_fail pass no immediate constant code",
            inspection.unresolved_fail_calls
        ));
    }
    if let Some(code) = inspection
        .fail_codes
        .iter()
        .find(|code| !ABI_ERROR_CODES.contains(code))
    {
        return Err(format!(
            "F027: khan_fail code {code} is not a Wasm-side row of the error table"
        ));
    }
    if !shared_profile {
        verify(&inspection, FeatureSet::parse(feature)?)?;
    }
    Ok(ScanReport {
        profile: abi.to_owned(),
        feature_set: feature.to_owned(),
        exports: inspection
            .exports
            .iter()
            .map(|(n, _, _)| n.clone())
            .collect(),
        custom_sections: inspection.custom_sections.clone(),
        fail_codes: inspection.fail_codes.clone(),
    })
}
