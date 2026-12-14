use std::fs;

use uranio::check_source;
use uranio::diagnostics::render_diagnostics;
use uranio::mir::pretty::format_program;
use uranio::mir::{MirProgram, TerminatorKind};
use uranio::span::SourceMap;

fn borrow_ok(name: &str, src: &str) -> MirProgram {
    let mut sm = SourceMap::new();
    let res = check_source(&mut sm, name, src);
    assert!(
        res.diagnostics.is_empty(),
        "expected borrowck success for {name}, got:\n{}",
        render_diagnostics(&res.diagnostics, &sm, false)
    );
    res.mir.expect("expected MIR")
}

fn borrow_err(name: &str, src: &str) -> (Vec<&'static str>, String) {
    let mut sm = SourceMap::new();
    let res = check_source(&mut sm, name, src);
    let rendered = render_diagnostics(&res.diagnostics, &sm, false);
    let codes = res.diagnostics.iter().map(|d| d.code).collect();
    (codes, rendered)
}

#[test]
fn valid_example_files_pass_nll_borrow_checker() {
    for path in ["examples/counter.ura", "examples/fibonacci.ura"] {
        let src = fs::read_to_string(path).unwrap();
        let mir = borrow_ok(path, &src);
        let dumped = format_program(&mir);
        assert!(dumped.contains("fun main"));
    }
}

#[test]
fn example_use_after_move_fails_with_e0301() {
    let path = "examples/errors/use_after_move.ura";
    let src = fs::read_to_string(path).unwrap();
    let (codes, rendered) = borrow_err(path, &src);
    assert!(codes.contains(&"E0301"), "output:\n{rendered}");
    assert!(rendered.contains("value moved here"), "output:\n{rendered}");
    assert!(
        rendered.contains("value used here after move"),
        "output:\n{rendered}"
    );
}

#[test]
fn example_borrow_conflict_fails_with_e0302() {
    let path = "examples/errors/borrow_conflict.ura";
    let src = fs::read_to_string(path).unwrap();
    let (codes, rendered) = borrow_err(path, &src);
    assert!(codes.contains(&"E0302"), "output:\n{rendered}");
    assert!(
        rendered.contains("immutable borrow occurs here"),
        "output:\n{rendered}"
    );
    assert!(
        rendered.contains("mutable borrow occurs here"),
        "output:\n{rendered}"
    );
    assert!(
        rendered.contains("immutable borrow later used here"),
        "output:\n{rendered}"
    );
}

#[test]
fn nll_allows_mutation_after_last_use_and_multiple_shared_borrows() {
    let src = r#"
        fun main() {
            let x = 10;
            const r1 = &x;
            const r2 = &x;
            println(*r1);
            println(*r2);
            // Último uso de r1 e r2 acabou acima -> NLL libera `x`!
            x = 20;
            const m = &mut x;
            *m = 30;
            println(*m);
            println(x);
        }
    "#;
    borrow_ok("nll_ok.ura", src);
}

#[test]
fn rejects_two_overlapping_mutable_borrows() {
    let src = r#"
        fun main() {
            let x = 10;
            const m1 = &mut x;
            const m2 = &mut x;
            *m1 = 1;
            *m2 = 2;
        }
    "#;
    let (codes, rendered) = borrow_err("two_mut.ura", src);
    assert!(codes.contains(&"E0302"), "output:\n{rendered}");
    assert!(
        rendered.contains("more than once at a time"),
        "output:\n{rendered}"
    );
}

#[test]
fn rejects_assigning_and_moving_while_borrowed() {
    let src = r#"
        fun consume(s: string): void {
            println(s);
        }
        fun main() {
            let x = 1;
            const rx = &x;
            x = 2;
            println(*rx);

            const s = "Uranio";
            const rs = &s;
            consume(s);
            println(rs);
        }
    "#;
    let (codes, rendered) = borrow_err("assign_move_borrowed.ura", src);
    assert!(
        codes.iter().filter(|&&c| c == "E0303").count() >= 2,
        "output:\n{rendered}"
    );
}

#[test]
fn allows_disjoint_struct_field_mut_borrows_and_rejects_overlapping() {
    let ok_src = r#"
        struct Pair { a: i64, b: i64 }
        fun main() {
            let p = Pair { a: 1, b: 2 };
            const ra = &mut p.a;
            const rb = &mut p.b;
            *ra = 10;
            *rb = 20;
            println(p.a + p.b);
        }
    "#;
    borrow_ok("disjoint_fields.ura", ok_src);

    let bad_src = r#"
        struct Pair { a: i64, b: i64 }
        fun main() {
            let p = Pair { a: 1, b: 2 };
            const ra = &p.a;
            const rp = &mut p;
            rp.b = 9;
            println(*ra);
        }
    "#;
    let (codes, rendered) = borrow_err("overlap_fields.ura", bad_src);
    assert!(codes.contains(&"E0302"), "output:\n{rendered}");
}

