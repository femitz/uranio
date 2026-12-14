pub mod token;

use crate::diagnostics::Diagnostic;
use crate::span::{FileId, Span};
use token::{PrimitiveKind, Token, TokenKind};

pub struct LexOutput {
    pub tokens: Vec<Token>,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn lex(file_id: FileId, source: &str) -> LexOutput {
    let mut lexer = Lexer::new(file_id, source);
    lexer.lex_all();
    LexOutput {
        tokens: lexer.tokens,
        diagnostics: lexer.diagnostics,
    }
}

struct Lexer<'a> {
    file_id: FileId,
    source: &'a str,
    pos: usize,
    tokens: Vec<Token>,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> Lexer<'a> {
    fn new(file_id: FileId, source: &'a str) -> Self {
        Self {
            file_id,
            source,
            pos: 0,
            tokens: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    fn lex_all(&mut self) {
        while !self.is_eof() {
            self.skip_whitespace_and_comments();
            if self.is_eof() {
                break;
            }
            self.next_token();
        }
        let eof_span = Span::new(self.file_id, self.pos, self.pos);
        self.tokens.push(Token::new(TokenKind::Eof, eof_span));
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.source.len()
    }

    fn peek(&self) -> Option<char> {
        self.source[self.pos..].chars().next()
    }

    fn peek_second(&self) -> Option<char> {
        let mut chars = self.source[self.pos..].chars();
        chars.next()?;
        chars.next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn eat(&mut self, expected: char) -> bool {
        if self.peek() == Some(expected) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn skip_whitespace_and_comments(&mut self) {
        loop {
            while let Some(ch) = self.peek() {
                if ch.is_whitespace() {
                    self.bump();
                } else {
                    break;
                }
            }

            if self.peek() == Some('/') && self.peek_second() == Some('/') {
                self.bump();
                self.bump();
                while let Some(ch) = self.peek() {
                    self.bump();
                    if ch == '\n' {
                        break;
                    }
                }
                continue;
            }

            if self.peek() == Some('/') && self.peek_second() == Some('*') {
                let start = self.pos;
                self.bump();
                self.bump();
                let mut depth: usize = 1;

                while !self.is_eof() && depth > 0 {
                    if self.peek() == Some('/') && self.peek_second() == Some('*') {
                        self.bump();
                        self.bump();
                        depth += 1;
                    } else if self.peek() == Some('*') && self.peek_second() == Some('/') {
                        self.bump();
                        self.bump();
                        depth -= 1;
                    } else {
                        self.bump();
                    }
                }

                if depth > 0 {
                    let span = Span::new(self.file_id, start, self.pos);
                    self.diagnostics.push(
                        Diagnostic::error("E0003", "unterminated block comment", span)
                            .with_label(span, "comment starts here and is never closed")
                            .with_help("close the block comment with `*/`"),
                    );
                }
                continue;
            }

            break;
        }
    }

    fn next_token(&mut self) {
        let start = self.pos;
        let Some(ch) = self.bump() else {
            return;
        };

        let kind = match ch {
            '(' => TokenKind::LParen,
            ')' => TokenKind::RParen,
            '{' => TokenKind::LBrace,
            '}' => TokenKind::RBrace,
            '[' => TokenKind::LBracket,
            ']' => TokenKind::RBracket,
            ',' => TokenKind::Comma,
            ';' => TokenKind::Semicolon,
            '^' => TokenKind::Caret,

            ':' => {
                if self.eat(':') {
                    TokenKind::ColonColon
                } else {
                    TokenKind::Colon
                }
            }
            '.' => {
                if self.eat('.') {
                    if self.eat('=') {
                        TokenKind::DotDotEq
                    } else {
                        TokenKind::DotDot
                    }
                } else {
                    TokenKind::Dot
                }
            }
            '+' => {
                if self.eat('=') {
                    TokenKind::PlusEq
                } else {
                    TokenKind::Plus
                }
            }
            '-' => {
                if self.eat('=') {
                    TokenKind::MinusEq
                } else {
                    TokenKind::Minus
                }
            }
            '*' => {
                if self.eat('=') {
                    TokenKind::StarEq
                } else {
                    TokenKind::Star
                }
            }
            '/' => {
                if self.eat('=') {
                    TokenKind::SlashEq
                } else {
                    TokenKind::Slash
                }
            }
            '%' => {
                if self.eat('=') {
                    TokenKind::PercentEq
                } else {
                    TokenKind::Percent
                }
            }
            '=' => {
                if self.eat('=') {
                    TokenKind::EqEq
                } else if self.eat('>') {
                    TokenKind::FatArrow
                } else {
                    TokenKind::Eq
                }
            }
            '!' => {
                if self.eat('=') {
                    TokenKind::BangEq
                } else {
                    TokenKind::Bang
                }
            }
            '<' => {
                if self.eat('=') {
                    TokenKind::LtEq
                } else if self.eat('<') {
                    TokenKind::Shl
                } else {
                    TokenKind::Lt
                }
            }
            '>' => {
                if self.eat('=') {
                    TokenKind::GtEq
                } else if self.eat('>') {
                    TokenKind::Shr
                } else {
                    TokenKind::Gt
                }
            }
            '&' => {
                if self.eat('&') {
                    TokenKind::AmpAmp
                } else {
                    TokenKind::Amp
                }
            }
            '|' => {
                if self.eat('|') {
                    TokenKind::PipePipe
                } else {
                    TokenKind::Pipe
                }
            }

            '"' => {
                self.lex_string(start);
                return;
            }
            '\'' => {
                self.lex_char(start);
                return;
            }
            c if c.is_ascii_digit() => {
                self.lex_number(start, c);
                return;
            }
            c if is_ident_start(c) => {
                self.lex_ident_or_keyword(start);
                return;
            }
            other => {
                let span = Span::new(self.file_id, start, self.pos);
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0001",
                        format!("unexpected character `{other}`"),
                        span,
                    )
                    .with_label(span, "unexpected character here"),
                );
                return;
            }
        };

        let span = Span::new(self.file_id, start, self.pos);
        self.tokens.push(Token::new(kind, span));
    }

    fn lex_ident_or_keyword(&mut self, start: usize) {
        while let Some(ch) = self.peek() {
            if is_ident_continue(ch) {
                self.bump();
            } else {
                break;
            }
        }

        let text = &self.source[start..self.pos];
        let kind = match text {
            "_" => TokenKind::Underscore,
            "fun" => TokenKind::KwFun,
            "const" => TokenKind::KwConst,
            "let" => TokenKind::KwLet,
            "struct" => TokenKind::KwStruct,
            "enum" => TokenKind::KwEnum,
            "impl" => TokenKind::KwImpl,
            "mod" => TokenKind::KwMod,
            "import" => TokenKind::KwImport,
            "pub" => TokenKind::KwPub,
            "mut" => TokenKind::KwMut,
            "self" => TokenKind::KwSelfLower,
            "Self" => TokenKind::KwSelfUpper,
            "if" => TokenKind::KwIf,
            "else" => TokenKind::KwElse,
            "match" => TokenKind::KwMatch,
            "while" => TokenKind::KwWhile,
            "loop" => TokenKind::KwLoop,
            "for" => TokenKind::KwFor,
            "in" => TokenKind::KwIn,
            "break" => TokenKind::KwBreak,
            "continue" => TokenKind::KwContinue,
            "return" => TokenKind::KwReturn,
            "as" => TokenKind::KwAs,
            "true" => TokenKind::KwTrue,
            "false" => TokenKind::KwFalse,

            // Tipos primitivos e apelidos
            "i8" => TokenKind::PrimType(PrimitiveKind::I8),
            "i16" => TokenKind::PrimType(PrimitiveKind::I16),
            "i32" => TokenKind::PrimType(PrimitiveKind::I32),
            "i64" | "int" => TokenKind::PrimType(PrimitiveKind::I64),
            "u8" => TokenKind::PrimType(PrimitiveKind::U8),
            "u16" => TokenKind::PrimType(PrimitiveKind::U16),
            "u32" => TokenKind::PrimType(PrimitiveKind::U32),
            "u64" => TokenKind::PrimType(PrimitiveKind::U64),
            "usize" => TokenKind::PrimType(PrimitiveKind::Usize),
            "f32" => TokenKind::PrimType(PrimitiveKind::F32),
            "f64" | "float" => TokenKind::PrimType(PrimitiveKind::F64),
            "bool" => TokenKind::PrimType(PrimitiveKind::Bool),
            "char" => TokenKind::PrimType(PrimitiveKind::Char),
            "string" => TokenKind::PrimType(PrimitiveKind::String),
            "void" => TokenKind::PrimType(PrimitiveKind::Void),

            _ => TokenKind::Ident(text.to_string()),
        };

        let span = Span::new(self.file_id, start, self.pos);
        self.tokens.push(Token::new(kind, span));
    }

    fn lex_number(&mut self, start: usize, first: char) {
        // Bases especiais: 0x, 0b, 0o
        if first == '0' {
            if matches!(self.peek(), Some('x' | 'X')) {
                self.bump();
                self.lex_radix_int(start, 16, |c| c.is_ascii_hexdigit());
                return;
            }
            if matches!(self.peek(), Some('b' | 'B')) {
                self.bump();
                self.lex_radix_int(start, 2, |c| c == '0' || c == '1');
                return;
            }
            if matches!(self.peek(), Some('o' | 'O')) {
                self.bump();
                self.lex_radix_int(start, 8, |c| matches!(c, '0'..='7'));
                return;
            }
        }

        while let Some(ch) = self.peek() {
            if ch.is_ascii_digit() || ch == '_' {
                self.bump();
            } else {
                break;
            }
        }

        let mut is_float = false;

        // Parte fracionária: só consome `.` se seguido por dígito (preserva `0..10`)
        if self.peek() == Some('.') && self.peek_second().is_some_and(|c| c.is_ascii_digit()) {
            is_float = true;
            self.bump(); // '.'
            while let Some(ch) = self.peek() {
                if ch.is_ascii_digit() || ch == '_' {
                    self.bump();
                } else {
                    break;
                }
            }
        }

        // Notação científica: e / E
        if matches!(self.peek(), Some('e' | 'E')) {
            is_float = true;
            self.bump();
            if matches!(self.peek(), Some('+' | '-')) {
                self.bump();
            }
            let exp_start = self.pos;
            while let Some(ch) = self.peek() {
                if ch.is_ascii_digit() || ch == '_' {
                    self.bump();
                } else {
                    break;
                }
            }
            if self.pos == exp_start {
                let span = Span::new(self.file_id, start, self.pos);
                self.diagnostics.push(
                    Diagnostic::error("E0004", "expected digits in float exponent", span)
                        .with_label(span, "missing exponent digits"),
                );
                return;
            }
        }

        let num_end = self.pos;
        let suffix = self.lex_numeric_suffix();
        let span = Span::new(self.file_id, start, self.pos);
        let cleaned: String = self.source[start..num_end]
            .chars()
            .filter(|&c| c != '_')
            .collect();

        // Sufixo `f32`/`f64` transforma literal inteiro em float (ex.: `2f32`)
        if matches!(suffix, Some(PrimitiveKind::F32 | PrimitiveKind::F64)) {
            is_float = true;
        }

        if is_float {
            if let Some(suf) = suffix
                && !matches!(suf, PrimitiveKind::F32 | PrimitiveKind::F64)
            {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0004",
                        format!("invalid suffix `{suf}` on float literal"),
                        span,
                    )
                    .with_label(span, "float literals only accept `f32` or `f64` suffixes"),
                );
                return;
            }
            match cleaned.parse::<f64>() {
                Ok(value) => self
                    .tokens
                    .push(Token::new(TokenKind::FloatLit { value, suffix }, span)),
                Err(_) => self.diagnostics.push(
                    Diagnostic::error("E0004", "invalid float literal", span)
                        .with_label(span, "could not parse float literal"),
                ),
            }
        } else {
            match cleaned.parse::<u128>() {
                Ok(value) => self
                    .tokens
                    .push(Token::new(TokenKind::IntLit { value, suffix }, span)),
                Err(_) => self.diagnostics.push(
                    Diagnostic::error("E0004", "integer literal out of range", span)
                        .with_label(span, "value does not fit in integer literal"),
                ),
            }
        }
    }

