use std::fmt;

use crate::span::Span;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PrimitiveKind {
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    Usize,
    F32,
    F64,
    Bool,
    Char,
    String,
    Void,
}

impl fmt::Display for PrimitiveKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            PrimitiveKind::I8 => "i8",
            PrimitiveKind::I16 => "i16",
            PrimitiveKind::I32 => "i32",
            PrimitiveKind::I64 => "i64",
            PrimitiveKind::U8 => "u8",
            PrimitiveKind::U16 => "u16",
            PrimitiveKind::U32 => "u32",
            PrimitiveKind::U64 => "u64",
            PrimitiveKind::Usize => "usize",
            PrimitiveKind::F32 => "f32",
            PrimitiveKind::F64 => "f64",
            PrimitiveKind::Bool => "bool",
            PrimitiveKind::Char => "char",
            PrimitiveKind::String => "string",
            PrimitiveKind::Void => "void",
        };
        write!(f, "{s}")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    // Identificadores e literais
    Ident(String),
    IntLit {
        value: u128,
        suffix: Option<PrimitiveKind>,
    },
    FloatLit {
        value: f64,
        suffix: Option<PrimitiveKind>,
    },
    CharLit(char),
    StringLit(String),

    // Palavras-chave
    KwFun,
    KwConst,
    KwLet,
    KwStruct,
    KwEnum,
    KwImpl,
    KwMod,
    KwImport,
    KwPub,
    KwMut,
    KwSelfLower,
    KwSelfUpper,
    KwIf,
    KwElse,
    KwMatch,
    KwWhile,
    KwLoop,
    KwFor,
    KwIn,
    KwBreak,
    KwContinue,
    KwReturn,
    KwAs,
    KwTrue,
    KwFalse,

    // Tipos primitivos reservados (incluindo apelidos `int` -> I64 e `float` -> F64)
    PrimType(PrimitiveKind),

    // Delimitadores
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Colon,
    ColonColon,
    Semicolon,
    Dot,
    DotDot,
    DotDotEq,
    FatArrow,   // =>
    Underscore, // _

    // Operadores
    Plus,
    PlusEq,
    Minus,
    MinusEq,
    Star,
    StarEq,
    Slash,
    SlashEq,
    Percent,
    PercentEq,
    Eq,
    EqEq,
    Bang,
    BangEq,
    Lt,
    LtEq,
    Shl,
    Gt,
    GtEq,
    Shr,
    Amp,
    AmpAmp,
    Pipe,
    PipePipe,
    Caret,

    Eof,
}

impl fmt::Display for TokenKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TokenKind::Ident(s) => write!(f, "identifier `{s}`"),
            TokenKind::IntLit { value, .. } => write!(f, "integer `{value}`"),
            TokenKind::FloatLit { value, .. } => write!(f, "float `{value}`"),
            TokenKind::CharLit(c) => write!(f, "char `{c:?}`"),
            TokenKind::StringLit(s) => write!(f, "string `{s:?}`"),
            TokenKind::KwFun => write!(f, "`fun`"),
            TokenKind::KwConst => write!(f, "`const`"),
            TokenKind::KwLet => write!(f, "`let`"),
            TokenKind::KwStruct => write!(f, "`struct`"),
            TokenKind::KwEnum => write!(f, "`enum`"),
            TokenKind::KwImpl => write!(f, "`impl`"),
            TokenKind::KwMod => write!(f, "`mod`"),
            TokenKind::KwImport => write!(f, "`import`"),
            TokenKind::KwPub => write!(f, "`pub`"),
            TokenKind::KwMut => write!(f, "`mut`"),
            TokenKind::KwSelfLower => write!(f, "`self`"),
            TokenKind::KwSelfUpper => write!(f, "`Self`"),
            TokenKind::KwIf => write!(f, "`if`"),
            TokenKind::KwElse => write!(f, "`else`"),
            TokenKind::KwMatch => write!(f, "`match`"),
            TokenKind::KwWhile => write!(f, "`while`"),
            TokenKind::KwLoop => write!(f, "`loop`"),
            TokenKind::KwFor => write!(f, "`for`"),
            TokenKind::KwIn => write!(f, "`in`"),
            TokenKind::KwBreak => write!(f, "`break`"),
            TokenKind::KwContinue => write!(f, "`continue`"),
            TokenKind::KwReturn => write!(f, "`return`"),
            TokenKind::KwAs => write!(f, "`as`"),
            TokenKind::KwTrue => write!(f, "`true`"),
            TokenKind::KwFalse => write!(f, "`false`"),
            TokenKind::PrimType(p) => write!(f, "type `{p}`"),
            TokenKind::LParen => write!(f, "`(`"),
            TokenKind::RParen => write!(f, "`)`"),
            TokenKind::LBrace => write!(f, "`{{`"),
            TokenKind::RBrace => write!(f, "`}}`"),
            TokenKind::LBracket => write!(f, "`[`"),
            TokenKind::RBracket => write!(f, "`]`"),
            TokenKind::Comma => write!(f, "`,`"),
            TokenKind::Colon => write!(f, "`:`"),
            TokenKind::ColonColon => write!(f, "`::`"),
            TokenKind::Semicolon => write!(f, "`;`"),
            TokenKind::Dot => write!(f, "`.`"),
            TokenKind::DotDot => write!(f, "`..`"),
            TokenKind::DotDotEq => write!(f, "`..=`"),
            TokenKind::FatArrow => write!(f, "`=>`"),
            TokenKind::Underscore => write!(f, "`_`"),
            TokenKind::Plus => write!(f, "`+`"),
            TokenKind::PlusEq => write!(f, "`+=`"),
            TokenKind::Minus => write!(f, "`-`"),
            TokenKind::MinusEq => write!(f, "`-=`"),
            TokenKind::Star => write!(f, "`*`"),
            TokenKind::StarEq => write!(f, "`*=`"),
            TokenKind::Slash => write!(f, "`/`"),
            TokenKind::SlashEq => write!(f, "`/=`"),
            TokenKind::Percent => write!(f, "`%`"),
            TokenKind::PercentEq => write!(f, "`%=`"),
            TokenKind::Eq => write!(f, "`=`"),
            TokenKind::EqEq => write!(f, "`==`"),
            TokenKind::Bang => write!(f, "`!`"),
            TokenKind::BangEq => write!(f, "`!=`"),
            TokenKind::Lt => write!(f, "`<`"),
            TokenKind::LtEq => write!(f, "`<=`"),
            TokenKind::Shl => write!(f, "`<<`"),
            TokenKind::Gt => write!(f, "`>`"),
            TokenKind::GtEq => write!(f, "`>=`"),
            TokenKind::Shr => write!(f, "`>>`"),
            TokenKind::Amp => write!(f, "`&`"),
            TokenKind::AmpAmp => write!(f, "`&&`"),
            TokenKind::Pipe => write!(f, "`|`"),
            TokenKind::PipePipe => write!(f, "`||`"),
            TokenKind::Caret => write!(f, "`^`"),
            TokenKind::Eof => write!(f, "end of file"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

impl Token {
    pub const fn new(kind: TokenKind, span: Span) -> Self {
        Self { kind, span }
    }
}
