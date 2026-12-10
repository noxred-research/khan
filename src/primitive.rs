//! Reviewed builtin spellings and operand provenance transfers.
//! Type/capability constraints stay in the shared inference engine. These
//! descriptors describe stack movement, never resource ownership permission.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Primitive {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Shl,
    Shr,
    BitAnd,
    BitOr,
    BitXor,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Dup,
    Swap,
    Drop,
    Over,
    Rot,
    And,
    Or,
    Not,
    Neg,
    Print,
    Println,
    CastI32,
    CastI64,
    CastF32,
    CastF64,
    BufferNew,
    BufferLen,
    BufferGet,
    BufferSet,
    BufferDrop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Output {
    /// Original input index, ordered from the bottom required operand upward.
    Input(u8),
    Scalar,
    BufferOwner,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StackTransfer {
    pub(crate) inputs: u8,
    pub(crate) outputs: &'static [Output],
}

impl Primitive {
    pub(crate) fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "+" => Self::Add,
            "-" => Self::Sub,
            "*" => Self::Mul,
            "/" => Self::Div,
            "%" => Self::Rem,
            "<<" => Self::Shl,
            ">>" => Self::Shr,
            "&" => Self::BitAnd,
            "|" => Self::BitOr,
            "^" => Self::BitXor,
            "==" => Self::Eq,
            "!=" => Self::Ne,
            "<" => Self::Lt,
            "<=" => Self::Le,
            ">" => Self::Gt,
            ">=" => Self::Ge,
            "dup" => Self::Dup,
            "swap" => Self::Swap,
            "drop" => Self::Drop,
            "over" => Self::Over,
            "rot" => Self::Rot,
            "and" => Self::And,
            "or" => Self::Or,
            "not" => Self::Not,
            "neg" => Self::Neg,
            "print" => Self::Print,
            "println" => Self::Println,
            "i32.cast" => Self::CastI32,
            "i64.cast" => Self::CastI64,
            "f32.cast" => Self::CastF32,
            "f64.cast" => Self::CastF64,
            "buffer.new" => Self::BufferNew,
            "buffer.len" => Self::BufferLen,
            "buffer.get" => Self::BufferGet,
            "buffer.set" => Self::BufferSet,
            "buffer.drop" => Self::BufferDrop,
            _ => return None,
        })
    }

    pub(crate) fn transfer(self) -> StackTransfer {
        use Output::{BufferOwner, Input, Scalar};
        let (inputs, outputs): (_, &'static [Output]) = match self {
            Self::Dup => (1, &[Input(0), Input(0)]),
            Self::Swap => (2, &[Input(1), Input(0)]),
            Self::Over => (2, &[Input(0), Input(1), Input(0)]),
            Self::Rot => (3, &[Input(1), Input(2), Input(0)]),
            Self::Drop | Self::Print | Self::Println | Self::BufferDrop => (1, &[]),
            Self::BufferNew => (1, &[BufferOwner]),
            Self::BufferSet => (3, &[]),
            Self::BufferGet => (2, &[Scalar]),
            Self::Not
            | Self::Neg
            | Self::CastI32
            | Self::CastI64
            | Self::CastF32
            | Self::CastF64
            | Self::BufferLen => (1, &[Scalar]),
            Self::Add
            | Self::Sub
            | Self::Mul
            | Self::Div
            | Self::Rem
            | Self::Shl
            | Self::Shr
            | Self::BitAnd
            | Self::BitOr
            | Self::BitXor
            | Self::Eq
            | Self::Ne
            | Self::Lt
            | Self::Le
            | Self::Gt
            | Self::Ge
            | Self::And
            | Self::Or => (2, &[Scalar]),
        };
        StackTransfer { inputs, outputs }
    }
}
