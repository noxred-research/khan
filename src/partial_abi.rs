//! Private compiler preparation for the adopted partial record wire contract.
//! This module grants neither backend admission nor source ownership authority.
use crate::ast::Type;
use crate::type_context::{TypeContext, TypeDefinition};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write;

pub(crate) const DESCRIPTOR_HEADER: usize = 64;
pub(crate) const TYPE_ROW: usize = 48;
pub(crate) const EDGE_ROW: usize = 8;
pub(crate) const TXN_HEADER: usize = 128;
pub(crate) const OPERAND_ROW: usize = 24;
pub(crate) const RESULT_ROW: usize = 32;
pub(crate) const MAX_TYPES: usize = 4096;
pub(crate) const MAX_EDGES: usize = 65536;
pub(crate) const MAX_DEPTH: usize = 256;
pub(crate) const MAX_ROOTS: usize = 4096;
pub(crate) const MAX_LEAVES: usize = 4096;
pub(crate) const MAX_BYTES: usize = 1048576;
pub(crate) const MAX_PAYLOAD: usize = 16777216;
pub(crate) const MAX_RESULTS: usize = 8192;
pub(crate) const MAX_INVOCATION_WORK: usize = 8388608;
pub(crate) const MAX_TRANSACTION_WORK: usize = 1048576;
pub(crate) const DESCRIPTOR_MAGIC: u32 = 0x3154504b;
pub(crate) const TXN_MAGIC: u32 = 0x3158504b;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Version {
    RecordsV1,
    OctetsV2,
}
impl Version {
    pub(crate) fn number(self) -> u16 {
        if self == Self::RecordsV1 { 1 } else { 2 }
    }
    pub(crate) fn descriptor_magic(self) -> u32 {
        if self == Self::RecordsV1 {
            DESCRIPTOR_MAGIC
        } else {
            0x3254504b
        }
    }
    pub(crate) fn transaction_magic(self) -> u32 {
        if self == Self::RecordsV1 {
            TXN_MAGIC
        } else {
            0x3258504b
        }
    }
}
pub(crate) const OCTET_LAYOUT_DOMAIN: &[u8] = b"khan-text-bytes-records-layout-v2\0";
pub(crate) const OCTET_LAYOUT_SEMANTICS:&[u8]=b"v1-physical-record-layout;exact-leaf-families=buffer6,text7,bytes8;wire-row-kinds=text2,bytes3;utf8=text-invariant;bytes=arbitrary;convert=explicit-move-then-validating-kind-change;shared-issuer-and-ordered-cleanup;no-public-owner-or-returned-loan-abi\0";
pub(crate) const LAYOUT_DOMAIN: &[u8] = b"khan-partial-records-layout-v1\0";
pub(crate) const LAYOUT_SEMANTICS: &[u8] = b"record=root0,revision1,payload2;copy-layout=legacy;row-order=declaration-path;mutation=selected-root-and-owning-path-ancestors-once;revision-only-row=kind2,old-token-equals-new-token;transfer=rekey-present;empty-sections=compiler-canonical-zero,decoder-safe-aligned-range;work=cumulative-charged-and-transaction-bounded;no-caller-mask-or-permission-authority\0";
// Ordered u32 LE words; keep identical in compiler and Wasm loader.
// Sizes/alignment; descriptor header/type/edge offsets; transaction header,
// operand/result offsets; LLVM owning indices; kind/primitive/opcode numbers;
// limits; token domain widths; primitive physical sizes/alignments.
pub(crate) const LAYOUT_WORDS: &[u32] = &[
    DESCRIPTOR_MAGIC,
    TXN_MAGIC,
    1,
    64,
    48,
    8,
    128,
    24,
    32,
    8,
    0,
    4,
    6,
    8,
    12,
    16,
    20,
    24,
    28,
    32,
    0,
    32,
    36,
    40,
    44,
    0,
    4,
    0,
    4,
    6,
    8,
    12,
    16,
    24,
    28,
    32,
    40,
    48,
    52,
    56,
    60,
    64,
    68,
    72,
    80,
    88,
    96,
    104,
    108,
    112,
    120,
    0,
    4,
    8,
    16,
    0,
    4,
    8,
    16,
    24,
    0,
    1,
    2,
    0,
    1,
    1,
    2,
    3,
    4,
    5,
    6,
    0,
    1,
    2,
    1,
    2,
    1,
    2,
    3,
    4,
    5,
    6,
    7,
    8,
    4096,
    65536,
    256,
    4096,
    4096,
    16777216,
    1048576,
    1048576,
    1048576,
    8192,
    MAX_INVOCATION_WORK as u32,
    MAX_TRANSACTION_WORK as u32,
    62,
    31,
    31,
    50,
    12,
    8,
    8,
    4,
    4,
    1,
    1,
    4,
    4,
    8,
    8,
    8,
    8,
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Error {
    UnsupportedDescriptor,
    InvalidContext,
    DuplicateIdentity,
    Limit(&'static str),
    UnsupportedTarget,
    InvalidPath,
    InvalidShape,
    InvalidOperand,
}
type Result<T> = std::result::Result<T, Error>;
fn bounded(value: usize, max: usize, name: &'static str) -> Result<usize> {
    if value > max {
        Err(Error::Limit(name))
    } else {
        Ok(value)
    }
}
fn add(a: usize, b: usize, max: usize, name: &'static str) -> Result<usize> {
    bounded(a.checked_add(b).ok_or(Error::Limit(name))?, max, name)
}
fn mul(a: usize, b: usize, max: usize, name: &'static str) -> Result<usize> {
    bounded(a.checked_mul(b).ok_or(Error::Limit(name))?, max, name)
}
fn align(value: usize, alignment: usize, max: usize) -> Result<usize> {
    let end = value
        .checked_add(alignment - 1)
        .ok_or(Error::Limit("alignment"))?;
    bounded(end & !(alignment - 1), max, "alignment")
}
fn u32_at(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
fn u64_at(bytes: &mut [u8], at: usize, value: u64) {
    bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
}
fn primitive(t: Type) -> Result<u32> {
    Ok(match t {
        Type::I64 => 1,
        Type::I32 => 2,
        Type::Bool => 3,
        Type::F32 => 4,
        Type::F64 => 5,
        Type::BufferI64 => 6,
        Type::Defined(_) => return Err(Error::UnsupportedDescriptor),
    })
}
pub(crate) fn layout_digest(bytes: &[u8]) -> Result<[u8; 32]> {
    if bytes.len() < DESCRIPTOR_HEADER {
        return Err(Error::InvalidShape);
    }
    if bytes.get(4..6) == Some(&2u16.to_le_bytes()) {
        let mut words = LAYOUT_WORDS.to_vec();
        words[0] = 0x3254504b;
        words[1] = 0x3258504b;
        words[2] = 2;
        words.extend([2, 3, 7, 8, 1, 2]);
        let mut h = Sha256::new();
        h.update(OCTET_LAYOUT_DOMAIN);
        h.update(LAYOUT_SEMANTICS);
        h.update(OCTET_LAYOUT_SEMANTICS);
        for word in words {
            h.update(word.to_le_bytes());
        }
        h.update(&bytes[..32]);
        h.update([0u8; 32]);
        h.update(&bytes[64..]);
        return Ok(h.finalize().into());
    }
    Ok(digest_with_words(bytes, LAYOUT_WORDS))
}
fn digest_with_words(bytes: &[u8], words: &[u32]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(LAYOUT_DOMAIN);
    h.update(LAYOUT_SEMANTICS);
    for word in words {
        h.update(word.to_le_bytes());
    }
    h.update(&bytes[..32]);
    h.update([0u8; 32]);
    h.update(&bytes[64..]);
    h.finalize().into()
}

#[derive(Debug)]
pub(crate) struct Descriptor {
    pub(crate) version: Version,
    pub(crate) bytes: Vec<u8>,
    pub(crate) digest: [u8; 32],
    /// Runtime row -> transient TypeContext index.
    pub(crate) row_to_arena: Vec<usize>,
    /// Transient TypeContext index -> runtime row.
    pub(crate) arena_to_row: Vec<u32>,
    types: BTreeMap<Type, usize>,
}
impl Descriptor {
    pub(crate) fn build(context: &TypeContext) -> Result<Self> {
        Self::build_for(context, Version::RecordsV1)
    }
    pub(crate) fn build_octets_v2(context: &TypeContext) -> Result<Self> {
        Self::build_for(context, Version::OctetsV2)
    }
    fn build_for(context: &TypeContext, version: Version) -> Result<Self> {
        if context.has_shared_descriptors() {
            return Err(Error::UnsupportedDescriptor);
        }
        bounded(context.len(), MAX_TYPES, "types")?;
        let mut order = Vec::with_capacity(context.len());
        let mut edges = 0;
        for arena in 0..context.len() {
            let id = context.type_id(arena).ok_or(Error::InvalidContext)?;
            let hash = context
                .canonical_hash(&id)
                .map_err(|_| Error::InvalidContext)?;
            match context
                .type_definition(&id)
                .map_err(|_| Error::InvalidContext)?
            {
                TypeDefinition::Primitive(t) => {
                    primitive(*t)?;
                }
                TypeDefinition::OwnedText | TypeDefinition::OwnedBytes
                    if version == Version::OctetsV2 => {}
                TypeDefinition::Record { fields, .. } => {
                    edges = add(edges, fields.len(), MAX_EDGES, "edges")?;
                }
                _ => return Err(Error::UnsupportedDescriptor),
            }
            order.push((hash, arena));
        }
        order.sort_unstable();
        if order.windows(2).any(|p| p[0].0 == p[1].0) {
            return Err(Error::DuplicateIdentity);
        }
        let type_end = add(
            DESCRIPTOR_HEADER,
            mul(context.len(), TYPE_ROW, MAX_BYTES, "table bytes")?,
            MAX_BYTES,
            "table bytes",
        )?;
        let total = add(
            type_end,
            mul(edges, EDGE_ROW, MAX_BYTES, "table bytes")?,
            MAX_BYTES,
            "table bytes",
        )?;
        let mut arena_to_row = vec![0; context.len()];
        let mut types = BTreeMap::new();
        for (row, (_, arena)) in order.iter().enumerate() {
            arena_to_row[*arena] = row as u32;
            types.insert(
                context
                    .ground_type(*arena)
                    .map_err(|_| Error::InvalidContext)?,
                *arena,
            );
        }
        let mut bytes = vec![0; total];
        u32_at(&mut bytes, 0, version.descriptor_magic());
        bytes[4..6].copy_from_slice(&version.number().to_le_bytes());
        for (at, value) in [
            (8, total),
            (12, context.len()),
            (16, edges),
            (20, DESCRIPTOR_HEADER),
            (24, if edges == 0 { 0 } else { type_end }),
        ] {
            u32_at(&mut bytes, at, value as u32);
        }
        let mut first_edge = 0;
        for (row, (hash, arena)) in order.iter().enumerate() {
            let at = DESCRIPTOR_HEADER + row * TYPE_ROW;
            bytes[at..at + 32].copy_from_slice(hash);
            let ty = context
                .ground_type(*arena)
                .map_err(|_| Error::InvalidContext)?;
            match context
                .definition_of(ty)
                .map_err(|_| Error::InvalidContext)?
            {
                TypeDefinition::Primitive(t) => u32_at(&mut bytes, at + 36, primitive(*t)?),
                TypeDefinition::OwnedText if version == Version::OctetsV2 => {
                    u32_at(&mut bytes, at + 32, 2)
                }
                TypeDefinition::OwnedBytes if version == Version::OctetsV2 => {
                    u32_at(&mut bytes, at + 32, 3)
                }
                TypeDefinition::Record { fields, .. } => {
                    u32_at(&mut bytes, at + 32, 1);
                    u32_at(&mut bytes, at + 40, first_edge as u32);
                    u32_at(&mut bytes, at + 44, fields.len() as u32);
                    for field in fields {
                        let edge_at = type_end + first_edge * EDGE_ROW;
                        u32_at(&mut bytes, edge_at, row as u32);
                        u32_at(&mut bytes, edge_at + 4, arena_to_row[field.ty]);
                        first_edge += 1;
                    }
                }
                _ => unreachable!("descriptors checked above"),
            }
        }
        // Validate physical recursion/occurrences before callers render tables.
        PhysicalLayouts::build_for(context, Target::WasmMvp32, version)?;
        let digest = layout_digest(&bytes)?;
        bytes[32..64].copy_from_slice(&digest);
        Ok(Self {
            version,
            bytes,
            digest,
            row_to_arena: order.into_iter().map(|(_, a)| a).collect(),
            arena_to_row,
            types,
        })
    }
    pub(crate) fn row(&self, ty: Type) -> Result<u32> {
        let arena = *self.types.get(&ty).ok_or(Error::InvalidContext)?;
        let row = *self.arena_to_row.get(arena).ok_or(Error::InvalidContext)?;
        if self.row_to_arena.get(row as usize) != Some(&arena) {
            return Err(Error::InvalidContext);
        }
        Ok(row)
    }
    pub(crate) fn llvm_global(&self) -> String {
        let mut out = format!(
            "@khan_partial_types = private constant [{} x i8] c\"",
            self.bytes.len()
        );
        for byte in &self.bytes {
            write!(&mut out, "\\{byte:02X}").unwrap();
        }
        out.push_str("\", align 8\n");
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    NativeLittle64,
    WasmMvp32,
}
impl Target {
    /// Must derive these facts from the actual backend target, never a caller admission flag.
    pub(crate) fn checked(
        native: bool,
        little_endian: bool,
        pointer_bits: u32,
        i64_align: u32,
        f64_align: u32,
    ) -> Result<Self> {
        if !little_endian || i64_align != 8 || f64_align != 8 {
            return Err(Error::UnsupportedTarget);
        }
        match (native, pointer_bits) {
            (true, 64) => Ok(Self::NativeLittle64),
            (false, 32) => Ok(Self::WasmMvp32),
            _ => Err(Error::UnsupportedTarget),
        }
    }
    #[cfg(test)]
    pub(crate) fn check_scratch_address(
        self,
        address: u64,
        len: usize,
        memory_bytes: Option<u64>,
    ) -> Result<()> {
        if !address.is_multiple_of(8) || len > MAX_BYTES {
            return Err(Error::InvalidShape);
        }
        let limit = match self {
            Self::NativeLittle64 => u64::MAX,
            Self::WasmMvp32 => memory_bytes
                .filter(|n| *n <= MAX_PAYLOAD as u64)
                .ok_or(Error::UnsupportedTarget)?,
        };
        if address > limit || len as u64 > limit - address {
            return Err(Error::InvalidShape);
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PhysicalLayout {
    pub(crate) bytes: usize,
    pub(crate) alignment: usize,
    pub(crate) roots: usize,
    pub(crate) leaves: usize,
    pub(crate) depth: usize,
}
pub(crate) struct PhysicalLayouts {
    pub(crate) rows: Vec<PhysicalLayout>,
    pub(crate) expanded_bytes: usize,
}
impl PhysicalLayouts {
    pub(crate) fn build(context: &TypeContext, target: Target) -> Result<Self> {
        Self::build_for(context, target, Version::RecordsV1)
    }
    pub(crate) fn build_for(
        context: &TypeContext,
        _target: Target,
        version: Version,
    ) -> Result<Self> {
        if context.has_shared_descriptors() {
            return Err(Error::UnsupportedDescriptor);
        }
        let mut rows = vec![None; context.len()];
        for arena in 0..context.len() {
            let mut pending = vec![(arena, false)];
            while let Some((index, ready)) = pending.pop() {
                if rows[index].is_some() {
                    continue;
                }
                let ty = context
                    .ground_type(index)
                    .map_err(|_| Error::InvalidContext)?;
                let definition = context
                    .definition_of(ty)
                    .map_err(|_| Error::InvalidContext)?;
                let layout = match definition {
                    TypeDefinition::OwnedText | TypeDefinition::OwnedBytes
                        if version == Version::OctetsV2 =>
                    {
                        PhysicalLayout {
                            bytes: 8,
                            alignment: 8,
                            roots: 0,
                            leaves: 1,
                            depth: 1,
                        }
                    }
                    TypeDefinition::Primitive(t) => {
                        let (bytes, alignment, leaves) = match t {
                            Type::I64 | Type::F64 => (8, 8, 0),
                            Type::BufferI64 => (8, 8, 1),
                            Type::I32 | Type::F32 => (4, 4, 0),
                            Type::Bool => (1, 1, 0),
                            _ => return Err(Error::UnsupportedDescriptor),
                        };
                        PhysicalLayout {
                            bytes,
                            alignment,
                            roots: 0,
                            leaves,
                            depth: 1,
                        }
                    }
                    TypeDefinition::Record { fields, .. } if !ready => {
                        pending.push((index, true));
                        pending.extend(
                            fields
                                .iter()
                                .filter(|f| rows[f.ty].is_none())
                                .map(|f| (f.ty, false)),
                        );
                        continue;
                    }
                    TypeDefinition::Record { fields, .. } => {
                        let owning = !context
                            .capabilities_of(ty)
                            .map_err(|_| Error::InvalidContext)?
                            .copy;
                        let mut payload = 0;
                        let mut l = PhysicalLayout {
                            bytes: 0,
                            alignment: 1,
                            roots: usize::from(owning),
                            leaves: 0,
                            depth: 1,
                        };
                        for field in fields {
                            let child: PhysicalLayout =
                                rows[field.ty].ok_or(Error::InvalidContext)?;
                            l.alignment = l.alignment.max(child.alignment);
                            payload = add(
                                align(payload, child.alignment, MAX_PAYLOAD)?,
                                child.bytes,
                                MAX_PAYLOAD,
                                "physical bytes",
                            )?;
                            l.roots = add(l.roots, child.roots, MAX_ROOTS, "root occurrences")?;
                            l.leaves = add(l.leaves, child.leaves, MAX_LEAVES, "leaf occurrences")?;
                            l.depth =
                                l.depth
                                    .max(add(child.depth, 1, MAX_DEPTH, "physical depth")?);
                        }
                        payload = align(payload, l.alignment, MAX_PAYLOAD)?;
                        if owning {
                            l.alignment = 8;
                            payload = add(16, payload, MAX_PAYLOAD, "physical bytes")?;
                        }
                        l.bytes = align(payload, l.alignment, MAX_PAYLOAD)?;
                        l
                    }
                    _ => return Err(Error::UnsupportedDescriptor),
                };
                rows[index] = Some(layout);
            }
        }
        let rows = rows
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .ok_or(Error::InvalidContext)?;
        let expanded_bytes = rows
            .iter()
            .try_fold(0, |n, l| add(n, l.bytes, MAX_PAYLOAD, "module expansion"))?;
        Ok(Self {
            rows,
            expanded_bytes,
        })
    }
    pub(crate) fn llvm_declarations(context: &TypeContext) -> Result<String> {
        Self::llvm_declarations_for(context, Version::RecordsV1)
    }
    pub(crate) fn llvm_declarations_for(context: &TypeContext, version: Version) -> Result<String> {
        let layouts = if version == Version::RecordsV1 {
            Self::build(context, Target::WasmMvp32)
        } else {
            Self::build_for(context, Target::WasmMvp32, version)
        }?;
        let mut out = String::with_capacity(layouts.expanded_bytes.min(MAX_BYTES));
        for arena in 0..context.len() {
            let ty = context
                .ground_type(arena)
                .map_err(|_| Error::InvalidContext)?;
            if let TypeDefinition::Record { fields, .. } = context
                .definition_of(ty)
                .map_err(|_| Error::InvalidContext)?
            {
                let payload = fields
                    .iter()
                    .map(|f| {
                        context
                            .ground_type(f.ty)
                            .map_err(|_| Error::InvalidContext)
                            .and_then(|t| llvm_type_for(context, t, version))
                    })
                    .collect::<Result<Vec<_>>>()?
                    .join(", ");
                let name = llvm_type_for(context, ty, version)?;
                if context
                    .capabilities_of(ty)
                    .map_err(|_| Error::InvalidContext)?
                    .copy
                {
                    writeln!(&mut out, "{name} = type {{ {payload} }}").unwrap();
                } else {
                    let payload_name = name.replacen("partial_record", "partial_payload", 1);
                    writeln!(&mut out,"{payload_name} = type {{ {payload} }}\n{name} = type {{ i64, i64, {payload_name} }}").unwrap();
                }
            }
        }
        Ok(out)
    }
}
pub(crate) fn llvm_type(context: &TypeContext, ty: Type) -> Result<String> {
    llvm_type_for(context, ty, Version::RecordsV1)
}
pub(crate) fn llvm_type_for(context: &TypeContext, ty: Type, version: Version) -> Result<String> {
    if context.has_shared_descriptors() {
        return Err(Error::UnsupportedDescriptor);
    }
    if matches!(
        context.definition_of(ty),
        Ok(TypeDefinition::OwnedText | TypeDefinition::OwnedBytes)
    ) {
        return if version == Version::OctetsV2 {
            Ok("i64".into())
        } else {
            Err(Error::UnsupportedDescriptor)
        };
    }
    let scalar = match ty {
        Type::I64 | Type::BufferI64 => Some("i64"),
        Type::I32 => Some("i32"),
        Type::Bool => Some("i1"),
        Type::F32 => Some("float"),
        Type::F64 => Some("double"),
        _ => None,
    };
    if let Some(s) = scalar {
        return Ok(s.into());
    }
    let hash = context
        .hash_of(ty)
        .map_err(|_| Error::InvalidContext)?
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let prefix = if context
        .capabilities_of(ty)
        .map_err(|_| Error::InvalidContext)?
        .copy
    {
        "record"
    } else {
        "partial_record"
    };
    Ok(format!("%khan_{prefix}_{hash}"))
}
/// Convert a sealed declaration path to LLVM extract/insert indices.
pub(crate) fn llvm_payload_path(
    context: &TypeContext,
    mut ty: Type,
    path: &[u32],
) -> Result<Vec<u32>> {
    if context.has_shared_descriptors() {
        return Err(Error::UnsupportedDescriptor);
    }
    bounded(path.len(), MAX_DEPTH, "path")?;
    let mut out = Vec::new();
    for index in path {
        let TypeDefinition::Record { fields, .. } =
            context.definition_of(ty).map_err(|_| Error::InvalidPath)?
        else {
            return Err(Error::InvalidPath);
        };
        if !context
            .capabilities_of(ty)
            .map_err(|_| Error::InvalidPath)?
            .copy
        {
            out.push(2);
        }
        let field = fields.get(*index as usize).ok_or(Error::InvalidPath)?;
        out.push(*index);
        ty = context
            .ground_type(field.ty)
            .map_err(|_| Error::InvalidPath)?;
    }
    Ok(out)
}

#[repr(u16)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Opcode {
    Create = 1,
    Take = 2,
    Init = 3,
    Replace = 4,
    Move = 5,
    Drop = 6,
    DropIfLive = 7,
    Access = 8,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Scratch {
    pub(crate) bytes: usize,
    pub(crate) path: usize,
    pub(crate) path_count: usize,
    pub(crate) operands: usize,
    pub(crate) operand_count: usize,
    pub(crate) results: usize,
    pub(crate) result_capacity: usize,
}
impl Scratch {
    pub(crate) fn checked(
        path_count: usize,
        operand_count: usize,
        result_capacity: usize,
    ) -> Result<Self> {
        bounded(path_count, MAX_DEPTH, "path")?;
        bounded(operand_count, MAX_EDGES, "operands")?;
        bounded(result_capacity, MAX_RESULTS, "results")?;
        let path = TXN_HEADER;
        let operands = align(
            add(
                path,
                mul(path_count, 4, MAX_BYTES, "path bytes")?,
                MAX_BYTES,
                "scratch",
            )?,
            8,
            MAX_BYTES,
        )?;
        let results = add(
            operands,
            mul(operand_count, OPERAND_ROW, MAX_BYTES, "operand bytes")?,
            MAX_BYTES,
            "scratch",
        )?;
        let bytes = add(
            results,
            mul(result_capacity, RESULT_ROW, MAX_BYTES, "result bytes")?,
            MAX_BYTES,
            "scratch",
        )?;
        Ok(Self {
            bytes,
            path,
            path_count,
            operands,
            operand_count,
            results,
            result_capacity,
        })
    }
    /// A constant template; dynamic context, tokens and revisions are stored by lowering.
    pub(crate) fn template(self, opcode: Opcode, descriptor: u32, path: &[u32]) -> Result<Vec<u8>> {
        self.template_for(opcode, descriptor, path, Version::RecordsV1)
    }
    pub(crate) fn template_for(
        self,
        opcode: Opcode,
        descriptor: u32,
        path: &[u32],
        version: Version,
    ) -> Result<Vec<u8>> {
        if self != Self::checked(self.path_count, self.operand_count, self.result_capacity)? {
            return Err(Error::InvalidShape);
        }
        if path.len() != self.path_count {
            return Err(Error::InvalidShape);
        }
        match opcode {
            Opcode::Create if !path.is_empty() => return Err(Error::InvalidShape),
            Opcode::Take if path.is_empty() || self.operand_count != 0 => {
                return Err(Error::InvalidShape);
            }
            Opcode::Init | Opcode::Replace if path.is_empty() || self.operand_count != 1 => {
                return Err(Error::InvalidShape);
            }
            Opcode::Move | Opcode::Drop | Opcode::DropIfLive
                if !path.is_empty() || self.operand_count != 0 =>
            {
                return Err(Error::InvalidShape);
            }
            Opcode::Access if self.operand_count != 0 => return Err(Error::InvalidShape),
            _ => {}
        }
        if matches!(opcode, Opcode::Drop | Opcode::DropIfLive | Opcode::Access)
            && self.result_capacity != 0
        {
            return Err(Error::InvalidShape);
        }
        let mut out = vec![0; self.bytes];
        u32_at(&mut out, 0, version.transaction_magic());
        out[4..6].copy_from_slice(&version.number().to_le_bytes());
        out[6..8].copy_from_slice(&(opcode as u16).to_le_bytes());
        for (at, value) in [
            (8, self.bytes as u32),
            (24, descriptor),
            (28, self.result_capacity as u32),
            (
                48,
                if self.path_count == 0 {
                    0
                } else {
                    self.path as u32
                },
            ),
            (52, self.path_count as u32),
            (
                56,
                if self.operand_count == 0 {
                    0
                } else {
                    self.operands as u32
                },
            ),
            (60, self.operand_count as u32),
            (
                64,
                if self.result_capacity == 0 {
                    0
                } else {
                    self.results as u32
                },
            ),
        ] {
            u32_at(&mut out, at, value);
        }
        for (i, entry) in path.iter().enumerate() {
            u32_at(&mut out, self.path + i * 4, *entry);
        }
        Ok(out)
    }
    // Keep independently reviewed wire-row fields explicit beside the sealed
    // context/table needed to derive kind and descriptor identity.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn operand(
        self,
        bytes: &mut [u8],
        at: usize,
        context: &TypeContext,
        table: &Descriptor,
        ty: Type,
        token: u64,
        revision: u64,
    ) -> Result<()> {
        if self != Self::checked(self.path_count, self.operand_count, self.result_capacity)? {
            return Err(Error::InvalidShape);
        }
        if bytes.len() != self.bytes || at >= self.operand_count {
            return Err(Error::InvalidShape);
        }
        let kind = if context
            .capabilities_of(ty)
            .map_err(|_| Error::InvalidContext)?
            .copy
        {
            0
        } else if ty == Type::BufferI64
            || table.version == Version::OctetsV2
                && matches!(
                    context.definition_of(ty),
                    Ok(TypeDefinition::OwnedText | TypeDefinition::OwnedBytes)
                )
        {
            1
        } else if matches!(context.definition_of(ty), Ok(TypeDefinition::Record { .. })) {
            2
        } else {
            return Err(Error::UnsupportedDescriptor);
        };
        if (kind == 0 && (token != 0 || revision != 0)) || (kind == 1 && revision != 0) {
            return Err(Error::InvalidOperand);
        }
        let row = table.row(ty)?;
        let hash = context.hash_of(ty).map_err(|_| Error::InvalidContext)?;
        let hash_at = DESCRIPTOR_HEADER + row as usize * TYPE_ROW;
        if table.bytes[hash_at..hash_at + 32] != hash {
            return Err(Error::InvalidContext);
        }
        let at = self.operands + at * OPERAND_ROW;
        u32_at(bytes, at, kind);
        u32_at(bytes, at + 4, row);
        u64_at(bytes, at + 8, token);
        u64_at(bytes, at + 16, revision);
        Ok(())
    }
    pub(crate) fn llvm_entry_alloca(self) -> String {
        format!("%partial_scratch = alloca [{} x i8], align 8\n", self.bytes)
    }
}
pub(crate) fn llvm_wire_declarations() -> &'static str {
    "%khan_partial_txn_header = type { i32, i16, i16, i32, i32, i64, i32, i32, i64, i64, i32, i32, i32, i32, i32, i32, i64, i64, i64, i64, i32, i32, i64, i64 }\n%khan_partial_operand = type { i32, i32, i64, i64 }\n%khan_partial_result = type { i32, i32, i64, i64, i64 }\ndeclare i64 @khan_partial_types_register_v1(ptr, i64)\ndeclare void @khan_partial_owner_txn_v1(ptr, i64)\n"
}

pub(crate) fn llvm_wasm_wire_declarations() -> &'static str {
    "%khan_partial_txn_header = type { i32, i16, i16, i32, i32, i64, i32, i32, i64, i64, i32, i32, i32, i32, i32, i32, i64, i64, i64, i64, i32, i32, i64, i64 }\n%khan_partial_operand = type { i32, i32, i64, i64 }\n%khan_partial_result = type { i32, i32, i64, i64, i64 }\ndeclare void @khan_partial_owner_txn_v1(ptr, i64)\n"
}

#[cfg(test)]
mod pointer_tests {
    use super::*;
    #[test]
    fn checked_scratch_range_rejects_wrap_alignment_and_stale_memory_size() {
        assert_eq!(
            Target::NativeLittle64.check_scratch_address(u64::MAX - 7, 128, None),
            Err(Error::InvalidShape)
        );
        assert_eq!(
            Target::WasmMvp32.check_scratch_address(8, 128, Some(136)),
            Ok(())
        );
        assert_eq!(
            Target::WasmMvp32.check_scratch_address(8, 128, Some(135)),
            Err(Error::InvalidShape)
        );
        assert_eq!(
            Target::WasmMvp32.check_scratch_address(9, 128, Some(512)),
            Err(Error::InvalidShape)
        );
        assert_eq!(
            Target::WasmMvp32.check_scratch_address(0, 128, None),
            Err(Error::UnsupportedTarget)
        );
    }
}
#[cfg(test)]
mod octet_v2_tests {
    use super::*;
    #[test]
    fn v1_rejects_new_leaf_families_and_v2_encodes_exact_rows() {
        let mut raw = crate::type_context::RawTypeTable::legacy();
        raw.types
            .extend([TypeDefinition::OwnedText, TypeDefinition::OwnedBytes]);
        let context = TypeContext::validate(&raw, &Default::default()).unwrap();
        assert!(Descriptor::build(&context).is_err());
        let descriptor = Descriptor::build_octets_v2(&context).unwrap();
        assert_eq!(&descriptor.bytes[..6], &[0x4b, 0x50, 0x54, 0x32, 2, 0]);
        for (ty, kind) in [(Type::Defined(6), 2u32), (Type::Defined(7), 3)] {
            let at = 64 + descriptor.row(ty).unwrap() as usize * 48;
            assert_eq!(
                &descriptor.bytes[at + 32..at + 48],
                &[kind.to_le_bytes(), [0; 4], [0; 4], [0; 4]].concat()
            );
            let physical =
                PhysicalLayouts::build_for(&context, Target::NativeLittle64, Version::OctetsV2)
                    .unwrap()
                    .rows[match ty {
                    Type::Defined(n) => n,
                    _ => unreachable!(),
                }];
            assert_eq!(
                (
                    physical.bytes,
                    physical.alignment,
                    physical.roots,
                    physical.leaves
                ),
                (8, 8, 0, 1)
            );
        }
        assert_eq!(descriptor.digest, layout_digest(&descriptor.bytes).unwrap());
        let mut changed = descriptor.bytes.clone();
        let at = 64 + descriptor.row(Type::Defined(6)).unwrap() as usize * 48;
        changed[at + 32] = 3;
        assert_ne!(descriptor.digest, layout_digest(&changed).unwrap());
    }
    #[test]
    fn version_two_requests_keep_old_requests_byte_exact_and_type_leaf_operands() {
        let mut raw = crate::type_context::RawTypeTable::legacy();
        raw.types
            .extend([TypeDefinition::OwnedText, TypeDefinition::OwnedBytes]);
        let context = TypeContext::validate(&raw, &Default::default()).unwrap();
        let descriptor = Descriptor::build_octets_v2(&context).unwrap();
        let scratch = Scratch::checked(1, 1, 1).unwrap();
        let old = scratch.template(Opcode::Init, 0, &[0]).unwrap();
        let mut new = scratch
            .template_for(Opcode::Init, 0, &[0], Version::OctetsV2)
            .unwrap();
        assert_eq!(&old[..6], &[0x4b, 0x50, 0x58, 0x31, 1, 0]);
        assert_eq!(&new[..6], &[0x4b, 0x50, 0x58, 0x32, 2, 0]);
        assert_eq!(&old[6..], &new[6..]);
        scratch
            .operand(&mut new, 0, &context, &descriptor, Type::Defined(6), 17, 0)
            .unwrap();
        assert_eq!(
            &new[scratch.operands..scratch.operands + 4],
            &1u32.to_le_bytes()
        );
        assert_eq!(
            &new[scratch.operands + 4..scratch.operands + 8],
            &descriptor.row(Type::Defined(6)).unwrap().to_le_bytes()
        );
        assert!(
            scratch
                .operand(&mut new, 0, &context, &descriptor, Type::Defined(6), 17, 1)
                .is_err()
        );
    }
    #[test]
    fn valid_raw_shared_contexts_cannot_supply_any_existing_storage_contract() {
        for definition in [
            TypeDefinition::LocalShared { payload: 0 },
            TypeDefinition::LocalWeak { payload: 0 },
            TypeDefinition::AtomicShared { payload: 0 },
            TypeDefinition::AtomicWeak { payload: 0 },
            TypeDefinition::LocalUpgrade { payload: 0 },
            TypeDefinition::AtomicUpgrade { payload: 0 },
            TypeDefinition::LocalUnwrap { payload: 0 },
            TypeDefinition::AtomicUnwrap { payload: 0 },
        ] {
            let mut raw = crate::type_context::RawTypeTable::legacy();
            raw.types.push(definition);
            let context = TypeContext::validate(&raw, &Default::default()).unwrap();
            for version in [Version::RecordsV1, Version::OctetsV2] {
                assert!(matches!(
                    Descriptor::build_for(&context, version),
                    Err(Error::UnsupportedDescriptor)
                ));
                assert!(matches!(
                    PhysicalLayouts::build_for(&context, Target::WasmMvp32, version),
                    Err(Error::UnsupportedDescriptor)
                ));
                assert_eq!(
                    llvm_type_for(&context, Type::I64, version),
                    Err(Error::UnsupportedDescriptor)
                );
            }
            assert_eq!(
                llvm_payload_path(&context, Type::I64, &[]),
                Err(Error::UnsupportedDescriptor)
            );
        }
    }
}
