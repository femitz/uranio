use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use uranio::codegen;
use uranio::diagnostics::eprint_diagnostics;
use uranio::lexer;
use uranio::mir;
use uranio::span::SourceMap;
use uranio::{check_source, parse_source, typecheck_source};

#[derive(Parser)]
#[command(name = "uranio", version, about = "The Uranio programming language compiler")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Compila via Cranelift JIT e executa um arquivo .ura em código nativo
    Run { file: PathBuf },
    /// Compila um arquivo .ura via Cranelift AOT para um executável nativo standalone
    Build {
        file: PathBuf,
        /// Caminho do executável de saída (padrão: nome do arquivo sem .ura)
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Verifica sintaxe, tipos e Borrow Checker NLL completo
    Check { file: PathBuf },
    /// Tokeniza um arquivo .ura e imprime os tokens
    Lex { file: PathBuf },
    /// Faz o parsing de um arquivo .ura e imprime a AST
    DumpAst { file: PathBuf },
    /// Executa o Type Checker e imprime a HIR tipada
    DumpHir { file: PathBuf },
    /// Executa MIR lowering + Borrow Checker NLL + Drop Elaboration e imprime o MIR
    DumpMir { file: PathBuf },
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    match cli.command {
        Command::Run { file } => run_jit(file),
        Command::Build { file, output } => run_build(file, output),
        Command::Check { file } => run_check(file),
        Command::Lex { file } => run_lex(file),
        Command::DumpAst { file } => run_dump_ast(file),
        Command::DumpHir { file } => run_dump_hir(file),
        Command::DumpMir { file } => run_dump_mir(file),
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

fn run_jit(file: PathBuf) -> ExitCode {
    let Ok((name, src)) = read_source(&file) else {
        return ExitCode::FAILURE;
    };

    let mut source_map = SourceMap::new();
    let res = check_source(&mut source_map, name, src);

    if !res.diagnostics.is_empty() {
        eprint_diagnostics(&res.diagnostics, &source_map);
        return ExitCode::FAILURE;
    }

    let mir = res.mir.expect("check succeeded without MIR");
    if let Err(err) = codegen::run_jit(&mir) {
        eprintln!("error: {err}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

fn run_build(file: PathBuf, output: Option<PathBuf>) -> ExitCode {
    let Ok((name, src)) = read_source(&file) else {
        return ExitCode::FAILURE;
    };

    let mut source_map = SourceMap::new();
    let res = check_source(&mut source_map, name, src);

    if !res.diagnostics.is_empty() {
        eprint_diagnostics(&res.diagnostics, &source_map);
        return ExitCode::FAILURE;
    }

    let out_path = output.unwrap_or_else(|| {
        let stem = file
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("a.out");
        PathBuf::from(stem)
    });

    let mir = res.mir.expect("check succeeded without MIR");
    if let Err(err) = codegen::build_executable(&mir, &out_path) {
        eprintln!("error: {err}");
        return ExitCode::FAILURE;
    }

    println!("built native executable `{}`", out_path.display());
    ExitCode::SUCCESS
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
    let res = typecheck_source(&mut source_map, name, src);

    if !res.diagnostics.is_empty() {
        eprint_diagnostics(&res.diagnostics, &source_map);
        return ExitCode::FAILURE;
    }

    if let Some(hir) = res.hir {
        println!("{hir:#?}");
    }
    ExitCode::SUCCESS
}

fn run_dump_mir(file: PathBuf) -> ExitCode {
    let Ok((name, src)) = read_source(&file) else {
        return ExitCode::FAILURE;
    };

    let mut source_map = SourceMap::new();
    let res = check_source(&mut source_map, name, src);

    if !res.diagnostics.is_empty() {
        eprint_diagnostics(&res.diagnostics, &source_map);
        return ExitCode::FAILURE;
    }

    if let Some(mir_prog) = res.mir {
        print!("{}", mir::pretty::format_program(&mir_prog));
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

    let fn_count = res.mir.as_ref().map_or(0, |m| m.bodies.len());
    println!("ok: `{name}` passed type & borrow checking ({fn_count} MIR bodies)");
    ExitCode::SUCCESS
}
