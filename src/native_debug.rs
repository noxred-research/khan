//! Compiler-private implementation of scalar-dwarf-native-v1.
use crate::{
    CheckedProgram, Diagnostic, Span,
    ast::{self, Type},
    kir,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub(super) const MAX_LOGICAL_IR_BYTES: usize = 67_108_864;
const MAX_SOURCE_BYTES: usize = 1_048_576;
const MAX_LINE_STARTS: usize = 131_072;
const MAX_METADATA_NODES: usize = 32_768;
const MAX_METADATA_BYTES: usize = 8_388_608;
const MAX_SOURCE_NODES: usize = 16_384;

fn error(message: &str) -> Diagnostic {
    Diagnostic::new("ND001", message, Span::default())
}
fn budget() -> Diagnostic {
    Diagnostic::new(
        "ND900",
        "native debug logical allocation budget exhausted",
        Span::default(),
    )
}
pub(super) fn validate_source(
    program: &CheckedProgram,
    source: &str,
    basename: &str,
) -> Result<(), Diagnostic> {
    super::reject_cpu_checked(program)?;
    if source.len() > MAX_SOURCE_BYTES {
        return Err(budget());
    }
    if program.profile() != crate::check::LanguageProfile::Legacy {
        return Err(error(
            "scalar-dwarf-native-v1 requires the standalone Legacy profile",
        ));
    }
    if basename.is_empty()
        || basename.len() > 255
        || matches!(basename, "." | "..")
        || !basename
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
    {
        return Err(error(
            "native debug source identity requires a sanitized relative basename",
        ));
    }
    let witness = program
        .source_witness()
        .ok_or_else(|| error("native debug requires original compiler-owned source witness"))?;
    let mut units = witness.raw_sources();
    let unit = units
        .next()
        .ok_or_else(|| error("native debug source witness is missing"))?;
    if witness.root_id().is_some()
        || units.next().is_some()
        || !unit.routes().is_empty()
        || unit.source_id().is_some()
        || unit.text().as_bytes() != source.as_bytes()
    {
        return Err(error(
            "native debug source bytes must exactly match the standalone source witness",
        ));
    }
    for function in &program.program().functions {
        if function.kind == ast::FunctionKind::ExternC {
            return Err(error(
                "native debug grants no C import or wrapper authority",
            ));
        }
        let declaration = witness
            .declaration(&function.name)
            .ok_or_else(|| error("native debug function has no original declaration witness"))?;
        if declaration.original_name() != function.name
            || declaration.virtual_span() != function.span
        {
            return Err(error(
                "native debug function does not match its original source declaration",
            ));
        }
    }
    Ok(())
}

// LLVM strings escape UTF-8 bytes, not Unicode scalars. No host paths enter them.
fn quoted(text: &str) -> String {
    let mut result = String::with_capacity(text.len() * 3 + 2);
    result.push('"');
    for byte in text.bytes() {
        if byte.is_ascii_graphic() && !matches!(byte, b'"' | b'\\') || byte == b' ' {
            result.push(byte as char);
        } else {
            use std::fmt::Write;
            write!(result, "\\{byte:02X}").unwrap();
        }
    }
    result.push('"');
    result
}

// DWARF v5 specifies an MD5 file-table field. This checksum is only debugger
// identity, never authorization: exact witness bytes and SHA-256 remain the
// contract authority. Padding uses a fixed stack buffer, not a source copy.
fn dwarf_md5(source: &[u8]) -> String {
    const SHIFTS: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];
    let mut state = [0x67452301u32, 0xefcdab89, 0x98badcfe, 0x10325476];
    let mut compress = |chunk: &[u8]| {
        let mut words = [0u32; 16];
        for (word, bytes) in words.iter_mut().zip(chunk.as_chunks::<4>().0) {
            *word = u32::from_le_bytes(*bytes);
        }
        let [mut a, mut b, mut c, mut d] = state;
        for index in 0..64 {
            let (f, g) = match index {
                0..16 => ((b & c) | (!b & d), index),
                16..32 => ((d & b) | (!d & c), (5 * index + 1) % 16),
                32..48 => (b ^ c ^ d, (3 * index + 5) % 16),
                _ => (c ^ (b | !d), (7 * index) % 16),
            };
            let next = b.wrapping_add(
                a.wrapping_add(f)
                    .wrapping_add(K[index])
                    .wrapping_add(words[g])
                    .rotate_left(SHIFTS[index]),
            );
            a = d;
            d = c;
            c = b;
            b = next;
        }
        for (state, value) in state.iter_mut().zip([a, b, c, d]) {
            *state = state.wrapping_add(value);
        }
    };
    let (blocks, remainder) = source.as_chunks::<64>();
    for chunk in blocks {
        compress(chunk);
    }
    let mut padding = [0u8; 128];
    padding[..remainder.len()].copy_from_slice(remainder);
    padding[remainder.len()] = 0x80;
    let length = if remainder.len() < 56 { 64 } else { 128 };
    padding[length - 8..length].copy_from_slice(&((source.len() as u64) * 8).to_le_bytes());
    for chunk in padding[..length].as_chunks::<64>().0 {
        compress(chunk);
    }
    let mut result = String::with_capacity(32);
    for byte in state.into_iter().flat_map(u32::to_le_bytes) {
        use std::fmt::Write;
        write!(result, "{byte:02x}").unwrap();
    }
    result
}

