use std::collections::HashMap;

use crate::ast::Mutability;
use crate::borrowck::move_check::{MoveAnalysis, step_stmt_move};
use crate::lexer::token::PrimitiveKind;
use crate::mir::*;
use crate::types::{Type, TypeArena, TypeId, VariantFieldsDef};

/// Retorna `true` se valores do tipo `ty` possuem recursos na heap que precisam de `drop`.
pub fn needs_drop(types: &TypeArena, ty: TypeId) -> bool {
    match types.get(ty) {
        Type::Primitive(PrimitiveKind::String) => true,
        Type::Struct(sid) => types.structs[sid.0]
            .fields
            .iter()
            .any(|f| needs_drop(types, f.ty)),
        Type::Enum(eid) => types.enums[eid.0].variants.iter().any(|v| match &v.fields {
            VariantFieldsDef::Unit => false,
            VariantFieldsDef::Tuple(tys) => tys.iter().any(|&t| needs_drop(types, t)),
            VariantFieldsDef::Struct(flds) => flds.iter().any(|f| needs_drop(types, f.ty)),
        }),
        _ => false,
    }
}

/// Insere `TerminatorKind::Drop` no MIR antes de `StorageDead` e antes de `Return` (para parâmetros owned).
///
/// - Definitivamente inicializado -> `Drop` incondicional.
/// - Definitivamente movido/não-inicializado -> nenhum `Drop` emitido.
/// - Condicionalmente movido (ex.: movido em apenas um ramo de `if`) -> aloca *drop flag* booleana
///   na stack e emite `Drop` condicional.
pub fn elaborate_drops(types: &TypeArena, body: &mut Body, moves: &MoveAnalysis) {
    // 1. Identifica locais que precisam de drop flag dinâmica (talvez movidos no ponto de saída)
    let mut needs_flag: HashMap<LocalId, LocalId> = HashMap::new();
    let original_bb_count = body.basic_blocks.len();

    for bb_idx in 0..original_bb_count {
        if !moves.reachable[bb_idx] {
            continue;
        }
        let mut state = moves.entry_states[bb_idx].clone();
        let stmts = body.basic_blocks[bb_idx].statements.clone();
        for stmt in &stmts {
            if let StatementKind::StorageDead(local) = stmt.kind {
                let ty = body.locals[local.0].ty;
                // Se houve apenas partial moves de campos de struct (sem uninit do local inteiro),
                // tratamos campo-a-campo sem precisar de drop flag do struct inteiro.
                let has_partial_move = state
                    .moved_places
                    .keys()
                    .any(|p| p.local == local && !p.projection.is_empty());
                if needs_drop(types, ty)
                    && state.is_maybe_init(local)
                    && !state.is_definitely_init(local)
                    && !(has_partial_move && !state.maybe_uninit.contains(&local))
                {
                    needs_flag.entry(local).or_insert_with(|| {
                        let flag_id = LocalId(body.locals.len());
                        body.locals.push(LocalDecl {
                            ty: types.bool_ty,
                            mutability: Mutability::Let,
                            name: Some(format!("__drop_flag_{}", local.0)),
                            is_temp: true,
                            span: body.locals[local.0].span,
                        });
                        flag_id
                    });
                }
            }
            step_stmt_move(stmt, &mut state, body, types);
        }
    }

    // 2. Se houver drop flags, instrumenta inicialização (false na entrada), assign (true) e move (false)
    if !needs_flag.is_empty() {
        let entry_span = body.span;
        let mut init_stmts = Vec::new();
        for &flag_id in needs_flag.values() {
            init_stmts.push(Statement {
                kind: StatementKind::Assign(
                    Place::from_local(flag_id),
                    Rvalue::Use(Operand::Const(ConstValue::Bool(false))),
                ),
                span: entry_span,
            });
        }
        body.basic_blocks[0].statements.splice(0..0, init_stmts);

        for bb_idx in 0..body.basic_blocks.len() {
            let mut new_stmts = Vec::new();
            let old_stmts = std::mem::take(&mut body.basic_blocks[bb_idx].statements);
            for stmt in old_stmts {
                let span = stmt.span;
                // Antes do statement: se o rvalue move algum local com flag, marca flag = false
                let mut post_updates = Vec::new();
                if let StatementKind::Assign(target, rvalue) = &stmt.kind {
                    mark_moved_flags_in_rvalue(rvalue, &needs_flag, span, &mut post_updates);
                    if target.projection.is_empty()
                        && let Some(&flag_id) = needs_flag.get(&target.local)
                    {
                        post_updates.push(Statement {
                            kind: StatementKind::Assign(
                                Place::from_local(flag_id),
                                Rvalue::Use(Operand::Const(ConstValue::Bool(true))),
                            ),
                            span,
                        });
                    }
                }
                new_stmts.push(stmt);
                new_stmts.extend(post_updates);
            }
            // Se o terminator move algum local com flag (ex.: argumento de Call), marca flag = false antes!
            let term = &body.basic_blocks[bb_idx].terminator;
            let mut pre_term = Vec::new();
            match &term.kind {
                TerminatorKind::Call { args, .. } | TerminatorKind::BuiltinCall { args, .. } => {
                    for arg in args {
                        if let Operand::Move(p) = arg
                            && p.projection.is_empty()
                            && let Some(&flag_id) = needs_flag.get(&p.local)
                        {
                            pre_term.push(Statement {
                                kind: StatementKind::Assign(
                                    Place::from_local(flag_id),
                                    Rvalue::Use(Operand::Const(ConstValue::Bool(false))),
                                ),
                                span: term.span,
                            });
                        }
                    }
                }
                _ => {}
            }
            new_stmts.extend(pre_term);
            body.basic_blocks[bb_idx].statements = new_stmts;
        }
    }

    // 3. Reinsere `TerminatorKind::Drop` antes de cada `StorageDead` aplicável dividindo blocos
    // Recalculamos para blocos originais (índices 0..original_bb_count)
    for bb_idx in 0..original_bb_count {
        if !moves.reachable[bb_idx] {
            continue;
        }

        let mut state = moves.entry_states[bb_idx].clone();
        let mut cur_bb = bb_idx;
        let orig_stmts = std::mem::take(&mut body.basic_blocks[cur_bb].statements);
        let orig_term = body.basic_blocks[cur_bb].terminator.clone();

        for stmt in orig_stmts {
            let mut drop_places: Vec<(Place, Option<LocalId>)> = Vec::new();
            if let StatementKind::StorageDead(local) = stmt.kind {
                let ty = body.locals[local.0].ty;
                if needs_drop(types, ty) && state.is_maybe_init(local) {
                    let has_partial_move = state
                        .moved_places
                        .keys()
                        .any(|p| p.local == local && !p.projection.is_empty());

                    if state.is_definitely_init(local) {
                        drop_places.push((Place::from_local(local), None));
                    } else if has_partial_move && !state.maybe_uninit.contains(&local) {
                        // Partial move em struct: dropa apenas os campos ainda inicializados!
                        if let Type::Struct(sid) = *types.get(ty) {
                            let fields = &types.structs[sid.0].fields;
                            for (fidx, fdef) in fields.iter().enumerate().rev() {
                                if !needs_drop(types, fdef.ty) {
                                    continue;
                                }
                                let field_place =
                                    Place::from_local(local).project(PlaceElem::Field(fidx));
                                let field_moved = state
                                    .moved_places
                                    .keys()
                                    .any(|mp| mp.overlaps(&field_place));
                                if !field_moved {
                                    drop_places.push((field_place, None));
                                }
                            }
                        }
                    } else if let Some(&flag_id) = needs_flag.get(&local) {
                        drop_places.push((Place::from_local(local), Some(flag_id)));
                    }
                }
            }

            for (drop_place, maybe_flag) in drop_places {
                let span = stmt.span;
                let cont_bb = BasicBlockId(body.basic_blocks.len());
                body.basic_blocks.push(BasicBlockData {
                    statements: Vec::new(),
                    terminator: orig_term.clone(),
                });

                if let Some(flag_id) = maybe_flag {
                    let drop_bb = BasicBlockId(body.basic_blocks.len());
                    body.basic_blocks.push(BasicBlockData {
                        statements: Vec::new(),
                        terminator: Terminator {
                            kind: TerminatorKind::Drop {
                                place: drop_place,
                                target: cont_bb,
                            },
                            span,
                        },
                    });
                    body.basic_blocks[cur_bb].terminator = Terminator {
                        kind: TerminatorKind::SwitchInt {
                            discr: Operand::Copy(Place::from_local(flag_id)),
                            targets: vec![(0, cont_bb)],
                            otherwise: drop_bb,
                        },
                        span,
                    };
                } else {
                    body.basic_blocks[cur_bb].terminator = Terminator {
                        kind: TerminatorKind::Drop {
                            place: drop_place,
                            target: cont_bb,
                        },
                        span,
                    };
                }

                cur_bb = cont_bb.0;
            }

            // Só atualiza o move_state nos statements originais (ignora updates sintéticos de flag)
            let is_flag_assign = matches!(
                &stmt.kind,
                StatementKind::Assign(p, _) if needs_flag.values().any(|&f| f == p.local)
            );
            if !is_flag_assign {
                step_stmt_move(&stmt, &mut state, body, types);
            }
            body.basic_blocks[cur_bb].statements.push(stmt);
        }

        // Em `Return`, libera parâmetros owned que ainda estejam inicializados (ordem LIFO)
        if matches!(orig_term.kind, TerminatorKind::Return) {
            let mut owned_params = Vec::new();
            for p_idx in (1..=body.arg_count).rev() {
                let local = LocalId(p_idx);
                if needs_drop(types, body.locals[p_idx].ty) && state.is_definitely_init(local) {
                    owned_params.push(local);
                }
            }
            for param_local in owned_params {
                let cont_bb = BasicBlockId(body.basic_blocks.len());
                body.basic_blocks.push(BasicBlockData {
                    statements: Vec::new(),
                    terminator: orig_term.clone(),
                });
                body.basic_blocks[cur_bb].terminator = Terminator {
                    kind: TerminatorKind::Drop {
                        place: Place::from_local(param_local),
                        target: cont_bb,
                    },
                    span: orig_term.span,
                };
                cur_bb = cont_bb.0;
            }
        }

        body.basic_blocks[cur_bb].terminator = orig_term;
    }
}

fn mark_moved_flags_in_rvalue(
    rv: &Rvalue,
    needs_flag: &HashMap<LocalId, LocalId>,
    span: crate::span::Span,
    out: &mut Vec<Statement>,
) {
    let mut check_op = |op: &Operand| {
        if let Operand::Move(p) = op
            && p.projection.is_empty()
            && let Some(&flag_id) = needs_flag.get(&p.local)
        {
            out.push(Statement {
                kind: StatementKind::Assign(
                    Place::from_local(flag_id),
                    Rvalue::Use(Operand::Const(ConstValue::Bool(false))),
                ),
                span,
            });
        }
    };
    match rv {
        Rvalue::Use(op) | Rvalue::UnaryOp(_, op) | Rvalue::Cast(op, _) => check_op(op),
        Rvalue::BinaryOp(_, l, r) => {
            check_op(l);
            check_op(r);
        }
        Rvalue::Aggregate(_, ops) => {
            for op in ops {
                check_op(op);
            }
        }
        Rvalue::Ref { .. } | Rvalue::Discriminant(_) => {}
    }
}
