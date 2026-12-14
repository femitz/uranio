use std::fmt::Write;

use crate::ast::{BinaryOp, Mutability, UnaryOp};
use crate::mir::*;
use crate::types::TypeArena;

/// Formata um `MirProgram` de maneira legível (estilo MIR do `rustc`) para `uranio dump-mir`.
pub fn format_program(mir: &MirProgram) -> String {
    let mut out = String::new();
    for (idx, body) in mir.bodies.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        format_body(&mir.types, body, &mut out);
    }
    out
}

pub fn format_body(types: &TypeArena, body: &Body, out: &mut String) {
    let sig = &types.functions[body.func_id.0];
    let params: Vec<String> = (1..=body.arg_count)
        .map(|i| {
            let decl = &body.locals[i];
            let name = decl.name.as_deref().unwrap_or("_");
            format!("_{i} ({name}): {}", types.display(decl.ty))
        })
        .collect();

    let _ = writeln!(
        out,
        "fun {}({}): {} {{",
        body.name,
        params.join(", "),
        types.display(sig.ret)
    );

    // Declarações de locais
    for (idx, decl) in body.locals.iter().enumerate() {
        if idx >= 1 && idx <= body.arg_count {
            continue;
        }
        let kw = match decl.mutability {
            Mutability::Const => "const",
            Mutability::Let => "let",
        };
        let label = match &decl.name {
            Some(n) => format!(" // {n}"),
            None if idx == 0 => " // return".to_string(),
            None => String::new(),
        };
        let _ = writeln!(out, "    {kw} _{idx}: {};{label}", types.display(decl.ty));
    }

    // Blocos básicos
    for (bb_idx, bb) in body.basic_blocks.iter().enumerate() {
        let _ = writeln!(out, "\n    bb{bb_idx}: {{");
        for stmt in &bb.statements {
            match &stmt.kind {
                StatementKind::Assign(place, rvalue) => {
                    let _ = writeln!(
                        out,
                        "        {} = {};",
                        fmt_place(place),
                        fmt_rvalue(types, rvalue)
                    );
                }
                StatementKind::StorageLive(local) => {
                    let _ = writeln!(out, "        StorageLive(_{});", local.0);
                }
                StatementKind::StorageDead(local) => {
                    let _ = writeln!(out, "        StorageDead(_{});", local.0);
                }
                StatementKind::Nop => {
                    let _ = writeln!(out, "        nop;");
                }
            }
        }
        let _ = writeln!(out, "        {};", fmt_terminator(types, &bb.terminator));
        let _ = writeln!(out, "    }}");
    }

    let _ = writeln!(out, "}}");
}

pub fn fmt_place(place: &Place) -> String {
    let mut s = format!("_{}", place.local.0);
    for elem in &place.projection {
        match elem {
            PlaceElem::Deref => s = format!("(*{s})"),
            PlaceElem::Field(i) => s = format!("{s}.{i}"),
            PlaceElem::Downcast(v) => s = format!("({s} as variant#{v})"),
        }
    }
    s
}

fn fmt_operand(op: &Operand) -> String {
    match op {
        Operand::Copy(p) => format!("copy {}", fmt_place(p)),
        Operand::Move(p) => format!("move {}", fmt_place(p)),
        Operand::Const(cv) => match cv {
            ConstValue::Int(v, _) => format!("{v}"),
            ConstValue::Float(v, _) => format!("{v}"),
            ConstValue::Bool(b) => format!("{b}"),
            ConstValue::Char(c) => format!("{c:?}"),
            ConstValue::String(s) => format!("{s:?}"),
            ConstValue::Void => "void".to_string(),
            ConstValue::ConstItem(cid) => format!("const#{}", cid.0),
        },
    }
}

fn fmt_rvalue(types: &TypeArena, rv: &Rvalue) -> String {
    match rv {
        Rvalue::Use(op) => fmt_operand(op),
        Rvalue::Ref { kind, place } => match kind {
            BorrowKind::Shared => format!("&{}", fmt_place(place)),
            BorrowKind::Mut => format!("&mut {}", fmt_place(place)),
        },
        Rvalue::UnaryOp(op, operand) => {
            let sym = match op {
                UnaryOp::Neg => "-",
                UnaryOp::Not => "!",
                UnaryOp::Deref => "*",
            };
            format!("{sym}{}", fmt_operand(operand))
        }
        Rvalue::BinaryOp(op, l, r) => {
            let sym = match op {
                BinaryOp::Add => "+",
                BinaryOp::Sub => "-",
                BinaryOp::Mul => "*",
                BinaryOp::Div => "/",
                BinaryOp::Rem => "%",
                BinaryOp::Eq => "==",
                BinaryOp::Ne => "!=",
                BinaryOp::Lt => "<",
                BinaryOp::Le => "<=",
                BinaryOp::Gt => ">",
                BinaryOp::Ge => ">=",
                BinaryOp::And => "&&",
                BinaryOp::Or => "||",
                BinaryOp::BitAnd => "&",
                BinaryOp::BitOr => "|",
                BinaryOp::BitXor => "^",
                BinaryOp::Shl => "<<",
                BinaryOp::Shr => ">>",
            };
            format!("{} {sym} {}", fmt_operand(l), fmt_operand(r))
        }
        Rvalue::Cast(op, ty) => format!("{} as {}", fmt_operand(op), types.display(*ty)),
        Rvalue::Aggregate(kind, ops) => {
            let args: Vec<String> = ops.iter().map(fmt_operand).collect();
            match kind {
                AggregateKind::Struct(sid) => {
                    format!("{} {{ {} }}", types.structs[sid.0].name, args.join(", "))
                }
                AggregateKind::EnumVariant(eid, vidx) => {
                    let edef = &types.enums[eid.0];
                    format!(
                        "{}::{}({})",
                        edef.name,
                        edef.variants[*vidx].name,
                        args.join(", ")
                    )
                }
            }
        }
        Rvalue::Discriminant(place) => format!("discriminant({})", fmt_place(place)),
    }
}

fn fmt_terminator(types: &TypeArena, term: &Terminator) -> String {
    match &term.kind {
        TerminatorKind::Goto { target } => format!("goto -> bb{}", target.0),
        TerminatorKind::SwitchInt {
            discr,
            targets,
            otherwise,
        } => {
            let arms: Vec<String> = targets
                .iter()
                .map(|(v, bb)| format!("{v}: bb{}", bb.0))
                .collect();
            format!(
                "switchInt({}) -> [{}, otherwise: bb{}]",
                fmt_operand(discr),
                arms.join(", "),
                otherwise.0
            )
        }
        TerminatorKind::Call {
            func,
            args,
            destination,
            target,
        } => {
            let a: Vec<String> = args.iter().map(fmt_operand).collect();
            format!(
                "{} = {}({}) -> bb{}",
                fmt_place(destination),
                types.functions[func.0].name,
                a.join(", "),
                target.0
            )
        }
        TerminatorKind::BuiltinCall {
            builtin,
            args,
            destination,
            target,
        } => {
            let a: Vec<String> = args.iter().map(fmt_operand).collect();
            format!(
                "{} = builtin::{builtin:?}({}) -> bb{}",
                fmt_place(destination),
                a.join(", "),
                target.0
            )
        }
        TerminatorKind::Drop { place, target } => {
            format!("drop({}) -> bb{}", fmt_place(place), target.0)
        }
        TerminatorKind::Return => "return".to_string(),
        TerminatorKind::Unreachable => "unreachable".to_string(),
    }
}