struct Parameter {
    variable: usize,
    location: usize,
    ty: Type,
    argument: usize,
}
struct Local {
    variable: usize,
    location: usize,
    value: kir::Value,
    producer: Option<Span>,
    binding: Span,
    scope: Span,
}
struct Scope {
    span: Span,
    metadata: usize,
}
struct Function {
    subprogram: usize,
    span: Span,
    scopes: Vec<Scope>,
    parameters: Vec<Parameter>,
    locals: Vec<Local>,
}
struct Binding<'a> {
    name: &'a str,
    span: Span,
    producer: Option<Span>,
    scope: usize,
}

pub(super) struct DebugInfo<'a> {
    source: &'a str,
    line_starts: Vec<usize>,
    metadata: String,
    nodes: usize,
    functions: Vec<Function>,
    locations: BTreeMap<(usize, usize, usize), usize>,
    source_hash: String,
    basename: &'a str,
}

impl<'a> DebugInfo<'a> {
    pub(super) fn new(
        checked: &CheckedProgram,
        kir: &kir::VerifiedProgram,
        source: &'a str,
        basename: &'a str,
    ) -> Result<Self, Diagnostic> {
        super::reject_cpu_checked(checked)?;
        super::reject_cpu_verified(kir)?;
        // Reserve logical expansion before line indices, metadata, names, or
        // native normalization allocate. Scalar signatures and identifiers are
        // bounded here so 16 KiB per instruction/block is conservative.
        if kir.program().functions.len() > 1024 {
            return Err(budget());
        }
        let mut logical_bytes = 8192usize;
        let mut metadata_bytes = 4096usize;
        let mut nodes = 16usize;
        let mut source_nodes = 0usize;
        for function in &kir.program().functions {
            if function.outputs.len() > 1 {
                return Err(error(
                    "native debug supports zero or one scalar return; multi-output native ABI has no debug contract",
                ));
            }
            if function.name.len() > 128 || function.inputs.len() + function.outputs.len() > 32 {
                return Err(budget());
            }
            if !function
                .inputs
                .iter()
                .chain(&function.outputs)
                .all(|ty| ty.is_scalar())
            {
                return Err(error("native debug supports scalar-only functions"));
            }
            logical_bytes = logical_bytes.checked_add(4096).ok_or_else(budget)?;
            metadata_bytes = metadata_bytes
                .checked_add(2048 + function.name.len() * 6)
                .ok_or_else(budget)?;
            nodes = nodes
                .checked_add(4 + function.inputs.len())
                .ok_or_else(budget)?;
            let mut named_values = 0usize;
            for names in function.source_names.values() {
                named_values = named_values.checked_add(names.len()).ok_or_else(budget)?;
                for name in names {
                    if name.len() > 128 {
                        return Err(budget());
                    }
                    metadata_bytes = metadata_bytes
                        .checked_add(1024 + name.len() * 6)
                        .ok_or_else(budget)?;
                    nodes = nodes.checked_add(3).ok_or_else(budget)?;
                }
            }
            let instructions = function
                .blocks
                .iter()
                .try_fold(0usize, |sum, block| {
                    sum.checked_add(block.instructions.len())
                })
                .ok_or_else(budget)?;
            // Every name could conservatively need one record per instruction.
            // Reserve this cross-product before rendering alias consumers, so
            // a many-alias source cannot expand beyond the shared LLVM bound.
            let records = named_values
                .checked_mul(instructions)
                .and_then(|n| n.checked_mul(128))
                .ok_or_else(budget)?;
            logical_bytes = logical_bytes.checked_add(records).ok_or_else(budget)?;
            for block in &function.blocks {
                logical_bytes = logical_bytes
                    .checked_add(16_384 + block.parameters.len() * 256)
                    .ok_or_else(budget)?;
                if block.parameters.iter().any(|v| !v.ty.is_scalar()) {
                    return Err(error("native debug supports scalar SSA values only"));
                }
                if block.parameters.iter().any(|v| v.id.0 > 65_536) {
                    return Err(budget());
                }
                for instruction in &block.instructions {
                    if matches!(
                        instruction.kind,
                        kir::InstructionKind::SharedNew { .. }
                            | kir::InstructionKind::SharedRetain { .. }
                            | kir::InstructionKind::SharedDowngrade { .. }
                            | kir::InstructionKind::SharedUpgrade { .. }
                            | kir::InstructionKind::SharedUnwrap { .. }
                            | kir::InstructionKind::WeakEmpty { .. }
                            | kir::InstructionKind::WeakRetain { .. }
                            | kir::InstructionKind::SharedPayloadBorrow { .. }
                            | kir::InstructionKind::VariantPayloadBorrow { .. }
                            | kir::InstructionKind::SharedDrop { .. }
                    ) {
                        return Err(error(
                            "shared binding primitives have no admitted native debug contract",
                        ));
                    }
                    if !matches!(
                        instruction.kind,
                        kir::InstructionKind::Constant { .. }
                            | kir::InstructionKind::Binary { .. }
                            | kir::InstructionKind::Unary { .. }
                            | kir::InstructionKind::Cast { .. }
                            | kir::InstructionKind::Call { .. }
                            | kir::InstructionKind::Print { .. }
                    ) {
                        return Err(error(
                            "native debug grants no resource, aggregate, or foreign instruction authority",
                        ));
                    }
                    let outputs = instruction.kind.outputs();
                    let operands = instruction.kind.operands();
                    if outputs.iter().chain(&operands).any(|v| !v.ty.is_scalar()) {
                        return Err(error(
                            "native debug supports scalar SSA values and operands only",
                        ));
                    }
                    if outputs.iter().chain(&operands).any(|v| v.id.0 > 65_536) {
                        return Err(budget());
                    }
                    logical_bytes = logical_bytes.checked_add(16_384).ok_or_else(budget)?;
                    metadata_bytes = metadata_bytes.checked_add(512).ok_or_else(budget)?;
                    nodes = nodes.checked_add(1).ok_or_else(budget)?;
                }
                if matches!(
                    &block.terminator,
                    kir::Terminator::CpuInvoke { .. } | kir::Terminator::CpuFailure { .. }
                ) {
                    return Err(error("native debug grants no CPU failure-edge authority"));
                }
                if matches!(block.terminator, kir::Terminator::TagSwitch { .. }) {
                    return Err(error(
                        "native debug grants no resource or aggregate control-flow authority",
                    ));
                }
                for edge in block.terminator.edges() {
                    logical_bytes = logical_bytes
                        .checked_add(edge.arguments.len() * 256)
                        .ok_or_else(budget)?;
                }
                if let kir::Terminator::Branch {
                    then_edge,
                    else_edge,
                    ..
                } = &block.terminator
                    && then_edge.target == else_edge.target
                {
                    logical_bytes = logical_bytes.checked_add(32_768).ok_or_else(budget)?;
                }
            }
        }
        let mut pending = Vec::new();
        for function in &checked.program().functions {
            pending.push(&function.body);
        }
        while let Some(block) = pending.pop() {
            source_nodes = source_nodes.checked_add(block.len()).ok_or_else(budget)?;
            if source_nodes > MAX_SOURCE_NODES {
                return Err(budget());
            }
            nodes = nodes.checked_add(1).ok_or_else(budget)?;
            metadata_bytes = metadata_bytes.checked_add(256).ok_or_else(budget)?;
            for node in block {
                match &node.kind {
                    ast::NodeKind::If {
                        then_body,
                        else_body,
                    } => {
                        pending.push(then_body);
                        pending.push(else_body);
                    }
                    ast::NodeKind::While { condition, body } => {
                        pending.push(condition);
                        pending.push(body);
                    }
                    _ => {}
                }
            }
        }
        if nodes > MAX_METADATA_NODES
            || metadata_bytes > MAX_METADATA_BYTES
            || logical_bytes
                .checked_add(metadata_bytes)
                .is_none_or(|n| n > MAX_LOGICAL_IR_BYTES)
        {
            return Err(budget());
        }
        let line_count = source.bytes().filter(|b| *b == b'\n').count() + 1;
        if line_count > MAX_LINE_STARTS {
            return Err(budget());
        }
        let mut line_starts = Vec::with_capacity(line_count);
        line_starts.push(0);
        for (index, byte) in source.bytes().enumerate() {
            if byte == b'\n' {
                line_starts.push(index + 1);
            }
        }
        let source_hash = crate::digest::sha256_hex(source.as_bytes());
        let mut info = Self {
            source,
            line_starts,
            metadata: String::new(),
            nodes: 0,
            functions: Vec::new(),
            locations: BTreeMap::new(),
            source_hash,
            basename,
        };
        let file = info.node(format!(
            "!DIFile(filename: {}, directory: \".\", checksumkind: CSK_MD5, checksum: \"{}\")",
            quoted(basename),
            dwarf_md5(source.as_bytes())
        ))?;
        // DW_LANG_C_plus_plus is an explicit debugger compatibility carrier,
        // NOT Khan's source-language identity. GDB's C/unknown-language symbols
        // search by linkage names, whereas C++ preserves DW_AT_name alongside
        // DW_AT_linkage_name. The producer identifies the actual language.
        // Omit accelerator tables: GDB builds its own index from complete DIEs.
        let cu = info.node(format!("distinct !DICompileUnit(language: DW_LANG_C_plus_plus, file: !{file}, producer: \"Khan scalar-dwarf-native-v1 sourceLanguage:Khan debugNameCarrier:C++ sourceHash:{}\", isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug, nameTableKind: None)", info.source_hash))?;
        let dwarf = info.node("!{i32 2, !\"Dwarf Version\", i32 5}".into())?;
        let version = info.node("!{i32 2, !\"Debug Info Version\", i32 3}".into())?;
        let types = [Type::I64, Type::I32, Type::Bool, Type::F32, Type::F64]
            .into_iter()
            .map(|ty| {
                let (bits, encoding) = match ty {
                    Type::I64 => (64, "DW_ATE_signed"),
                    Type::I32 => (32, "DW_ATE_signed"),
                    Type::Bool => (8, "DW_ATE_boolean"),
                    Type::F32 => (32, "DW_ATE_float"),
                    Type::F64 => (64, "DW_ATE_float"),
                    _ => unreachable!(),
                };
                info.node(format!(
                    "!DIBasicType(name: \"{ty}\", size: {bits}, encoding: {encoding})"
                ))
                .map(|id| (ty, id))
            })
            .collect::<Result<BTreeMap<_, _>, _>>()?;
        info.metadata.push_str(&format!(
            "!llvm.dbg.cu = !{{!{cu}}}\n!llvm.module.flags = !{{!{dwarf}, !{version}}}\n"
        ));
        for function in &kir.program().functions {
            let ast = checked
                .program()
                .functions
                .iter()
                .find(|f| f.name == function.name)
                .ok_or_else(|| error("native debug lost original function identity"))?;
            let (line, _) = info.position(ast.span)?;
            let mut signature = vec![if function.outputs.len() == 1 {
                format!("!{}", types[&super::data_sort(function.outputs[0])?])
            } else {
                "null".into()
            }];
            for &sort in &function.inputs {
                signature.push(format!("!{}", types[&super::data_sort(sort)?]));
            }
            let tuple = info.node(format!("!{{{}}}", signature.join(", ")))?;
            let subroutine = info.node(format!("!DISubroutineType(types: !{tuple})"))?;
            let linkage = super::symbol(&function.name);
            let subprogram = info.node(format!("distinct !DISubprogram(name: {}, linkageName: {}, scope: !{file}, file: !{file}, line: {line}, type: !{subroutine}, scopeLine: {line}, spFlags: DISPFlagDefinition, unit: !{cu})", quoted(&ast.name), quoted(linkage.strip_prefix('@').unwrap())))?;
            let mut prepared = Function {
                subprogram,
                span: ast.span,
                scopes: Vec::new(),
                parameters: Vec::new(),
                locals: Vec::new(),
            };
            let mut bindings = Vec::new();
            info.bindings(
                &ast.body,
                subprogram,
                file,
                &mut prepared.scopes,
                &mut bindings,
            )?;
            let mut counts = BTreeMap::new();
            for binding in &bindings {
                *counts.entry(binding.name).or_insert(0usize) += 1;
            }
            for parameter in &ast.params {
                *counts.entry(parameter.name.as_str()).or_insert(0usize) += 1;
            }
            let mut named_definitions = BTreeMap::new();
            for value in &function.blocks[function.entry.0].parameters {
                if let Some(names) = function.source_names.get(&value.id) {
                    for name in names {
                        named_definitions.insert(name.as_str(), Some((*value, None)));
                    }
                }
            }
            for instruction in function.blocks.iter().flat_map(|b| &b.instructions) {
                for value in instruction.kind.outputs() {
                    if let Some(names) = function.source_names.get(&value.id) {
                        for name in names {
                            named_definitions
                                .entry(name.as_str())
                                .and_modify(|definition| *definition = None)
                                .or_insert(Some((value, Some(instruction.span))));
                        }
                    }
                }
            }
            for (argument, parameter) in ast.params.iter().enumerate() {
                let value = function.blocks[function.entry.0].parameters[argument];
                if !function
                    .source_names
                    .get(&value.id)
                    .is_some_and(|names| names.contains(&parameter.name))
                {
                    return Err(error(
                        "native debug parameter is not bound to its actual argument SSA",
                    ));
                }
                let (line, column) = info.position(parameter.span)?;
                let variable = info.node(format!("!DILocalVariable(name: {}, arg: {}, scope: !{subprogram}, file: !{file}, line: {line}, type: !{})", quoted(&parameter.name), argument + 1, types[&super::data_sort(parameter.ty)?]))?;
                let location = info.node(format!(
                    "!DILocation(line: {line}, column: {column}, scope: !{subprogram})"
                ))?;
                prepared.parameters.push(Parameter {
                    variable,
                    location,
                    ty: super::data_sort(parameter.ty)?,
                    argument,
                });
            }
            // A raw ValueId/name catalogue does not prove a lexical binding.
            // Admit only unique original lets bound to an exact definition.
            // Non-immediate/alias definitions need a real scalar SSA consumer
            // after the binding in its lexical scope; dominance is then verified
            // by KIR's operand contract, rather than guessed from source order.
            for binding in bindings {
                if counts[binding.name] != 1 {
                    continue;
                }
                let Some(Some((value, definition_span))) = named_definitions.get(binding.name)
                else {
                    continue;
                };
                let producer = binding
                    .producer
                    .filter(|span| Some(*span) == *definition_span);
                let value = *value;
                let (line, column) = info.position(binding.span)?;
                let variable = info.node(format!("!DILocalVariable(name: {}, scope: !{}, file: !{file}, line: {line}, type: !{})", quoted(binding.name), binding.scope, types[&super::data_sort(value.ty)?]))?;
                let location = info.node(format!(
                    "!DILocation(line: {line}, column: {column}, scope: !{})",
                    binding.scope
                ))?;
                let scope = prepared
                    .scopes
                    .iter()
                    .find(|scope| scope.metadata == binding.scope)
                    .map(|scope| scope.span)
                    .unwrap_or(ast.span);
                prepared.locals.push(Local {
                    variable,
                    location,
                    value,
                    producer,
                    binding: binding.span,
                    scope,
                });
            }
            info.functions.push(prepared);
        }
        Ok(info)
    }

