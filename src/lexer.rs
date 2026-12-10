use crate::source::{Diagnostic, Limits, Span};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Atom(String),
    Octets(crate::octets::Data),
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Semicolon,
    Arrow,
    StackArrow,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

pub fn lex(source: &str, limits: &Limits) -> Result<Vec<Token>, Diagnostic> {
    if source.len() > limits.max_source_bytes {
        return Err(Diagnostic::new(
            "E0001",
            "source byte limit exceeded",
            Span::new(0, source.len()),
        ));
    }
    let mut out = Vec::new();
    let mut cursor = 0;
    let mut literal_work = 0usize;
    while cursor < source.len() {
        let ch = source[cursor..].chars().next().expect("cursor in source");
        if ch.is_whitespace() {
            cursor += ch.len_utf8();
            continue;
        }
        if ch == '#' {
            cursor += source[cursor..].find('\n').unwrap_or(source.len() - cursor);
            continue;
        }
        let start = cursor;
        let kind = match ch {
            '"' | 'b' if ch == '"' || source[cursor..].starts_with("b\"") => {
                if out.len() >= limits.max_tokens {
                    return Err(Diagnostic::new(
                        "E0003",
                        "token limit exceeded",
                        Span::new(start, start + 1),
                    ));
                }
                let (data, end) = crate::octets::decode_literal(
                    source,
                    start,
                    limits.max_steps.saturating_sub(literal_work),
                )?;
                literal_work = literal_work.checked_add(end - start).ok_or_else(|| {
                    Diagnostic::new("TX002", "literal work overflow", Span::new(start, end))
                })?;
                cursor = end;
                TokenKind::Octets(data)
            }
            '-' if source[cursor..].starts_with("->") => {
                cursor += 2;
                TokenKind::Arrow
            }
            '-' if source[cursor..].starts_with("--") => {
                cursor += 2;
                TokenKind::StackArrow
            }
            '(' => TokenKind::LParen,
            ')' => TokenKind::RParen,
            '{' => TokenKind::LBrace,
            '}' => TokenKind::RBrace,
            '[' => TokenKind::LBracket,
            ']' => TokenKind::RBracket,
            ',' => TokenKind::Comma,
            ';' => TokenKind::Semicolon,
            _ => {
                while cursor < source.len() {
                    let c = source[cursor..].chars().next().expect("cursor in source");
                    if c.is_whitespace() || "(){}[],;#".contains(c) {
                        break;
                    }
                    if source[cursor..].starts_with("->") || source[cursor..].starts_with("--") {
                        break;
                    }
                    if !c.is_ascii() || c.is_ascii_control() {
                        return Err(Diagnostic::new(
                            "E0002",
                            "unsupported character in token",
                            Span::new(cursor, cursor + c.len_utf8()),
                        ));
                    }
                    cursor += c.len_utf8();
                }
                let atom = &source[start..cursor];
                if out.len() >= limits.max_tokens {
                    return Err(Diagnostic::new(
                        "E0003",
                        "token limit exceeded",
                        Span::new(start, cursor),
                    ));
                }
                match atom {
                    "->" => TokenKind::Arrow,
                    "--" => TokenKind::StackArrow,
                    _ => TokenKind::Atom(atom.to_owned()),
                }
            }
        };
        if cursor == start {
            cursor += ch.len_utf8();
        }
        if out.len() >= limits.max_tokens {
            return Err(Diagnostic::new(
                "E0003",
                "token limit exceeded",
                Span::new(start, cursor),
            ));
        }
        out.push(Token {
            kind,
            span: Span::new(start, cursor),
        });
    }
    Ok(out)
}

/// Reporting tokens never become executable source authority. A contaminated
/// atom is discarded in its entirety, rather than joining its ASCII pieces.
pub(crate) fn recover(
    source: &str,
    limits: &Limits,
    collector: &mut crate::diagnostics::Collector,
) -> Option<Vec<Token>> {
    if collector.halted() {
        return None;
    }
    if source.len() > limits.max_source_bytes {
        collector.push(Diagnostic::new(
            "E0001",
            "source byte limit exceeded",
            Span::new(0, source.len()),
        ));
        return None;
    }
    let mut out = Vec::new();
    let mut cursor = 0;
    while cursor < source.len() {
        let ch = source[cursor..].chars().next()?;
        if !collector.work(ch.len_utf8()) {
            return None;
        }
        if ch.is_whitespace() {
            cursor += ch.len_utf8();
            continue;
        }
        if ch == '#' {
            cursor += 1;
            while cursor < source.len() && source.as_bytes()[cursor] != b'\n' {
                let comment = source[cursor..].chars().next()?;
                if !collector.work(comment.len_utf8()) {
                    return None;
                }
                cursor += comment.len_utf8();
            }
            continue;
        }
        let start = cursor;
        if out.len() >= limits.max_tokens {
            collector.push(Diagnostic::new(
                "E0003",
                "token limit exceeded",
                Span::new(start, start + ch.len_utf8()),
            ));
            return None;
        }
        if ch == '"' || source[cursor..].starts_with("b\"") {
            let (data, end) = match crate::octets::decode_literal_metered(source, start, |cost| {
                collector.work(cost)
            }) {
                Ok(value) => value,
                Err(diagnostic) => {
                    collector.push(diagnostic);
                    return None;
                }
            };
            cursor = end;
            out.push(Token {
                kind: TokenKind::Octets(data),
                span: Span::new(start, end),
            });
            continue;
        }
        let kind = match ch {
            '-' if source[cursor..].starts_with("->") => {
                if !collector.work(1) {
                    return None;
                }
                cursor += 2;
                TokenKind::Arrow
            }
            '-' if source[cursor..].starts_with("--") => {
                if !collector.work(1) {
                    return None;
                }
                cursor += 2;
                TokenKind::StackArrow
            }
            '(' => {
                cursor += 1;
                TokenKind::LParen
            }
            ')' => {
                cursor += 1;
                TokenKind::RParen
            }
            '{' => {
                cursor += 1;
                TokenKind::LBrace
            }
            '}' => {
                cursor += 1;
                TokenKind::RBrace
            }
            '[' => {
                cursor += 1;
                TokenKind::LBracket
            }
            ']' => {
                cursor += 1;
                TokenKind::RBracket
            }
            ',' => {
                cursor += 1;
                TokenKind::Comma
            }
            ';' => {
                cursor += 1;
                TokenKind::Semicolon
            }
            _ => {
                let mut invalid = None;
                while cursor < source.len() {
                    let atom = source[cursor..].chars().next()?;
                    if atom.is_whitespace()
                        || "(){}[],;#".contains(atom)
                        || source[cursor..].starts_with("->")
                        || source[cursor..].starts_with("--")
                    {
                        break;
                    }
                    if cursor != start && !collector.work(atom.len_utf8()) {
                        return None;
                    }
                    if (!atom.is_ascii() || atom.is_ascii_control()) && invalid.is_none() {
                        invalid = Some(Span::new(cursor, cursor + atom.len_utf8()));
                    }
                    cursor += atom.len_utf8();
                }
                if let Some(span) = invalid {
                    if !collector.push(Diagnostic::new(
                        "E0002",
                        "unsupported character in token",
                        span,
                    )) {
                        return None;
                    }
                    continue;
                }
                if !collector.work(cursor - start) {
                    return None;
                }
                TokenKind::Atom(source[start..cursor].to_owned())
            }
        };
        if !collector.work(1) {
            return None;
        }
        out.push(Token {
            kind,
            span: Span::new(start, cursor),
        });
    }
    Some(out)
}
