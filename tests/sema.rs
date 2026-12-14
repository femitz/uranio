use std::fs;

use uranio::ast::UnaryOp;
use uranio::diagnostics::render_diagnostics;
use uranio::sema::hir::{HirExprKind, HirStmtKind};
use uranio::span::SourceMap;
use uranio::typecheck_source;

fn check_ok(name: &str, src: &str) -> uranio::sema::hir::HirProgram {
    let mut sm = SourceMap::new();
    let res = typecheck_source(&mut sm, name, src);
    assert!(
        res.diagnostics.is_empty(),
        "expected no diagnostics for {name}, got:\n{}",
        render_diagnostics(&res.diagnostics, &sm, false)
    );
    res.hir.expect("expected HIR")
}

fn check_err_codes(name: &str, src: &str) -> (Vec<&'static str>, String) {
    let mut sm = SourceMap::new();
    let res = typecheck_source(&mut sm, name, src);
    let rendered = render_diagnostics(&res.diagnostics, &sm, false);
    let codes = res.diagnostics.iter().map(|d| d.code).collect();
    (codes, rendered)
}

#[test]
fn type_checks_all_example_files() {
    let paths = [
        "examples/counter.ura",
        "examples/fibonacci.ura",
        "examples/errors/use_after_move.ura",
        "examples/errors/borrow_conflict.ura",
    ];
    for path in paths {
        let src = fs::read_to_string(path).unwrap_or_else(|e| panic!("failed to read {path}: {e}"));
        let hir = check_ok(path, &src);
        assert!(!hir.functions.is_empty());
    }
}

#[test]
fn auto_borrow_and_auto_deref_are_explicit_in_hir() {
    let src = fs::read_to_string("examples/counter.ura").unwrap();
    let hir = check_ok("examples/counter.ura", &src);

    // Em `Counter::inc(&mut self, delta: i64)`, `self.value += delta` deve ter Deref explícito
    let inc_fn = hir
        .functions
        .iter()
        .find(|f| f.name == "inc")
        .expect("missing inc method");
    let HirStmtKind::Expr(assign_expr) = &inc_fn.body.stmts[0].kind else {
        panic!("expected assign stmt");
    };
    let HirExprKind::Assign { target, .. } = &assign_expr.kind else {
        panic!("expected Assign");
    };
    let HirExprKind::Field { object, field_idx } = &target.kind else {
        panic!("expected Field");
    };
    assert_eq!(*field_idx, 0);
    assert!(matches!(
        object.kind,
        HirExprKind::Unary {
            op: UnaryOp::Deref,
            ..
        }
    ));

    // Em `main`, `counter.inc(25)` deve ter auto-borrow `&mut counter` explícito
    let main_fn = hir
        .functions
        .iter()
        .find(|f| f.name == "main")
        .expect("missing main");
    let HirStmtKind::Expr(call_expr) = &main_fn.body.stmts[1].kind else {
        panic!("expected call stmt");
    };
    let HirExprKind::Call { args, .. } = &call_expr.kind else {
        panic!("expected Call");
    };
    assert!(matches!(
        args[0].kind,
        HirExprKind::Borrow { mutable: true, .. }
    ));
}

#[test]
fn copy_vs_move_classification_matches_spec() {
    let src = r#"
        struct Point { x: i64, y: i64 }
        enum Flag { On, Off }
        fun dummy(a: &string, b: &mut i64, p: Point, f: Flag): void {}
    "#;
    let hir = check_ok("copy_move.ura", src);
    let t = &hir.types;

    assert!(t.is_copy(t.i64_ty));
    assert!(t.is_copy(t.f64_ty));
    assert!(t.is_copy(t.bool_ty));
    assert!(t.is_copy(t.void_ty));
    assert!(!t.is_copy(t.string_ty));

    let sig = &t.functions[0];
    assert!(t.is_copy(sig.params[0].ty)); // &string -> Copy
    assert!(!t.is_copy(sig.params[1].ty)); // &mut i64 -> Move
    assert!(!t.is_copy(sig.params[2].ty)); // struct -> Move
    assert!(!t.is_copy(sig.params[3].ty)); // enum -> Move
}

#[test]
fn local_inference_and_loop_break_value_type() {
    let src = r#"
        fun find_limit(): i32 {
            let x: i32 = 0;
            const res = loop {
                x += 1;
                if x == 10 {
                    break x;
                }
            };
            res
        }
    "#;
    let hir = check_ok("loop_break.ura", src);
    assert_eq!(hir.functions[0].ret_ty, hir.types.i32_ty);
}

#[test]
fn rejects_implicit_numeric_coercion_and_mismatched_return() {
    let src = r#"
        fun bad(a: i32, b: i64): i64 {
            const c = a + b;
            true
        }
    "#;
    let (codes, rendered) = check_err_codes("mismatch.ura", src);
    assert!(codes.iter().filter(|&&c| c == "E0201").count() >= 2, "output:\n{rendered}");
}

#[test]
fn allows_explicit_cast_between_numeric_types() {
    let src = r#"
        fun mix(a: i32, b: i64): f64 {
            const sum = (a as i64) + b;
            sum as f64
        }
    "#;
    check_ok("cast_ok.ura", src);
}

#[test]
fn rejects_non_exhaustive_match_on_enum_and_bool() {
    let src = r#"
        enum Color { Red, Green, Blue }

        fun name(c: Color): i64 {
            match c {
                Color::Red => 1,
                Color::Green => 2,
            }
        }

        fun flag(b: bool): i64 {
            match b {
                true => 1,
            }
        }
    "#;
    let (codes, rendered) = check_err_codes("non_exhaustive.ura", src);
    assert_eq!(
        codes.iter().filter(|&&c| c == "E0209").count(),
        2,
        "output:\n{rendered}"
    );
    assert!(rendered.contains("Color::Blue"), "output:\n{rendered}");
}

#[test]
fn rejects_mut_method_on_immutable_ref() {
    let src = r#"
        struct Boxed { v: i64 }
        impl Boxed {
            fun set(&mut self, n: i64): void { self.v = n; }
        }
        fun bad(b: &Boxed): void {
            b.set(42);
        }
    "#;
    let (codes, rendered) = check_err_codes("immut_method.ura", src);
    assert!(codes.contains(&"E0204"), "output:\n{rendered}");
}

#[test]
fn rejects_reference_field_in_struct_and_ambiguous_ref_return() {
    let src = r#"
        struct BadView {
            s: &string,
        }

        fun pick(a: &i64, b: &i64): &i64 {
            a
        }

        fun ok_single(a: &i64): &i64 {
            a
        }
    "#;
    let (codes, rendered) = check_err_codes("lifetimes_v1.ura", src);
    assert!(codes.contains(&"E0210"), "output:\n{rendered}");
    assert!(codes.contains(&"E0306"), "output:\n{rendered}");
}

#[test]
fn rejects_missing_struct_fields_and_break_outside_loop() {
    let src = r#"
        struct Pair { a: i64, b: i64 }
        fun bad(): void {
            const p = Pair { a: 1 };
            break;
        }
    "#;
    let (codes, rendered) = check_err_codes("struct_and_break.ura", src);
    assert!(codes.contains(&"E0203"), "output:\n{rendered}");
    assert!(codes.contains(&"E0205"), "output:\n{rendered}");
}