    fn node(&mut self, body: String) -> Result<usize, Diagnostic> {
        if self.nodes >= MAX_METADATA_NODES
            || self
                .metadata
                .len()
                .checked_add(body.len() + 32)
                .is_none_or(|n| n > MAX_METADATA_BYTES)
        {
            return Err(budget());
        }
        let id = self.nodes;
        self.nodes += 1;
        use std::fmt::Write;
        writeln!(self.metadata, "!{id} = {body}").unwrap();
        Ok(id)
    }

    fn position(&self, span: Span) -> Result<(usize, usize), Diagnostic> {
        if span.start > span.end
            || span.end > self.source.len()
            || !self.source.is_char_boundary(span.start)
            || !self.source.is_char_boundary(span.end)
        {
            return Err(error("native debug span is outside original UTF-8 source"));
        }
        let row = self
            .line_starts
            .partition_point(|start| *start <= span.start)
            - 1;
        // DWARF columns are explicitly 1-based UTF-8 byte columns. No scalar-
        // or UTF-16-column claim; CR is a byte and LF starts the next line.
        let column = span.start - self.line_starts[row] + 1;
        if column > 65_535 {
            return Err(budget());
        }
        Ok((row + 1, column))
    }

    fn bindings<'b>(
        &mut self,
        block: &'b ast::Block,
        parent: usize,
        file: usize,
        scopes: &mut Vec<Scope>,
        bindings: &mut Vec<Binding<'b>>,
    ) -> Result<(), Diagnostic> {
        let mut pending = vec![(block, parent, false)];
        while let Some((block, parent, nested)) = pending.pop() {
            let scope = if nested && !block.is_empty() {
                let span = Span {
                    start: block.first().unwrap().span.start,
                    end: block.last().unwrap().span.end,
                };
                let (line, column) = self.position(span)?;
                let metadata = self.node(format!("distinct !DILexicalBlock(scope: !{parent}, file: !{file}, line: {line}, column: {column})"))?;
                scopes.push(Scope { span, metadata });
                metadata
            } else {
                parent
            };
            for (index, node) in block.iter().enumerate() {
                match &node.kind {
                    ast::NodeKind::Let(name) => bindings.push(Binding {
                        name,
                        span: node.span,
                        producer: index.checked_sub(1).map(|index| block[index].span),
                        scope,
                    }),
                    ast::NodeKind::If {
                        then_body,
                        else_body,
                    } => {
                        pending.push((else_body, scope, true));
                        pending.push((then_body, scope, true));
                    }
                    ast::NodeKind::While { condition, body } => {
                        pending.push((body, scope, true));
                        pending.push((condition, scope, true));
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    pub(super) fn subprogram(&self, function: usize) -> usize {
        self.functions[function].subprogram
    }
    pub(super) fn location(&mut self, function: usize, span: Span) -> Result<usize, Diagnostic> {
        if let Some(id) = self.locations.get(&(function, span.start, span.end)) {
            return Ok(*id);
        }
        let f = &self.functions[function];
        if span.start < f.span.start || span.end > f.span.end {
            return Err(error(
                "native debug instruction span escapes its original function",
            ));
        }
        let scope = f
            .scopes
            .iter()
            .rfind(|s| s.span.start <= span.start && span.end <= s.span.end)
            .map(|s| s.metadata)
            .unwrap_or(f.subprogram);
        let (line, column) = self.position(span)?;
        let id = self.node(format!(
            "!DILocation(line: {line}, column: {column}, scope: !{scope})"
        ))?;
        self.locations.insert((function, span.start, span.end), id);
        Ok(id)
    }

    pub(super) fn emit_parameters(
        &self,
        text: &mut String,
        function: usize,
    ) -> Result<(), Diagnostic> {
        for p in &self.functions[function].parameters {
            use std::fmt::Write;
            writeln!(
                text,
                "  #dbg_value({} %arg{}, !{}, !DIExpression(), !{})",
                super::scalar_ty(p.ty),
                p.argument,
                p.variable,
                p.location
            )
            .unwrap();
        }
        if text.len() > MAX_LOGICAL_IR_BYTES {
            return Err(budget());
        }
        Ok(())
    }
    pub(super) fn emit_locals(
        &self,
        text: &mut String,
        function: usize,
        instruction: &kir::Instruction,
    ) -> Result<(), Diagnostic> {
        let outputs = instruction.kind.outputs();
        for local in &self.functions[function].locals {
            if local.producer == Some(instruction.span) && outputs.contains(&local.value) {
                use std::fmt::Write;
                writeln!(
                    text,
                    "  #dbg_value({} %v{}, !{}, !DIExpression(), !{})",
                    super::scalar_ty(super::data_sort(local.value.ty)?),
                    local.value.id.0,
                    local.variable,
                    local.location
                )
                .unwrap();
            }
        }
        if text.len() > MAX_LOGICAL_IR_BYTES {
            return Err(budget());
        }
        Ok(())
    }
    pub(super) fn emit_operand_locals(
        &self,
        text: &mut String,
        function: usize,
        instruction: &kir::Instruction,
    ) -> Result<(), Diagnostic> {
        let operands = instruction.kind.operands();
        for local in &self.functions[function].locals {
            if local.producer.is_none()
                && local.binding.end <= instruction.span.start
                && local.scope.start <= instruction.span.start
                && instruction.span.end <= local.scope.end
                && operands.contains(&local.value)
            {
                use std::fmt::Write;
                writeln!(
                    text,
                    "  #dbg_value({} %v{}, !{}, !DIExpression(), !{})",
                    super::scalar_ty(super::data_sort(local.value.ty)?),
                    local.value.id.0,
                    local.variable,
                    local.location
                )
                .unwrap();
            }
        }
        if text.len() > MAX_LOGICAL_IR_BYTES {
            return Err(budget());
        }
        Ok(())
    }
    pub(super) fn finish(&self, text: &mut String) -> Result<(), Diagnostic> {
        if text
            .len()
            .checked_add(self.metadata.len() + 1024)
            .is_none_or(|n| n > MAX_LOGICAL_IR_BYTES)
        {
            return Err(budget());
        }
        text.push_str(&self.metadata);
        let mut digest = Sha256::new();
        digest.update(b"KHAN-SCALAR-DWARF-NATIVE-V1\0");
        digest.update((self.basename.len() as u64).to_le_bytes());
        digest.update(self.basename.as_bytes());
        digest.update(self.source.as_bytes());
        digest.update(text.as_bytes());
        let mut contract_hash = String::with_capacity(64);
        for byte in digest.finalize() {
            use std::fmt::Write;
            write!(contract_hash, "{byte:02x}").unwrap();
        }
        text.push_str(&format!(
            "; private scalar-dwarf-native-v1 sourceHash {} debugContractHash {contract_hash}\n",
            self.source_hash
        ));
        Ok(())
    }
}
