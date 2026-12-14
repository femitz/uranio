use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use uranio::diagnostics::eprint_diagnostics;
use uranio::lexer;
use uranio::span::SourceMap;
use uranio::{check_source, parse_source};

#[derive(Parser)]
#[command(name = "uranio", version, about = "The Uranio programming language compiler")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Tokeniza um arquivo .ura e imprime os tokens
    Lex { file: PathBuf },
    /// Faz o parsing de um arquivo .ura e imprime a AST
    DumpAst { file: PathBuf },
    /// Executa o Type Checker e imprime a HIR tipada
    DumpHir { file: PathBuf },
    /// Verifica sintaxe e tipos (e, na Fase 3, o Borrow Checker NLL)
    Check { file: PathBuf },
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    match cli.command {
        Command::Lex { file } => run_lex(file),
        Command::DumpAst { file } => run_dump_ast(file),
        Command::DumpHir { file } => run_dump_hir(file),
        Command::Check { file } => run_check(file),
    }
}

fn read_source(path: &PathBuf) -> Result<(String, String), ExitCode> {
    let name = path.display().to_string();
    match fs::read_to_string(path) {
        Ok(src) => Ok((name, src)),
        Err(err) => {
            eprintln!("error: could not read `{name}`: {err}");
            Err(ExitCode::FAILURE)
        }
    }
}

fn run_lex(file: PathBuf) -> ExitCode {
    let Ok((name, src)) = read_source(&file) else {
        return ExitCode::FAILURE;
    };

    let mut source_map = SourceMap::new();
    let file_id = source_map.add_file(name, src);
    let lex_out = lexer::lex(file_id, &source_map.get(file_id).source);

    for tok in &lex_out.tokens {
        println!(
            "{:>4}..{:<4} {:?}",
            tok.span.start, tok.span.end, tok.kind
        );
    }

    if !lex_out.diagnostics.is_empty() {
        eprint_diagnostics(&lex_out.diagnostics, &source_map);
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

fn run_dump_ast(file: PathBuf) -> ExitCode {
    let Ok((name, src)) = read_source(&file) else {
        return ExitCode::FAILURE;
    };

    let mut source_map = SourceMap::new();
    let res = parse_source(&mut source_map, name, src);

    if !res.diagnostics.is_empty() {
        eprint_diagnostics(&res.diagnostics, &source_map);
        return ExitCode::FAILURE;
    }

    println!("{:#?}", res.program);
    ExitCode::SUCCESS
}

fn run_dump_hir(file: PathBuf) -> ExitCode {
    let Ok((name, src)) = read_source(&file) else {
        return ExitCode::FAILURE;
    };

    let mut source_map = SourceMap::new();
    let res = check_source(&mut source_map, name, src);

    if !res.diagnostics.is_empty() {
        eprint_diagnostics(&res.diagnostics, &source_map);
        return ExitCode::FAILURE;
    }

    if let Some(hir) = res.hir {
        println!("{hir:#?}");
    }
    ExitCode::SUCCESS
}

fn run_check(file: PathBuf) -> ExitCode {
    let Ok((name, src)) = read_source(&file) else {
        return ExitCode::FAILURE;
    };

    let mut source_map = SourceMap::new();
    let res = check_source(&mut source_map, name.clone(), src);

    if !res.diagnostics.is_empty() {
        eprint_diagnostics(&res.diagnostics, &source_map);
        return ExitCode::FAILURE;
    }

    let fn_count = res.hir.as_ref().map_or(0, |h| h.functions.len());
    println!("ok: `{name}` type-checked successfully ({fn_count} functions/methods)");
    ExitCode::SUCCESS
}
