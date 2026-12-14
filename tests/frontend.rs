use std::fs;

use uranio::ast::*;
use uranio::diagnostics::render_diagnostics;
use uranio::lexer::token::PrimitiveKind;
use uranio::parse_source;
use uranio::span::SourceMap;

#[test]
fn parses_all_example_ura_files_without_syntax_errors() {
    let paths = [
        "examples/counter.ura",
        "examples/fibonacci.ura",
        "examples/errors/use_after_move.ura",
        "examples/errors/borrow_conflict.ura",
    ];

    for path in paths {
        let src = fs::read_to_string(path).unwrap_or_else(|e| panic!("failed to read {path}: {e}"));
        let mut sm = SourceMap::new();
        let res = parse_source(&mut sm, path, src);
        assert!(
            res.diagnostics.is_empty(),
            "unexpected diagnostics in {path}:\n{}",
            render_diagnostics(&res.diagnostics, &sm, false)
        );
        assert!(
            !res.program.items.is_empty(),
            "expected items in {path}"
        );
    }
}

#[test]
fn parses_const_let_colon_return_string_and_void() {
    let src = r#"
        const LIMIT: i64 = 100;

        fun greet(name: &string): void {
            let count: int = 0;
            const msg = "hello\nworld";
            count += 1;
            println(msg);
            println(name);
        }
    "#;

    let mut sm = SourceMap::new();
    let res = parse_source(&mut sm, "test.ura", src);
    assert!(
        res.diagnostics.is_empty(),
        "{}",
        render_diagnostics(&res.diagnostics, &sm, false)
    );
    assert_eq!(res.program.items.len(), 2);

    let ItemKind::Function(func) = &res.program.items[1].kind else {
        panic!("expected function item");
    };
    assert_eq!(func.name.name, "greet");
    assert_eq!(
        func.return_type.as_ref().map(|t| &t.kind),
        Some(&TypeKind::Primitive(PrimitiveKind::Void))
    );

    let Param::Typed { name, ty, .. } = &func.params[0] else {
        panic!("expected typed param");
    };
    assert_eq!(name.name, "name");
    assert!(matches!(
        &ty.kind,
        TypeKind::Ref {
            mutable: false,
            inner
        } if matches!(inner.kind, TypeKind::Primitive(PrimitiveKind::String))
    ));
}

#[test]
fn operator_precedence_and_cast_and_ranges() {
    let src = r#"
        fun calc(a: i64, b: i64): f64 {
            for i in 0..10 {
                let x = -a + b * 2;
                let y = x as f64;
            }
            (a + b * 3) as f64
        }
    "#;

    let mut sm = SourceMap::new();
    let res = parse_source(&mut sm, "prec.ura", src);
    assert!(
        res.diagnostics.is_empty(),
        "{}",
        render_diagnostics(&res.diagnostics, &sm, false)
    );

    let ItemKind::Function(func) = &res.program.items[0].kind else {
        panic!("expected function");
    };

    // Verifica que `0..10` não foi confundido com float literal `0.`
    let StmtKind::Expr(for_expr) = &func.body.stmts[0].kind else {
        panic!("expected for expr");
    };
    let ExprKind::For { iterable, body, .. } = &for_expr.kind else {
        panic!("expected ExprKind::For");
    };
    assert!(matches!(
        iterable.kind,
        ExprKind::Range {
            inclusive: false,
            ..
        }
    ));

    // Verifica precedência: `-a + (b * 2)`
    let StmtKind::VarDecl { init, .. } = &body.stmts[0].kind else {
        panic!("expected var decl");
    };
    let ExprKind::Binary {
        op: BinaryOp::Add,
        left,
        right,
    } = &init.kind
    else {
        panic!("expected Add at root, got {:?}", init.kind);
    };
    assert!(matches!(
        left.kind,
        ExprKind::Unary {
            op: UnaryOp::Neg,
            ..
        }
    ));
    assert!(matches!(
        right.kind,
        ExprKind::Binary {
            op: BinaryOp::Mul,
            ..
        }
    ));
}

#[test]
fn nested_block_comments_and_number_radices() {
    let src = r#"
        /* outer /* nested */ comment */
        fun nums(): i64 {
            const hex = 0xFF_u64;
            const bin = 0b1010_0101;
            const oct = 0o755;
            const flt = 3.14e-2f32;
            const ch = '\n';
            bin + oct
        }
    "#;

    let mut sm = SourceMap::new();
    let res = parse_source(&mut sm, "nums.ura", src);
    assert!(
        res.diagnostics.is_empty(),
        "{}",
        render_diagnostics(&res.diagnostics, &sm, false)
    );
}

#[test]
fn reports_rich_diagnostic_for_missing_semicolon() {
    let src = r#"
        fun main() {
            const x = 10
            const y = 20;
        }
    "#;

    let mut sm = SourceMap::new();
    let res = parse_source(&mut sm, "missing_semi.ura", src);
    assert!(!res.diagnostics.is_empty());
    let rendered = render_diagnostics(&res.diagnostics, &sm, false);
    assert!(rendered.contains("E0100"), "output:\n{rendered}");
    assert!(rendered.contains("missing_semi.ura"), "output:\n{rendered}");
}

#[test]
fn block_expr_statement_does_not_swallow_following_deref_or_negation() {
    let src = r#"
        fun check_stmt(cond: bool, ptr: &mut i64): i64 {
            if cond {
                *ptr = 1;
            }
            *ptr = 2;
            while false {
                *ptr = 3;
            }
            -*ptr
        }
    "#;

    let mut sm = SourceMap::new();
    let res = parse_source(&mut sm, "block_stmt.ura", src);
    assert!(
        res.diagnostics.is_empty(),
        "{}",
        render_diagnostics(&res.diagnostics, &sm, false)
    );

    let ItemKind::Function(func) = &res.program.items[0].kind else {
        panic!("expected function");
    };
    assert_eq!(func.body.stmts.len(), 3);
    assert!(matches!(
        func.body.tail_expr.as_deref().map(|e| &e.kind),
        Some(ExprKind::Unary {
            op: UnaryOp::Neg,
            ..
        })
    ));
}

#[test]
fn reports_lexical_errors_for_unterminated_string_and_comment() {
    let src = "fun main() { const s = \"unterminated\n /* open comment }";
    let mut sm = SourceMap::new();
    let res = parse_source(&mut sm, "lex_err.ura", src);
    let codes: Vec<&str> = res.diagnostics.iter().map(|d| d.code).collect();
    assert!(codes.contains(&"E0002"), "codes: {codes:?}");
    assert!(codes.contains(&"E0003"), "codes: {codes:?}");
}
