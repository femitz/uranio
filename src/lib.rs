pub mod ast;
pub mod borrowck;
pub mod codegen;
pub mod diagnostics;
pub mod lexer;
pub mod mir;
pub mod parser;
pub mod sema;
pub mod span;
pub mod types;

use crate::ast::Program;
use crate::diagnostics::Diagnostic;
use crate::lexer::token::Token;
use crate::mir::MirProgram;
use crate::sema::hir::HirProgram;
use crate::span::{FileId, SourceMap};

pub struct FrontendResult {
    pub file_id: FileId,
    pub tokens: Vec<Token>,
    pub program: Program,
    pub diagnostics: Vec<Diagnostic>,
}

pub struct TypeCheckResult {
    pub file_id: FileId,
    pub program: Program,
    pub hir: Option<HirProgram>,
    pub diagnostics: Vec<Diagnostic>,
}

pub struct CheckResult {
    pub file_id: FileId,
    pub program: Program,
    pub hir: Option<HirProgram>,
    pub mir: Option<MirProgram>,
    pub diagnostics: Vec<Diagnostic>,
}

/// Executa o frontend (Lexer + Parser) em um arquivo carregado no `SourceMap`.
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

/// Executa Lexer + Parser + Type Checker (sem MIR/Borrow Checker).
pub fn typecheck_source(
    source_map: &mut SourceMap,
    name: impl Into<String>,
    source: impl Into<String>,
) -> TypeCheckResult {
    let front = parse_source(source_map, name, source);
    let mut diagnostics = front.diagnostics;

    if !diagnostics.is_empty() {
        return TypeCheckResult {
            file_id: front.file_id,
            program: front.program,
            hir: None,
            diagnostics,
        };
    }

    let sema_out = sema::check(&front.program);
    diagnostics.extend(sema_out.diagnostics);

    TypeCheckResult {
        file_id: front.file_id,
        program: front.program,
        hir: Some(sema_out.hir),
        diagnostics,
    }
}

/// Executa o pipeline estático completo:
/// Lexer -> Parser -> Type Checker -> MIR Lowering -> Borrow Checker NLL -> Drop Elaboration.
pub fn check_source(
    source_map: &mut SourceMap,
    name: impl Into<String>,
    source: impl Into<String>,
) -> CheckResult {
    let tc = typecheck_source(source_map, name, source);
    let mut diagnostics = tc.diagnostics;

    if !diagnostics.is_empty() {
        return CheckResult {
            file_id: tc.file_id,
            program: tc.program,
            hir: tc.hir,
            mir: None,
            diagnostics,
        };
    }

    let hir = tc.hir.expect("typecheck succeeded without HIR");
    let mut mir_prog = mir::lower::lower_program(&hir);
    let borrow_diags = borrowck::check_program(&mut mir_prog);
    diagnostics.extend(borrow_diags);

    CheckResult {
        file_id: tc.file_id,
        program: tc.program,
        hir: Some(hir),
        mir: Some(mir_prog),
        diagnostics,
    }
}