#[test]
fn partial_move_allows_unmoved_field_but_rejects_moved_field_and_whole_struct() {
    let ok_src = r#"
        struct User { name: string, age: i64 }
        fun consume(s: string): void { println(s); }
        fun main() {
            const u = User { name: "Ana", age: 30 };
            consume(u.name);
            println(u.age);
        }
    "#;
    borrow_ok("partial_move_ok.ura", ok_src);

    let bad_src = r#"
        struct User { name: string, age: i64 }
        fun consume(s: string): void { println(s); }
        fun take_user(u: User): void { println(u.age); }
        fun main() {
            const u = User { name: "Ana", age: 30 };
            consume(u.name);
            take_user(u);
        }
    "#;
    let (codes, rendered) = borrow_err("partial_move_bad.ura", bad_src);
    assert!(codes.contains(&"E0301"), "output:\n{rendered}");
    assert!(rendered.contains("partially moved"), "output:\n{rendered}");
}

#[test]
fn allows_reinitialization_of_let_variable_after_move() {
    let src = r#"
        fun consume(s: string): void { println(s); }
        fun main() {
            let s = "first";
            consume(s);
            s = "second";
            consume(s);
        }
    "#;
    borrow_ok("reinit_after_move.ura", src);
}

#[test]
fn rejects_dangling_reference_on_return_and_inner_scope() {
    let ret_dangling = r#"
        fun bad(dummy: &i64): &i64 {
            const local = 42;
            &local
        }
    "#;
    let (codes1, rendered1) = borrow_err("ret_dangling.ura", ret_dangling);
    assert!(codes1.contains(&"E0304"), "output:\n{rendered1}");

    let scope_dangling = r#"
        fun main() {
            const outer = 1;
            let r = &outer;
            {
                const inner = 2;
                r = &inner;
            }
            println(*r);
        }
    "#;
    let (codes2, rendered2) = borrow_err("scope_dangling.ura", scope_dangling);
    assert!(codes2.contains(&"E0304"), "output:\n{rendered2}");
}

#[test]
fn rejects_mutating_const_and_mut_borrowing_const_and_writing_through_shared_ref() {
    let src = r#"
        fun write_ref(r: &i64): void {
            *r = 99;
        }
        fun main() {
            const x = 10;
            x = 20;
            const m = &mut x;
            *m = 30;
        }
    "#;
    let (codes, rendered) = borrow_err("const_mut.ura", src);
    assert!(
        codes.iter().filter(|&&c| c == "E0305").count() >= 3,
        "output:\n{rendered}"
    );
}

#[test]
fn drop_elaboration_emits_unconditional_omitted_and_conditional_drops() {
    let src = r#"
        fun consume(s: string): void { println(s); }

        fun drop_unmoved(): void {
            const s = "stay";
            println(&s);
        }

        fun no_drop_when_moved(): void {
            const s = "gone";
            consume(s);
        }

        fun conditional_drop(cond: bool): void {
            const s = "maybe";
            if cond {
                consume(s);
            }
        }
    "#;
    let mir = borrow_ok("drops.ura", src);

    // 1. `drop_unmoved` deve conter pelo menos um TerminatorKind::Drop
    let f1 = mir.bodies.iter().find(|b| b.name == "drop_unmoved").unwrap();
    let f1_drops = f1
        .basic_blocks
        .iter()
        .filter(|bb| matches!(bb.terminator.kind, TerminatorKind::Drop { .. }))
        .count();
    assert!(f1_drops >= 1, "expected drop in drop_unmoved:\n{}", format_program(&mir));

    // 2. `no_drop_when_moved` não deve dropar `s` (pois foi movido para `consume`)
    let f2 = mir
        .bodies
        .iter()
        .find(|b| b.name == "no_drop_when_moved")
        .unwrap();
    let f2_drops = f2
        .basic_blocks
        .iter()
        .filter(|bb| matches!(bb.terminator.kind, TerminatorKind::Drop { .. }))
        .count();
    assert_eq!(f2_drops, 0, "expected 0 drops in no_drop_when_moved:\n{}", format_program(&mir));

    // 3. `conditional_drop` deve criar drop flag e Drop condicional!
    let f3 = mir
        .bodies
        .iter()
        .find(|b| b.name == "conditional_drop")
        .unwrap();
    let has_flag = f3
        .locals
        .iter()
        .any(|l| l.name.as_deref().is_some_and(|n| n.starts_with("__drop_flag_")));
    let f3_drops = f3
        .basic_blocks
        .iter()
        .filter(|bb| matches!(bb.terminator.kind, TerminatorKind::Drop { .. }))
        .count();
    assert!(has_flag, "expected drop flag in conditional_drop:\n{}", format_program(&mir));
    assert!(f3_drops >= 1, "expected conditional drop in conditional_drop");
}