    fn lex_radix_int(&mut self, start: usize, radix: u32, is_digit: fn(char) -> bool) {
        let digits_start = self.pos;
        while let Some(ch) = self.peek() {
            if is_digit(ch) || ch == '_' {
                self.bump();
            } else {
                break;
            }
        }
        let digits_end = self.pos;
        let suffix = self.lex_numeric_suffix();
        let span = Span::new(self.file_id, start, self.pos);

        let cleaned: String = self.source[digits_start..digits_end]
            .chars()
            .filter(|&c| c != '_')
            .collect();

        if cleaned.is_empty() {
            self.diagnostics.push(
                Diagnostic::error("E0004", "missing digits after base prefix", span)
                    .with_label(span, "expected at least one digit"),
            );
            return;
        }

        if let Some(suf) = suffix
            && matches!(suf, PrimitiveKind::F32 | PrimitiveKind::F64)
        {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0004",
                    format!("float suffix `{suf}` is not valid on non-decimal integer literal"),
                    span,
                )
                .with_label(span, "invalid suffix here"),
            );
            return;
        }

        match u128::from_str_radix(&cleaned, radix) {
            Ok(value) => self
                .tokens
                .push(Token::new(TokenKind::IntLit { value, suffix }, span)),
            Err(_) => self.diagnostics.push(
                Diagnostic::error("E0004", "integer literal out of range", span)
                    .with_label(span, "value does not fit in integer literal"),
            ),
        }
    }

    fn lex_numeric_suffix(&mut self) -> Option<PrimitiveKind> {
        let suffix_start = self.pos;
        if !self.peek().is_some_and(is_ident_start) {
            return None;
        }
        while let Some(ch) = self.peek() {
            if is_ident_continue(ch) {
                self.bump();
            } else {
                break;
            }
        }
        let text = &self.source[suffix_start..self.pos];
        match text {
            "i8" => Some(PrimitiveKind::I8),
            "i16" => Some(PrimitiveKind::I16),
            "i32" => Some(PrimitiveKind::I32),
            "i64" => Some(PrimitiveKind::I64),
            "u8" => Some(PrimitiveKind::U8),
            "u16" => Some(PrimitiveKind::U16),
            "u32" => Some(PrimitiveKind::U32),
            "u64" => Some(PrimitiveKind::U64),
            "usize" => Some(PrimitiveKind::Usize),
            "f32" => Some(PrimitiveKind::F32),
            "f64" => Some(PrimitiveKind::F64),
            other => {
                let span = Span::new(self.file_id, suffix_start, self.pos);
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0004",
                        format!("unknown numeric suffix `{other}`"),
                        span,
                    )
                    .with_label(span, "unrecognized type suffix"),
                );
                None
            }
        }
    }

    fn lex_string(&mut self, start: usize) {
        let mut value = String::new();
        while let Some(ch) = self.bump() {
            match ch {
                '"' => {
                    let span = Span::new(self.file_id, start, self.pos);
                    self.tokens
                        .push(Token::new(TokenKind::StringLit(value), span));
                    return;
                }
                '\\' => {
                    if let Some(escaped) = self.lex_escape() {
                        value.push(escaped);
                    }
                }
                '\n' => {
                    let span = Span::new(self.file_id, start, self.pos - 1);
                    self.diagnostics.push(
                        Diagnostic::error("E0002", "unterminated string literal", span)
                            .with_label(span, "string starts here and reaches end of line")
                            .with_help("close the string with `\"`"),
                    );
                    return;
                }
                other => value.push(other),
            }
        }

        let span = Span::new(self.file_id, start, self.pos);
        self.diagnostics.push(
            Diagnostic::error("E0002", "unterminated string literal", span)
                .with_label(span, "string starts here and is never closed")
                .with_help("close the string with `\"`"),
        );
    }

    fn lex_char(&mut self, start: usize) {
        let ch = match self.bump() {
            Some('\\') => self.lex_escape(),
            Some('\'') => {
                let span = Span::new(self.file_id, start, self.pos);
                self.diagnostics.push(
                    Diagnostic::error("E0002", "empty character literal", span)
                        .with_label(span, "expected a character inside single quotes"),
                );
                return;
            }
            Some('\n') | None => {
                let span = Span::new(self.file_id, start, self.pos);
                self.diagnostics.push(
                    Diagnostic::error("E0002", "unterminated character literal", span)
                        .with_label(span, "character literal is not closed"),
                );
                return;
            }
            Some(c) => Some(c),
        };

        if !self.eat('\'') {
            while let Some(c) = self.peek() {
                if c == '\'' {
                    self.bump();
                    break;
                }
                if c == '\n' {
                    break;
                }
                self.bump();
            }
            let span = Span::new(self.file_id, start, self.pos);
            self.diagnostics.push(
                Diagnostic::error("E0002", "unterminated or multi-character literal", span)
                    .with_label(span, "expected closing `'` after single character"),
            );
            return;
        }

        if let Some(c) = ch {
            let span = Span::new(self.file_id, start, self.pos);
            self.tokens.push(Token::new(TokenKind::CharLit(c), span));
        }
    }

    fn lex_escape(&mut self) -> Option<char> {
        let esc_start = self.pos.saturating_sub(1);
        match self.bump() {
            Some('n') => Some('\n'),
            Some('r') => Some('\r'),
            Some('t') => Some('\t'),
            Some('\\') => Some('\\'),
            Some('"') => Some('"'),
            Some('\'') => Some('\''),
            Some('0') => Some('\0'),
            Some(other) => {
                let span = Span::new(self.file_id, esc_start, self.pos);
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0005",
                        format!("unknown escape sequence `\\{other}`"),
                        span,
                    )
                    .with_label(span, "unsupported escape sequence"),
                );
                None
            }
            None => None,
        }
    }
}

fn is_ident_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_'
}

fn is_ident_continue(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}
