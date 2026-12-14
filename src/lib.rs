pub mod ast;
pub mod diagnostics;
pub mod lexer;
pub mod parser;
pub mod span;

use crate::ast::Program;
use crate::diagnostics::Diagnostic;
use crate::lexer::token::Token;
use crate::span::{FileId, SourceMap};

pub struct FrontendResult {
    pub file_id: FileId,
    pub tokens: Vec<Token>,
    pub program: Program,
    pub diagnostics: Vec<Diagnostic>,
}

/// Executa o frontend completo (Lexer + Parser) em um arquivo carregado no `SourceMap`.
pub fn parse_source(
    source_map: &mut SourceMap,
    name: impl Into<String>,
    source: impl Into<String>,
) -> FrontendResult {
    let file_id = source_map.add_file(name, source);
    let src = &source_map.get(file_id).source;

    let lex_out = lexer::lex(file_id, src);
    let mut diagnostics = lex_out.diagnostics;
    let tokens = lex_out.tokens;

    let parse_out = parser::parse(tokens.clone());
    diagnostics.extend(parse_out.diagnostics);

    FrontendResult {
        file_id,
        tokens,
        program: parse_out.program,
        diagnostics,
    }
}
