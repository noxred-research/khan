//! Private text/bytes experiment. Constant payloads are never scalar Copy literals.
use crate::{
    ast::Type,
    source::{Diagnostic, Span},
    type_context::{TypeContext, TypeDefinition},
};
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Data {
    Text(String),
    Bytes(Vec<u8>),
}
impl Data {
    pub fn bytes(&self) -> &[u8] {
        match self {
            Self::Text(s) => s.as_bytes(),
            Self::Bytes(b) => b,
        }
    }
    pub fn is_text(&self) -> bool {
        matches!(self, Self::Text(_))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    TextLen,
    BytesLen,
    TextByte,
    BytesByte,
    TextScalars,
    TextScalar,
    TextCopy,
    BytesCopy,
    TextSlice,
    BytesSlice,
    Decode,
    Encode,
    TextPrint,
}
impl Operation {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "text.len" => Self::TextLen,
            "bytes.len" => Self::BytesLen,
            "text.byte" => Self::TextByte,
            "bytes.get" => Self::BytesByte,
            "text.scalars" => Self::TextScalars,
            "text.scalar" => Self::TextScalar,
            "text.copy" => Self::TextCopy,
            "bytes.copy" => Self::BytesCopy,
            "text.slice.copy" => Self::TextSlice,
            "bytes.slice.copy" => Self::BytesSlice,
            "bytes.decode" => Self::Decode,
            "text.encode" => Self::Encode,
            "text.print" => Self::TextPrint,
            _ => return None,
        })
    }
    pub fn text_input(self) -> bool {
        !matches!(
            self,
            Self::BytesLen | Self::BytesByte | Self::BytesCopy | Self::BytesSlice | Self::Decode
        )
    }
    pub fn indices(self) -> usize {
        match self {
            Self::TextByte | Self::BytesByte | Self::TextScalar => 1,
            Self::TextSlice | Self::BytesSlice => 2,
            _ => 0,
        }
    }
    pub fn output_text(self) -> Option<bool> {
        match self {
            Self::TextCopy | Self::TextSlice | Self::Decode => Some(true),
            Self::BytesCopy | Self::BytesSlice | Self::Encode => Some(false),
            _ => None,
        }
    }
    pub fn consumes(self) -> bool {
        matches!(self, Self::Decode | Self::Encode)
    }
    pub fn effects(self) -> crate::effects::EffectSet {
        use crate::effects::{Effect, EffectSet};
        let mut effects = EffectSet::singleton(Effect::Trap);
        if self.output_text().is_some() && !self.consumes() {
            effects.insert(Effect::Allocation);
        }
        if self == Self::TextPrint {
            effects.insert(Effect::HostIo);
        }
        effects
    }
    pub fn output_type(self, context: &TypeContext) -> Result<Option<Type>, Diagnostic> {
        if context.has_shared_descriptors() {
            return Err(Diagnostic::new(
                "TX001",
                "shared descriptors have no octet operation contract",
                Span::default(),
            ));
        }
        if self == Self::TextPrint {
            return Ok(None);
        }
        Ok(Some(match self.output_text() {
            Some(text) => find_type(context, text)?,
            None => Type::I64,
        }))
    }
}
pub fn matches_type(context: &TypeContext, ty: Type, text: bool) -> bool {
    !context.has_shared_descriptors()
        && matches!(
            (context.definition_of(ty), text),
            (Ok(TypeDefinition::OwnedText), true) | (Ok(TypeDefinition::OwnedBytes), false)
        )
}
pub fn find_type(context: &TypeContext, text: bool) -> Result<Type, Diagnostic> {
    if context.has_shared_descriptors() {
        return Err(Diagnostic::new(
            "TX001",
            "shared descriptors have no octet operation contract",
            Span::default(),
        ));
    }
    (0..context.len())
        .find_map(|n| {
            let ty = Type::Defined(n);
            matches_type(context, ty, text).then_some(ty)
        })
        .ok_or_else(|| Diagnostic::new("TX001", "text/bytes descriptor is absent", Span::default()))
}
pub fn decode_literal(
    source: &str,
    start: usize,
    max_work: usize,
) -> Result<(Data, usize), Diagnostic> {
    let mut used = 0usize;
    decode_literal_metered(source, start, |cost| {
        match used.checked_add(cost).filter(|n| *n <= max_work) {
            Some(next) => {
                used = next;
                true
            }
            None => false,
        }
    })
}
/// Charge each inspected source scalar/escape byte before advancing or growing.
/// The diagnostic collector passes its actual shared allowance here.
pub(crate) fn decode_literal_metered(
    source: &str,
    start: usize,
    mut work: impl FnMut(usize) -> bool,
) -> Result<(Data, usize), Diagnostic> {
    let tail = source.get(start..).ok_or_else(|| {
        Diagnostic::new(
            "TX002",
            "literal offset is outside a UTF-8 boundary",
            Span::default(),
        )
    })?;
    let fail = |end, msg| Diagnostic::new("TX002", msg, Span::new(start, end));
    let bytes_literal = tail.starts_with("b\"");
    let header = if bytes_literal {
        2
    } else if tail.starts_with('"') {
        1
    } else {
        return Err(fail(start, "literal requires an opening quote"));
    };
    if !work(header) {
        return Err(fail(start, "literal decoding work budget exceeded"));
    }
    let mut cursor = start + header;
    let mut out = Vec::new();
    fn next(
        source: &str,
        cursor: &mut usize,
        start: usize,
        work: &mut dyn FnMut(usize) -> bool,
    ) -> Result<char, Diagnostic> {
        let ch = source
            .get(*cursor..)
            .and_then(|s| s.chars().next())
            .ok_or_else(|| {
                Diagnostic::new(
                    "TX002",
                    "unterminated literal or escape",
                    Span::new(start, *cursor),
                )
            })?;
        if !work(ch.len_utf8()) {
            return Err(Diagnostic::new(
                "TX002",
                "literal decoding work budget exceeded",
                Span::new(start, *cursor),
            ));
        }
        *cursor += ch.len_utf8();
        Ok(ch)
    }
    loop {
        let ch = next(source, &mut cursor, start, &mut work)?;
        if ch == '"' {
            return Ok((
                if bytes_literal {
                    Data::Bytes(out)
                } else {
                    Data::Text(
                        String::from_utf8(out)
                            .map_err(|_| fail(cursor, "invalid UTF-8 text literal"))?,
                    )
                },
                cursor,
            ));
        }
        if ch.is_control() {
            return Err(fail(cursor, "unescaped control character in literal"));
        }
        let mut payload = [0; 4];
        let chunk: &[u8] = if ch == '\\' {
            let escaped = next(source, &mut cursor, start, &mut work)?;
            match escaped {
                '"' => b"\"",
                '\\' => b"\\",
                '0' => b"\0",
                'n' => b"\n",
                'r' => b"\r",
                't' => b"\t",
                'x' if bytes_literal => {
                    let mut value = 0u8;
                    for _ in 0..2 {
                        let digit = next(source, &mut cursor, start, &mut work)?;
                        let n = digit
                            .to_digit(16)
                            .filter(|_| digit.is_ascii())
                            .ok_or_else(|| fail(cursor, "invalid two-digit byte escape"))?;
                        value = (value << 4) | n as u8;
                    }
                    payload[0] = value;
                    &payload[..1]
                }
                'u' if !bytes_literal => {
                    if next(source, &mut cursor, start, &mut work)? != '{' {
                        return Err(fail(cursor, "Unicode escape requires braces"));
                    }
                    let mut value = 0u32;
                    let mut digits = 0;
                    loop {
                        let digit = next(source, &mut cursor, start, &mut work)?;
                        if digit == '}' {
                            break;
                        }
                        if digits == 6 {
                            return Err(fail(cursor, "Unicode scalar escape is too long"));
                        }
                        let n = digit
                            .to_digit(16)
                            .filter(|_| digit.is_ascii())
                            .ok_or_else(|| fail(cursor, "invalid Unicode scalar escape"))?;
                        value = (value << 4) | n;
                        digits += 1;
                    }
                    if digits == 0 {
                        return Err(fail(cursor, "empty Unicode scalar escape"));
                    }
                    char::from_u32(value)
                        .ok_or_else(|| fail(cursor, "Unicode escape is not a scalar"))?
                        .encode_utf8(&mut payload)
                        .as_bytes()
                }
                _ => return Err(fail(cursor, "unsupported literal escape")),
            }
        } else {
            if bytes_literal && !ch.is_ascii() {
                return Err(fail(cursor, "byte literals require ASCII or hex escapes"));
            }
            ch.encode_utf8(&mut payload).as_bytes()
        };
        // Vec's fallible geometric growth avoids a realloc/copy for every byte.
        out.try_reserve(chunk.len())
            .map_err(|_| fail(cursor, "literal allocation failed"))?;
        out.extend_from_slice(chunk);
    }
}

