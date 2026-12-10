use super::*;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub(super) struct Layout {
    pub size: u64,
    pub align: u64,
    pub fields: Vec<u64>,
    pub arms: Vec<Vec<(usize, u64)>>,
    pub arm_offset: u64,
}
pub(super) struct Plan {
    pub context: crate::type_context::TypeContext,
    pub types: Vec<Type>,
    pub definitions: Vec<D>,
    pub layouts: Vec<Layout>,
    pub triple: String,
    pub data_layout: String,
    pub pointer_bits: u32,
    pub little: bool,
    pub groups: Vec<[u32; 6]>,
    pub row_groups: Vec<u32>,
    pub kinds: Vec<u32>,
    pub identity: Vec<u8>,
    pub wasm_target: Option<wasm::SharedWasmTarget>,
    pub abi_layout: Vec<u64>,
}
impl Plan {
    pub fn row(&self, ty: Type) -> usize {
        match ty {
            Type::Defined(i) => i,
            _ => self
                .types
                .iter()
                .position(|t| *t == ty)
                .expect("verified primitive row"),
        }
    }
    pub fn layout(&self, ty: Type) -> &Layout {
        &self.layouts[self.row(ty)]
    }
    pub fn definition(&self, ty: Type) -> &D {
        &self.definitions[self.row(ty)]
    }
    pub fn path(&self, ty: Type, path: &[usize]) -> Result<(Type, u64), Diagnostic> {
        let mut ty = ty;
        let mut offset = 0u64;
        for field in path {
            let row = self.row(ty);
            let D::Record { fields, .. } = &self.definitions[row] else {
                return Err(error("non-record projection"));
            };
            let field_type = fields
                .get(*field)
                .ok_or_else(|| error("invalid field projection"))?
                .ty;
            offset = offset
                .checked_add(self.layouts[row].fields[*field])
                .ok_or_else(|| error("field offset overflow"))?;
            ty = self.types[field_type];
        }
        Ok((ty, offset))
    }
    pub fn build(program: &VerifiedProgram) -> Result<Self, Diagnostic> {
        Self::build_target(program, None)
    }
    pub fn abi(&self, name: &str) -> u64 {
        self.abi_layout[ABI_CONSTANTS
            .iter()
            .position(|constant| *constant == name)
            .expect("known counted ABI probe constant")]
    }
    pub fn checked_namespace(&self) -> &'static str {
        if self.wasm_target.is_some() {
            "khan_wasm_checked_"
        } else {
            "khan_jit_"
        }
    }
    pub fn build_target(
        program: &VerifiedProgram,
        wasm_target: Option<wasm::SharedWasmTarget>,
    ) -> Result<Self, Diagnostic> {
        super::super::reject_cpu_verified(program)?;
        let context = program.type_context().clone();
        let types = (0..context.len())
            .map(|i| {
                context
                    .ground_type(i)
                    .map_err(|e| error(format!("shared type: {e:?}")))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let definitions = context.raw_table().types;
        if definitions.len() > 4096 {
            return Err(error("shared layout row budget exhausted"));
        }
        if wasm_target == Some(wasm::SharedWasmTarget::Local)
            && definitions
                .iter()
                .any(|d| matches!(shared_parts(d), Some((2, _, _))))
        {
            return Err(error(
                "Local Wasm target rejects every Atomic descriptor, including unused rows",
            ));
        }
        let mut groups = Vec::new();
        let mut row_groups = vec![u32::MAX; definitions.len()];
        let mut kinds = vec![0; definitions.len()];
        for (row, definition) in definitions.iter().enumerate() {
            let Some((family, payload, kind)) = shared_parts(definition) else {
                continue;
            };
            let group = if let Some(i) = groups
                .iter()
                .position(|g: &[u32; 6]| g[0] == payload as u32 && g[5] == family)
            {
                i
            } else {
                groups.push([
                    payload as u32,
                    u32::MAX,
                    u32::MAX,
                    u32::MAX,
                    u32::MAX,
                    family,
                ]);
                groups.len() - 1
            };
            groups[group][kind as usize] = row as u32;
            row_groups[row] = group as u32;
            kinds[row] = kind;
        }
        let mut c = String::from(
            "typedef unsigned int U32; typedef unsigned long long U64; typedef unsigned char U8;\nstruct __attribute__((aligned(8))) H { U32 slot,row; U64 generation; U32 issuer; U8 family,strength,reserved[2]; };\n",
        );
        c.push_str(ABI_PROBE);
        for i in 0..types.len() {
            c.push_str(&format!("typedef struct T{i} T{i};\n"));
        }
        let mut done = vec![false; types.len()];
        for _ in 0..types.len() + 1 {
            let mut progress = false;
            for (row, d) in definitions.iter().enumerate() {
                if done[row] {
                    continue;
                }
                let children = physical_children(d, &groups, &row_groups, row);
                if children.iter().any(|child| *child >= types.len()) {
                    return Err(error("missing source outcome companion"));
                }
                if children.iter().any(|child| !done[*child]) {
                    continue;
                }
                let body = match d {
                    D::Primitive(Type::I64) => "long long value;".to_owned(),
                    D::Primitive(Type::I32) => "int value;".to_owned(),
                    D::Primitive(Type::BufferI64) => "U64 value;".to_owned(),
                    D::Primitive(Type::Bool) => "U8 value;".to_owned(),
                    D::Primitive(Type::F32) => "float value;".to_owned(),
                    D::Primitive(Type::F64) => "double value;".to_owned(),
                    D::OwnedText | D::OwnedBytes => "U64 value;".to_owned(),
                    D::Record { fields, .. } => fields
                        .iter()
                        .enumerate()
                        .map(|(n, f)| format!("T{} f{n};", f.ty))
                        .collect(),
                    D::TaggedUnion { variants, .. } => {
                        let arms = variants
                            .iter()
                            .enumerate()
                            .map(|(a, v)| {
                                format!(
                                    "struct {{ {} }} a{a};",
                                    v.fields
                                        .iter()
                                        .enumerate()
                                        .map(|(n, f)| format!("T{} f{n};", f.ty))
                                        .collect::<String>()
                                )
                            })
                            .collect::<String>();
                        format!("U32 tag; union {{ {arms} }} payload;")
                    }
                    D::LocalShared { .. }
                    | D::LocalWeak { .. }
                    | D::AtomicShared { .. }
                    | D::AtomicWeak { .. } => "struct H value;".into(),
                    D::LocalUpgrade { .. }
                    | D::AtomicUpgrade { .. }
                    | D::LocalUnwrap { .. }
                    | D::AtomicUnwrap { .. } => {
                        let group = groups[row_groups[row] as usize];
                        let a = if kinds[row] == 3 { group[1] } else { group[0] };
                        if a == u32::MAX || (kinds[row] == 4 && group[1] == u32::MAX) {
                            return Err(error("missing source outcome companion"));
                        }
                        let b = if kinds[row] == 4 {
                            format!("T{} a1;", group[1])
                        } else {
                            "struct {} a1;".into()
                        };
                        format!("U32 tag; union {{ T{a} a0; {b} }} payload;")
                    }
                    _ => {
                        return Err(error("unsupported shared payload closure"));
                    }
                };
                c.push_str(&format!("struct T{row} {{ {body} }};\n"));
                done[row] = true;
                progress = true;
            }
            if done.iter().all(|v| *v) {
                break;
            }
            if !progress {
                return Err(error("by-value layout cycle or missing companion"));
            }
        }
        c.push_str("const U64 khan_pointer_bits=sizeof(void*)*8; const U64 khan_little=__BYTE_ORDER__==__ORDER_LITTLE_ENDIAN__; const U64 khan_atomic=__GCC_ATOMIC_POINTER_LOCK_FREE; const U64 khan_count_align=__alignof__(__UINTPTR_TYPE__);\n");
        for field in [
            "slot",
            "row",
            "generation",
            "issuer",
            "family",
            "strength",
            "reserved",
        ] {
            c.push_str(&format!(
                "const U64 khan_h_{field}=__builtin_offsetof(struct H,{field});\n"
            ));
        }
        for (row, d) in definitions.iter().enumerate() {
            c.push_str(&format!(
                "const U64 khan_s{row}=sizeof(T{row}); const U64 khan_a{row}=__alignof__(T{row});\n"
            ));
            if let D::Record { fields, .. } = d {
                for n in 0..fields.len() {
                    c.push_str(&format!(
                        "const U64 khan_f{row}_{n}=__builtin_offsetof(T{row},f{n});\n"
                    ));
                }
            }
            if matches!(d, D::TaggedUnion { .. }) || kinds[row] >= 3 {
                c.push_str(&format!(
                    "const U64 khan_u{row}=__builtin_offsetof(T{row},payload);\n"
                ));
            }
            if let D::TaggedUnion { variants, .. } = d {
                for (a, v) in variants.iter().enumerate() {
                    for n in 0..v.fields.len() {
                        c.push_str(&format!("const U64 khan_v{row}_{a}_{n}=__builtin_offsetof(T{row},payload.a{a}.f{n});\n"));
                    }
                }
            }
        }
        if c.len() > 4 * 1024 * 1024 {
            return Err(error("shared layout probe budget exhausted"));
        }
        let output = match wasm_target {
            Some(target) => query_wasm(&c, target)?,
            None => query(&c)?,
        };
        let directive = |name: &str| -> Result<String, Diagnostic> {
            output
                .lines()
                .find_map(|l| l.strip_prefix(name))
                .and_then(|s| s.trim().strip_prefix('"'))
                .and_then(|s| s.strip_suffix('"'))
                .map(str::to_owned)
                .ok_or_else(|| error("target query omitted LLVM target directive"))
        };
        let triple = directive("target triple = ")?;
        let data_layout = directive("target datalayout = ")?;
        let number = |name: String| -> Result<u64, Diagnostic> {
            let prefix = format!("@khan_{name} =");
            let line = output
                .lines()
                .find(|l| l.starts_with(&prefix))
                .ok_or_else(|| error(format!("target query omitted {name}")))?;
            let value = line
                .split("constant i64 ")
                .nth(1)
                .and_then(|v| v.split(|c: char| !c.is_ascii_digit()).next())
                .and_then(|v| v.parse().ok())
                .ok_or_else(|| error("invalid target layout constant"))?;
            Ok(value)
        };
        let pointer_bits = number("pointer_bits".into())? as u32;
        if !matches!(pointer_bits, 32 | 64) || !data_layout.starts_with('e') {
            return Err(error("unsupported shared target pointer width or endian"));
        }
        let little = number("little".into())? != 0;
        let count_align = number("count_align".into())?;
        let admitted = match wasm_target {
            None => number("atomic".into())? != 0 && count_align == 8 && pointer_bits == 64,
            Some(target) => {
                pointer_bits == 32
                    && count_align == 4
                    && little
                    && triple == "wasm32-unknown-unknown"
                    && (target == wasm::SharedWasmTarget::Local || number("atomic".into())? == 2)
            }
        };
        if !admitted {
            return Err(error(
                "target lacks admitted pointer-width atomic/count layout",
            ));
        }
        let abi_layout = ABI_CONSTANTS
            .iter()
            .map(|name| number((*name).into()))
            .collect::<Result<Vec<_>, _>>()?;
        if number("abi_handle_size".into())? != 24
            || number("abi_handle_align".into())? != 8
            || number("abi_action_size".into())? != 48
            || number("abi_action_align".into())? != 8
            || number("abi_callback_size".into())? * 8 != u64::from(pointer_bits)
        {
            return Err(error(
                "target callback/header layout disagrees with counted ABI",
            ));
        }
        for (field, offset) in [
            ("slot", 0),
            ("row", 4),
            ("generation", 8),
            ("issuer", 16),
            ("family", 20),
            ("strength", 21),
            ("reserved", 22),
        ] {
            if number(format!("h_{field}"))? != offset {
                return Err(error("target shared handle field layout disagrees"));
            }
        }
        let mut layouts = Vec::new();
        for (row, d) in definitions.iter().enumerate() {
            let size = number(format!("s{row}"))?;
            let align = number(format!("a{row}"))?;
            if !align.is_power_of_two() || size > 64 * 1024 * 1024 {
                return Err(error("unsupported target row layout"));
            }
            let fields = if let D::Record { fields, .. } = d {
                (0..fields.len())
                    .map(|n| number(format!("f{row}_{n}")))
                    .collect::<Result<Vec<_>, _>>()?
            } else {
                vec![]
            };
            let arm_offset = if matches!(d, D::TaggedUnion { .. }) || kinds[row] >= 3 {
                number(format!("u{row}"))?
            } else {
                0
            };
            let arms = match d {
                D::TaggedUnion { variants, .. } => variants
                    .iter()
                    .enumerate()
                    .map(|(a, v)| {
                        v.fields
                            .iter()
                            .enumerate()
                            .map(|(n, f)| Ok((f.ty, number(format!("v{row}_{a}_{n}"))?)))
                            .collect::<Result<Vec<_>, Diagnostic>>()
                    })
                    .collect::<Result<Vec<_>, _>>()?,
                _ if kinds[row] >= 3 => {
                    let g = groups[row_groups[row] as usize];
                    vec![
                        vec![(
                            if kinds[row] == 3 { g[1] } else { g[0] } as usize,
                            arm_offset,
                        )],
                        if kinds[row] == 4 {
                            vec![(g[1] as usize, arm_offset)]
                        } else {
                            vec![]
                        },
                    ]
                }
                _ => vec![],
            };
            if matches!(kinds[row], 1 | 2) && (size != 24 || align != 8) {
                return Err(error("target does not provide fixed shared handle layout"));
            }
            layouts.push(Layout {
                size,
                align,
                fields,
                arms,
                arm_offset,
            });
        }
        let identity=format!("{SHARED_NATIVE_ABI_ID}\nmove-bytes-v1/drop-steps-v2/source-loans-v1\n{triple}\n{data_layout}\n{definitions:?}\n{layouts:?}\n{groups:?}\n{}",program.structural_text()).into_bytes();
        if identity.len() > 16 * 1024 * 1024 {
            return Err(error("shared identity budget exhausted"));
        }
        Ok(Self {
            context,
            types,
            definitions,
            layouts,
            triple,
            data_layout,
            pointer_bits,
            little,
            groups,
            row_groups,
            kinds,
            identity,
            wasm_target,
            abi_layout,
        })
    }
}
pub(super) fn shared_parts(d: &D) -> Option<(u32, usize, u32)> {
    Some(match d {
        D::LocalShared { payload } => (0, *payload, 1),
        D::LocalWeak { payload } => (0, *payload, 2),
        D::AtomicShared { payload } => (2, *payload, 1),
        D::AtomicWeak { payload } => (2, *payload, 2),
        D::LocalUpgrade { payload } => (0, *payload, 3),
        D::AtomicUpgrade { payload } => (2, *payload, 3),
        D::LocalUnwrap { payload } => (0, *payload, 4),
        D::AtomicUnwrap { payload } => (2, *payload, 4),
        _ => return None,
    })
}
fn physical_children(d: &D, groups: &[[u32; 6]], row_groups: &[u32], row: usize) -> Vec<usize> {
    match d {
        D::Record { fields, .. } => fields.iter().map(|f| f.ty).collect(),
        D::TaggedUnion { variants, .. } => variants
            .iter()
            .flat_map(|v| v.fields.iter().map(|f| f.ty))
            .collect(),
        D::LocalUpgrade { .. } | D::AtomicUpgrade { .. } => {
            vec![groups[row_groups[row] as usize][1] as usize]
        }
        D::LocalUnwrap { .. } | D::AtomicUnwrap { .. } => {
            let g = groups[row_groups[row] as usize];
            vec![g[0] as usize, g[1] as usize]
        }
        _ => vec![],
    }
}
// These declarations mirror the kernel's repr(C) boundary. Clang computes all
// field offsets for the requested target; no host usize layout enters Wasm.
const ABI_PROBE: &str = r#"
typedef int (*Move)(U32, U8*, U8*, U8*);
typedef int (*Outcome)(U32, U32, const struct H*, U8*, U8*, U8*);
typedef int (*DropStep)(U32, U8*, U8*, void*);
struct Span { U8 *data; U64 bytes; };
struct Row { U64 size,align,state_size,state_align,frame_size,frame_align; U32 kind,group; Move move_value; Outcome write_outcome; DropStep drop_step; const U8 *identity; U64 identity_bytes; };
struct View { void *data,*mask,*guard; U8 octet,local; };
struct Group { U32 payload,strong,weak,upgrade,unwrap,family; };
struct Artifact { U32 version,pointer_bits,little_endian,atomic_bits; const U8 *triple; U64 triple_bytes; const U8 *layout; U64 layout_bytes; const U8 *identity; U64 identity_bytes; const struct Row *rows; U64 row_count; const struct Group *groups; U64 group_count,runtime_version,allocator_version,failure_version; };
struct Action { U32 opcode,row; struct H handle; long long octet; U32 kind,reserved; };
#define SIZE(N,T) const U64 khan_abi_##N##_size=sizeof(T); const U64 khan_abi_##N##_align=__alignof__(T);
#define FIELD(N,T,F) const U64 khan_abi_offset_##N##_##F=__builtin_offsetof(T,F);
SIZE(handle,struct H) SIZE(span,struct Span) SIZE(row,struct Row)
SIZE(group,struct Group) SIZE(artifact,struct Artifact) SIZE(action,struct Action)
SIZE(callback,Move) SIZE(outcome_callback,Outcome) SIZE(drop_callback,DropStep)
SIZE(pointer,void*) SIZE(view,struct View)
FIELD(span,struct Span,data) FIELD(span,struct Span,bytes)
FIELD(row,struct Row,size) FIELD(row,struct Row,align)
FIELD(row,struct Row,state_size) FIELD(row,struct Row,state_align)
FIELD(row,struct Row,frame_size) FIELD(row,struct Row,frame_align)
FIELD(row,struct Row,kind) FIELD(row,struct Row,group)
FIELD(row,struct Row,move_value) FIELD(row,struct Row,write_outcome)
FIELD(row,struct Row,drop_step) FIELD(row,struct Row,identity) FIELD(row,struct Row,identity_bytes)
FIELD(group,struct Group,payload) FIELD(group,struct Group,strong) FIELD(group,struct Group,weak)
FIELD(group,struct Group,upgrade) FIELD(group,struct Group,unwrap) FIELD(group,struct Group,family)
FIELD(view,struct View,data) FIELD(view,struct View,mask) FIELD(view,struct View,guard)
FIELD(view,struct View,octet) FIELD(view,struct View,local)
FIELD(artifact,struct Artifact,version) FIELD(artifact,struct Artifact,pointer_bits)
FIELD(artifact,struct Artifact,little_endian) FIELD(artifact,struct Artifact,atomic_bits)
FIELD(artifact,struct Artifact,triple) FIELD(artifact,struct Artifact,triple_bytes)
FIELD(artifact,struct Artifact,layout) FIELD(artifact,struct Artifact,layout_bytes)
FIELD(artifact,struct Artifact,identity) FIELD(artifact,struct Artifact,identity_bytes)
FIELD(artifact,struct Artifact,rows) FIELD(artifact,struct Artifact,row_count)
FIELD(artifact,struct Artifact,groups) FIELD(artifact,struct Artifact,group_count)
FIELD(artifact,struct Artifact,runtime_version) FIELD(artifact,struct Artifact,allocator_version)
FIELD(artifact,struct Artifact,failure_version)
FIELD(action,struct Action,opcode) FIELD(action,struct Action,row)
FIELD(action,struct Action,handle) FIELD(action,struct Action,octet)
FIELD(action,struct Action,kind) FIELD(action,struct Action,reserved)
"#;
const ABI_CONSTANTS: &[&str] = &[
    "abi_handle_size",
    "abi_handle_align",
    "abi_span_size",
    "abi_span_align",
    "abi_row_size",
    "abi_row_align",
    "abi_group_size",
    "abi_group_align",
    "abi_artifact_size",
    "abi_artifact_align",
    "abi_action_size",
    "abi_action_align",
    "abi_callback_size",
    "abi_callback_align",
    "abi_outcome_callback_size",
    "abi_outcome_callback_align",
    "abi_pointer_size",
    "abi_pointer_align",
    "abi_view_size",
    "abi_view_align",
    "abi_drop_callback_size",
    "abi_drop_callback_align",
    "abi_offset_span_data",
    "abi_offset_span_bytes",
    "abi_offset_row_size",
    "abi_offset_row_align",
    "abi_offset_row_state_size",
    "abi_offset_row_state_align",
    "abi_offset_row_frame_size",
    "abi_offset_row_frame_align",
    "abi_offset_row_kind",
    "abi_offset_row_group",
    "abi_offset_row_move_value",
    "abi_offset_row_write_outcome",
    "abi_offset_row_drop_step",
    "abi_offset_row_identity",
    "abi_offset_row_identity_bytes",
    "abi_offset_artifact_version",
    "abi_offset_artifact_pointer_bits",
    "abi_offset_artifact_little_endian",
    "abi_offset_artifact_atomic_bits",
    "abi_offset_artifact_triple",
    "abi_offset_artifact_triple_bytes",
    "abi_offset_artifact_layout",
    "abi_offset_artifact_layout_bytes",
    "abi_offset_artifact_identity",
    "abi_offset_artifact_identity_bytes",
    "abi_offset_artifact_rows",
    "abi_offset_artifact_row_count",
    "abi_offset_artifact_groups",
    "abi_offset_artifact_group_count",
    "abi_offset_artifact_runtime_version",
    "abi_offset_artifact_allocator_version",
    "abi_offset_artifact_failure_version",
    "abi_offset_action_opcode",
    "abi_offset_action_row",
    "abi_offset_action_handle",
    "abi_offset_action_octet",
    "abi_offset_action_kind",
    "abi_offset_action_reserved",
    "abi_offset_group_payload",
    "abi_offset_group_strong",
    "abi_offset_group_weak",
    "abi_offset_group_upgrade",
    "abi_offset_group_unwrap",
    "abi_offset_group_family",
    "abi_offset_view_data",
    "abi_offset_view_mask",
    "abi_offset_view_guard",
    "abi_offset_view_octet",
    "abi_offset_view_local",
];

fn query_wasm(source: &str, target: wasm::SharedWasmTarget) -> Result<String, Diagnostic> {
    let clang = std::env::var_os("KHAN_CLANG").unwrap_or_else(|| "clang".into());
    let mut args = vec![
        "--target=wasm32-unknown-unknown",
        "-S",
        "-emit-llvm",
        "-x",
        "c",
        "-std=gnu11",
        "-O0",
        "-o",
        "-",
        "-",
    ];
    match target {
        wasm::SharedWasmTarget::Local => args.push("-mcpu=mvp"),
        wasm::SharedWasmTarget::Atomic => args.extend(["-matomics", "-mbulk-memory"]),
    }
    run(clang, &args, source)
}

fn query(source: &str) -> Result<String, Diagnostic> {
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let version = run(rustc, &["-vV"], "")?;
    let target = version
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .filter(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
        .ok_or_else(|| error("rustc query omitted canonical host target"))?;
    if target != "x86_64-unknown-linux-gnu" {
        return Err(error(
            "shared native target is not admitted; 32-bit and other targets remain closed",
        ));
    }
    let clang = std::env::var_os("KHAN_CLANG").unwrap_or_else(|| "clang".into());
    let target_arg = format!("--target={target}");
    let llvm = run(
        clang,
        &[
            &target_arg,
            "-S",
            "-emit-llvm",
            "-x",
            "c",
            "-std=gnu11",
            "-O0",
            "-o",
            "-",
            "-",
        ],
        source,
    )?;
    if !llvm
        .lines()
        .any(|line| line == format!("target triple = \"{target}\""))
    {
        return Err(error("Clang and rustc target triples disagree"));
    }
    Ok(llvm)
}
fn run(tool: std::ffi::OsString, args: &[&str], source: &str) -> Result<String, Diagnostic> {
    let mut child = Command::new(tool)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| error(format!("cannot query target DataLayout: {e}")))?;
    let input = child.stdin.take().expect("piped target query");
    let source = source.to_owned();
    let writer = std::thread::spawn(move || {
        let mut input = input;
        input.write_all(source.as_bytes())
    });
    let stdout = child.stdout.take().expect("piped target result");
    let stderr = child.stderr.take().expect("piped target diagnostics");
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout
            .take(16 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map(|_| bytes)
    });
    let errors = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stderr.take(65537).read_to_end(&mut bytes).map(|_| bytes)
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() < Duration::from_secs(30) => {
                std::thread::sleep(Duration::from_millis(10))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error("target DataLayout query timed out or failed"));
            }
        }
    };
    writer
        .join()
        .map_err(|_| error("target query writer failed"))?
        .map_err(|e| error(format!("target query input: {e}")))?;
    let bytes = reader
        .join()
        .map_err(|_| error("target query reader failed"))?
        .map_err(|e| error(format!("target query output: {e}")))?;
    let diagnostics = errors
        .join()
        .map_err(|_| error("target query diagnostics failed"))?
        .map_err(|e| error(format!("target query diagnostics: {e}")))?;
    if !status.success() {
        return Err(error(format!(
            "target layout query failed: {}",
            String::from_utf8_lossy(&diagnostics)
        )));
    }
    if bytes.len() > 16 * 1024 * 1024 {
        return Err(error("target query output budget exhausted"));
    }
    String::from_utf8(bytes).map_err(|_| error("target query returned non-UTF8 LLVM"))
}
