use std::fs;
use std::process::Command;
use std::sync::{Mutex, OnceLock};

use uranio::check_source;
use uranio::codegen::{self, runtime};
use uranio::diagnostics::render_diagnostics;
use uranio::span::SourceMap;

fn jit_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn eval_jit(name: &str, src: &str) -> String {
    let mut sm = SourceMap::new();
    let res = check_source(&mut sm, name, src);
    assert!(
        res.diagnostics.is_empty(),
        "unexpected diagnostics for {name}:\n{}",
        render_diagnostics(&res.diagnostics, &sm, false)
    );
    let mir = res.mir.expect("expected MIR");

    let _guard = jit_lock().lock().unwrap();
    runtime::begin_output_capture();
    let run_res = codegen::run_jit(&mir);
    let output = runtime::end_output_capture();
    run_res.unwrap_or_else(|e| panic!("JIT execution failed for {name}: {e}"));
    output
}

#[test]
fn jit_executes_counter_example() {
    let src = fs::read_to_string("examples/counter.ura").unwrap();
    let out = eval_jit("examples/counter.ura", &src);
    assert_eq!(out, "35\n");
}

#[test]
fn jit_executes_fibonacci_example() {
    let src = fs::read_to_string("examples/fibonacci.ura").unwrap();
    let out = eval_jit("examples/fibonacci.ura", &src);
    assert_eq!(out, "55\n");
}

#[test]
fn jit_executes_all_other_valid_examples() {
    let basics = eval_jit("examples/basics.ura", &fs::read_to_string("examples/basics.ura").unwrap());
    assert!(basics.contains("Linguagem: Uranio\n"));
    assert!(basics.contains("Soma: 59\n"));

    let cf = eval_jit(
        "examples/control_flow.ura",
        &fs::read_to_string("examples/control_flow.ura").unwrap(),
    );
    assert!(cf.contains("soma 1..=10 = 55\n"));
    assert!(cf.contains("primeiro multiplo de 7 > 50 = 56\n"));

    let enums = eval_jit(
        "examples/enums_match.ura",
        &fs::read_to_string("examples/enums_match.ura").unwrap(),
    );
    assert!(enums.contains("Resultado: 20\n"));
    assert!(enums.contains("Erro: divisao por zero!\n"));

    let own = eval_jit(
        "examples/ownership_borrows.ura",
        &fs::read_to_string("examples/ownership_borrows.ura").unwrap(),
    );
    assert!(own.contains("Point = 15, 40\n"));
    assert!(own.contains("Idade (campo nao movido): 36\n"));

    let primes = eval_jit("examples/primes.ura", &fs::read_to_string("examples/primes.ura").unwrap());
    assert_eq!(primes, "Primos ate 10_000: 1229\n");
}

#[test]
fn jit_executes_strings_ownership_moves_and_conditional_drops() {
    let src = r#"
        fun consume(s: string): void {
            println(s);
        }

        fun maybe_consume(cond: bool): void {
            const label = "Uranio Native!";
            if cond {
                consume(label);
            }
        }

        fun main() {
            const greeting = "Hello from Uranio";
            println(&greeting);
            maybe_consume(true);
            maybe_consume(false);
        }
    "#;
    let out = eval_jit("strings_drops.ura", src);
    assert_eq!(out, "Hello from Uranio\nUranio Native!\n");
}

#[test]
fn jit_executes_structs_enums_loops_casts_and_borrows() {
    let src = r#"
        const SCALE: i64 = 2;

        struct Vec2 {
            x: i64,
            y: i64,
        }

        impl Vec2 {
            fun new(x: i64, y: i64): Self {
                Vec2 { x: x, y: y }
            }

            fun scale(&mut self, factor: i64): void {
                self.x *= factor;
                self.y *= factor;
            }

            fun sum(&self): i64 {
                self.x + self.y
            }
        }

        enum Outcome {
            Small(i64),
            Big(i64),
            Zero,
        }

        fun evaluate(v: &Vec2): Outcome {
            const s = v.sum();
            if s == 0 {
                Outcome::Zero
            } else if s > 50 {
                Outcome::Big(s)
            } else {
                Outcome::Small(s)
            }
        }

        fun main() {
            let total = 0;
            for i in 1..=5 {
                total += i;
            }
            let v = Vec2::new(total, 15);
            v.scale(SCALE);

            const out = evaluate(&v);
            const code = match out {
                Outcome::Zero => 0,
                Outcome::Small(n) => n,
                Outcome::Big(n) => n + 1000,
            };
            println(code);
            println((total as f64) / 2.0);
            println(code > 1000 && total == 15);
        }
    "#;
    let out = eval_jit("full_features.ura", src);
    assert_eq!(out, "1060\n7.5\ntrue\n");
}

#[test]
fn aot_builds_and_runs_standalone_native_binary() {
    let src = fs::read_to_string("examples/counter.ura").unwrap();
    let mut sm = SourceMap::new();
    let res = check_source(&mut sm, "examples/counter.ura", src);
    assert!(
        res.diagnostics.is_empty(),
        "{}",
        render_diagnostics(&res.diagnostics, &sm, false)
    );
    let mir = res.mir.expect("expected MIR");

    let bin_path = std::env::temp_dir().join(format!("uranio_aot_test_{}", std::process::id()));
    codegen::build_executable(&mir, &bin_path).expect("AOT build failed");

    let output = Command::new(&bin_path)
        .output()
        .expect("failed to execute AOT binary");
    let _ = fs::remove_file(&bin_path);

    assert!(
        output.status.success(),
        "AOT binary exited with status {:?}",
        output.status
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "35\n");
}