#[cfg(test)]
mod decoder_regressions {
    use super::*;
    use crate::test_allocator::{ALLOCATIONS, TRACK};
    fn allocations(f: impl FnOnce()) -> usize {
        ALLOCATIONS.with(|n| n.set(0));
        TRACK.with(|n| n.set(true));
        f();
        TRACK.with(|n| n.set(false));
        ALLOCATIONS.with(|n| n.get())
    }
    #[test]
    fn literal_growth_is_bounded_geometrically() {
        for length in [64, 1024, 16384] {
            let source = format!("\"{}\"", "a".repeat(length));
            let calls = allocations(|| {
                assert_eq!(
                    decode_literal(&source, 0, source.len())
                        .unwrap()
                        .0
                        .bytes()
                        .len(),
                    length
                );
            });
            assert!(
                calls <= 16,
                "{length} decoded bytes caused {calls} allocator calls"
            );
        }
    }
    #[test]
    fn public_literal_offsets_and_opening_delimiter_cannot_panic() {
        for (source, offset) in [("İ", 1), ("\"x\"", 20), ("abc", 0)] {
            let result = std::panic::catch_unwind(|| decode_literal(source, offset, 32));
            assert!(matches!(result, Ok(Err(_))));
        }
    }
    #[test]
    fn recovery_work_prevents_unbudgeted_literal_traversal_and_growth() {
        let source = format!("\"{}\"", "a".repeat(16384));
        let recovery = crate::diagnostics::RecoveryLimits {
            max_work: 8,
            ..Default::default()
        };
        let mut report = None;
        let calls = allocations(|| {
            report = Some(crate::diagnostics::analyze(
                &source,
                &Default::default(),
                crate::check::LanguageProfile::Legacy,
                &recovery,
            ));
        });
        let report = report.unwrap();
        assert!(report.truncated);
        assert!(report.work <= 8);
        assert!(
            calls <= 16,
            "eight work units caused {calls} allocator calls"
        );
    }
}
