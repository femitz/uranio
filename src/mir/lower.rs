use std::collections::HashMap;

use crate::ast::{AssignOp, BinaryOp, Literal, Mutability, UnaryOp};
use crate::mir::*;
use crate::sema::hir::*;
use crate::span::Span;
use crate::types::{Type, TypeArena, TypeId};

pub fn lower_program(hir: &HirProgram) -> MirProgram {
    let consts = hir
        .consts
        .iter()
        .map(|c| eval_const_expr(&c.value, &hir.types))
        .collect();
    let mut bodies = Vec::with_capacity(hir.functions.len());
    for func in &hir.functions {
        let builder = MirBuilder::new(&hir.types, func);
        bodies.push(builder.build(func));
    }
    MirProgram {
        types: hir.types.clone(),
        consts,
        bodies,
    }
}

fn eval_const_expr(expr: &HirExpr, types: &TypeArena) -> ConstValue {
    match &expr.kind {
        HirExprKind::Literal(lit) => literal_to_const(lit, expr.ty),
        HirExprKind::Unary {
            op: UnaryOp::Neg,
            operand,
        } => match eval_const_expr(operand, types) {
            ConstValue::Int(v, ty) => ConstValue::Int((-(v as i64)) as u64 as u128, ty),
            ConstValue::Float(v, ty) => ConstValue::Float(-v, ty),
            other => other,
        },
        _ => ConstValue::Int(0, types.i64_ty),
    }
}

struct LoopTarget {
    continue_bb: BasicBlockId,
    break_bb: BasicBlockId,
    break_place: Place,
    scope_depth: usize,
}

struct MirBuilder<'a> {
    types: &'a TypeArena,
    locals: Vec<LocalDecl>,
    local_map: HashMap<LocalVarId, LocalId>,
    blocks: Vec<BasicBlockData>,
    current_bb: BasicBlockId,
    /// Pilha de escopos ativos (apenas locais que precisam de `StorageDead` ao sair do escopo).
    scopes: Vec<Vec<LocalId>>,
    loops: Vec<LoopTarget>,
}

impl<'a> MirBuilder<'a> {
    fn new(types: &'a TypeArena, func: &HirFunction) -> Self {
        let mut locals = Vec::new();
        // `_0` = slot de retorno
        locals.push(LocalDecl {
            ty: func.ret_ty,
            mutability: Mutability::Let,
            name: None,
            is_temp: true,
            span: func.span,
        });

        let mut local_map = HashMap::new();
        // `_1..=N` = parâmetros da função
        for &param_var in &func.params {
            let hlocal = &func.locals[param_var.0];
            let id = LocalId(locals.len());
            locals.push(LocalDecl {
                ty: hlocal.ty,
                mutability: hlocal.mutability,
                name: Some(hlocal.name.clone()),
                is_temp: false,
                span: hlocal.span,
            });
            local_map.insert(param_var, id);
        }

        // Demais variáveis declaradas na função
        for hlocal in &func.locals {
            local_map.entry(hlocal.id).or_insert_with(|| {
                let id = LocalId(locals.len());
                locals.push(LocalDecl {
                    ty: hlocal.ty,
                    mutability: hlocal.mutability,
                    name: Some(hlocal.name.clone()),
                    is_temp: false,
                    span: hlocal.span,
                });
                id
            });
        }

        let entry = BasicBlockData {
            statements: Vec::new(),
            terminator: Terminator {
                kind: TerminatorKind::Unreachable,
                span: func.span,
            },
        };

        Self {
            types,
            locals,
            local_map,
            blocks: vec![entry],
            current_bb: BasicBlockId(0),
            scopes: Vec::new(),
            loops: Vec::new(),
        }
    }

    fn build(mut self, func: &HirFunction) -> Body {
        let ret_place = Place::from_local(Body::return_local());
        self.lower_block_into(&func.body, ret_place);

        if !self.is_terminated(self.current_bb) {
            self.terminate(TerminatorKind::Return, func.span);
        }

        Body {
            func_id: func.id,
            name: func.name.clone(),
            arg_count: func.params.len(),
            locals: self.locals,
            basic_blocks: self.blocks,
            span: func.span,
        }
    }

    fn new_block(&mut self, span: Span) -> BasicBlockId {
        let id = BasicBlockId(self.blocks.len());
        self.blocks.push(BasicBlockData {
            statements: Vec::new(),
            terminator: Terminator {
                kind: TerminatorKind::Unreachable,
                span,
            },
        });
        id
    }

    fn new_temp(&mut self, ty: TypeId, span: Span) -> LocalId {
        let id = LocalId(self.locals.len());
        self.locals.push(LocalDecl {
            ty,
            mutability: Mutability::Let,
            name: None,
            is_temp: true,
            span,
        });
        if let Some(scope) = self.scopes.last_mut() {
            scope.push(id);
            self.push_stmt(StatementKind::StorageLive(id), span);
        }
        id
    }

    fn is_terminated(&self, bb: BasicBlockId) -> bool {
        !matches!(
            self.blocks[bb.0].terminator.kind,
            TerminatorKind::Unreachable
        )
    }

    fn push_stmt(&mut self, kind: StatementKind, span: Span) {
        if !self.is_terminated(self.current_bb) {
            self.blocks[self.current_bb.0]
                .statements
                .push(Statement { kind, span });
        }
    }

    fn terminate(&mut self, kind: TerminatorKind, span: Span) {
        if !self.is_terminated(self.current_bb) {
            self.blocks[self.current_bb.0].terminator = Terminator { kind, span };
        }
    }

    fn push_scope(&mut self) {
        self.scopes.push(Vec::new());
    }

    fn pop_scope(&mut self, span: Span) {
        if let Some(locals) = self.scopes.pop() {
            for local in locals.into_iter().rev() {
                self.push_stmt(StatementKind::StorageDead(local), span);
            }
        }
    }

    fn emit_storage_dead_down_to(&mut self, depth: usize, span: Span) {
        let locals: Vec<LocalId> = self.scopes[depth..]
            .iter()
            .rev()
            .flat_map(|scope| scope.iter().rev().copied())
            .collect();
        for local in locals {
            self.push_stmt(StatementKind::StorageDead(local), span);
        }
    }

    fn register_user_local_in_scope(&mut self, local: LocalId, span: Span) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.push(local);
        }
        self.push_stmt(StatementKind::StorageLive(local), span);
    }

    fn operand_for_place(&self, place: Place, ty: TypeId) -> Operand {
        if self.types.is_copy(ty) {
            Operand::Copy(place)
        } else {
            Operand::Move(place)
        }
    }

    fn lower_block_into(&mut self, block: &HirBlock, dest: Place) {
        self.push_scope();
        for stmt in &block.stmts {
            if self.is_terminated(self.current_bb) {
                break;
            }
            match &stmt.kind {
                HirStmtKind::VarDecl { local, init } => {
                    let mir_local = self.local_map[local];
                    self.register_user_local_in_scope(mir_local, stmt.span);
                    self.lower_expr_into(init, Place::from_local(mir_local));
                }
                HirStmtKind::Expr(expr) => {
                    let tmp = self.new_temp(expr.ty, expr.span);
                    self.lower_expr_into(expr, Place::from_local(tmp));
                }
            }
        }

        if !self.is_terminated(self.current_bb) {
            if let Some(tail) = &block.tail_expr {
                self.lower_expr_into(tail, dest);
            } else if !self.types.is_never(block.ty) {
                self.push_stmt(
                    StatementKind::Assign(dest, Rvalue::Use(Operand::Const(ConstValue::Void))),
                    block.span,
                );
            }
        }

        self.pop_scope(block.span);
    }

    fn lower_expr_into(&mut self, expr: &HirExpr, dest: Place) {
        match &expr.kind {
            HirExprKind::Literal(lit) => {
                let cv = literal_to_const(lit, expr.ty);
                self.push_stmt(
                    StatementKind::Assign(dest, Rvalue::Use(Operand::Const(cv))),
                    expr.span,
                );
            }
            HirExprKind::Local(var) => {
                let place = Place::from_local(self.local_map[var]);
                let op = self.operand_for_place(place, expr.ty);
                self.push_stmt(StatementKind::Assign(dest, Rvalue::Use(op)), expr.span);
            }
            HirExprKind::Const(cid) => {
                self.push_stmt(
                    StatementKind::Assign(dest, Rvalue::Use(Operand::Const(ConstValue::ConstItem(*cid)))),
                    expr.span,
                );
            }
            HirExprKind::Block(block) => {
                self.lower_block_into(block, dest);
            }
            HirExprKind::Unary {
                op: UnaryOp::Deref,
                operand,
            } => {
                let place = self.lower_place(expr);
                let _ = operand;
                let op = self.operand_for_place(place, expr.ty);
                self.push_stmt(StatementKind::Assign(dest, Rvalue::Use(op)), expr.span);
            }
            HirExprKind::Unary { op, operand } => {
                let val = self.lower_operand(operand);
                self.push_stmt(
                    StatementKind::Assign(dest, Rvalue::UnaryOp(*op, val)),
                    expr.span,
                );
            }
            HirExprKind::Borrow { mutable, operand } => {
                let place = self.lower_place(operand);
                let kind = if *mutable {
                    BorrowKind::Mut
                } else {
                    BorrowKind::Shared
                };
                self.push_stmt(
                    StatementKind::Assign(dest, Rvalue::Ref { kind, place }),
                    expr.span,
                );
            }
            HirExprKind::Binary {
                op: BinaryOp::And,
                left,
                right,
            } => {
                let lhs = self.lower_operand(left);
                let rhs_bb = self.new_block(right.span);
                let false_bb = self.new_block(expr.span);
                let join_bb = self.new_block(expr.span);

                self.terminate(
                    TerminatorKind::SwitchInt {
                        discr: lhs,
                        targets: vec![(0, false_bb)],
                        otherwise: rhs_bb,
                    },
                    expr.span,
                );

                self.current_bb = rhs_bb;
                self.lower_expr_into(right, dest.clone());
                self.terminate(TerminatorKind::Goto { target: join_bb }, expr.span);

                self.current_bb = false_bb;
                self.push_stmt(
                    StatementKind::Assign(dest, Rvalue::Use(Operand::Const(ConstValue::Bool(false)))),
                    expr.span,
                );
                self.terminate(TerminatorKind::Goto { target: join_bb }, expr.span);

                self.current_bb = join_bb;
            }
            HirExprKind::Binary {
                op: BinaryOp::Or,
                left,
                right,
            } => {
                let lhs = self.lower_operand(left);
                let true_bb = self.new_block(expr.span);
                let rhs_bb = self.new_block(right.span);
                let join_bb = self.new_block(expr.span);

                self.terminate(
                    TerminatorKind::SwitchInt {
                        discr: lhs,
                        targets: vec![(0, rhs_bb)],
                        otherwise: true_bb,
                    },
                    expr.span,
                );

                self.current_bb = true_bb;
                self.push_stmt(
                    StatementKind::Assign(
                        dest.clone(),
                        Rvalue::Use(Operand::Const(ConstValue::Bool(true))),
                    ),
                    expr.span,
                );
                self.terminate(TerminatorKind::Goto { target: join_bb }, expr.span);

                self.current_bb = rhs_bb;
                self.lower_expr_into(right, dest);
                self.terminate(TerminatorKind::Goto { target: join_bb }, expr.span);

                self.current_bb = join_bb;
            }
            HirExprKind::Binary { op, left, right } => {
                let l = self.lower_operand(left);
                let r = self.lower_operand(right);
                self.push_stmt(
                    StatementKind::Assign(dest, Rvalue::BinaryOp(*op, l, r)),
                    expr.span,
                );
            }
            HirExprKind::Assign { op, target, value } => {
                let val_op = self.lower_operand(value);
                let target_place = self.lower_place(target);
                let rvalue = match op {
                    AssignOp::Assign => Rvalue::Use(val_op),
                    AssignOp::AddAssign => {
                        Rvalue::BinaryOp(BinaryOp::Add, Operand::Copy(target_place.clone()), val_op)
                    }
                    AssignOp::SubAssign => {
                        Rvalue::BinaryOp(BinaryOp::Sub, Operand::Copy(target_place.clone()), val_op)
                    }
                    AssignOp::MulAssign => {
                        Rvalue::BinaryOp(BinaryOp::Mul, Operand::Copy(target_place.clone()), val_op)
                    }
                    AssignOp::DivAssign => {
                        Rvalue::BinaryOp(BinaryOp::Div, Operand::Copy(target_place.clone()), val_op)
                    }
                    AssignOp::RemAssign => {
                        Rvalue::BinaryOp(BinaryOp::Rem, Operand::Copy(target_place.clone()), val_op)
                    }
                };
                self.push_stmt(StatementKind::Assign(target_place, rvalue), expr.span);
                self.push_stmt(
                    StatementKind::Assign(dest, Rvalue::Use(Operand::Const(ConstValue::Void))),
                    expr.span,
                );
            }
            HirExprKind::Cast {
                expr: inner,
                target_ty,
            } => {
                let op = self.lower_operand(inner);
                self.push_stmt(
                    StatementKind::Assign(dest, Rvalue::Cast(op, *target_ty)),
                    expr.span,
                );
            }
            HirExprKind::Range { .. } => {
                // Ranges são consumidos diretamente em `for ... in start..end`.
                self.push_stmt(
                    StatementKind::Assign(dest, Rvalue::Use(Operand::Const(ConstValue::Void))),
                    expr.span,
                );
            }
            HirExprKind::Call { func, args } => {
                let mir_args: Vec<Operand> = args.iter().map(|a| self.lower_operand(a)).collect();
                let next_bb = self.new_block(expr.span);
                self.terminate(
                    TerminatorKind::Call {
                        func: *func,
                        args: mir_args,
                        destination: dest,
                        target: next_bb,
                    },
                    expr.span,
                );
                self.current_bb = next_bb;
            }
            HirExprKind::BuiltinCall { builtin, args } => {
                let mir_args: Vec<Operand> = args.iter().map(|a| self.lower_operand(a)).collect();
                let next_bb = self.new_block(expr.span);
                self.terminate(
                    TerminatorKind::BuiltinCall {
                        builtin: *builtin,
                        args: mir_args,
                        destination: dest,
                        target: next_bb,
                    },
                    expr.span,
                );
                self.current_bb = next_bb;
            }
            HirExprKind::Field { .. } => {
                let place = self.lower_place(expr);
                let op = self.operand_for_place(place, expr.ty);
                self.push_stmt(StatementKind::Assign(dest, Rvalue::Use(op)), expr.span);
            }
            HirExprKind::StructInit { struct_id, fields } => {
                let ops: Vec<Operand> = fields.iter().map(|f| self.lower_operand(f)).collect();
                self.push_stmt(
                    StatementKind::Assign(
                        dest,
                        Rvalue::Aggregate(AggregateKind::Struct(*struct_id), ops),
                    ),
                    expr.span,
                );
            }
            HirExprKind::EnumInit {
                enum_id,
                variant_idx,
                fields,
            } => {
                let ops: Vec<Operand> = fields.iter().map(|f| self.lower_operand(f)).collect();
                self.push_stmt(
                    StatementKind::Assign(
                        dest,
                        Rvalue::Aggregate(AggregateKind::EnumVariant(*enum_id, *variant_idx), ops),
                    ),
                    expr.span,
                );
            }
            HirExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let cond = self.lower_operand(condition);
                let then_bb = self.new_block(then_branch.span);
                let else_bb = self.new_block(expr.span);
                let join_bb = self.new_block(expr.span);

                self.terminate(
                    TerminatorKind::SwitchInt {
                        discr: cond,
                        targets: vec![(0, else_bb)],
                        otherwise: then_bb,
                    },
                    expr.span,
                );

                self.current_bb = then_bb;
                self.lower_block_into(then_branch, dest.clone());
                self.terminate(TerminatorKind::Goto { target: join_bb }, then_branch.span);

                self.current_bb = else_bb;
                if let Some(else_expr) = else_branch {
                    self.lower_expr_into(else_expr, dest);
                } else {
                    self.push_stmt(
                        StatementKind::Assign(dest, Rvalue::Use(Operand::Const(ConstValue::Void))),
                        expr.span,
                    );
                }
                self.terminate(TerminatorKind::Goto { target: join_bb }, expr.span);

                self.current_bb = join_bb;
            }
            HirExprKind::While { condition, body } => {
                let header_bb = self.new_block(condition.span);
                let body_bb = self.new_block(body.span);
                let exit_bb = self.new_block(expr.span);

                self.terminate(TerminatorKind::Goto { target: header_bb }, expr.span);

                self.current_bb = header_bb;
                let cond = self.lower_operand(condition);
                self.terminate(
                    TerminatorKind::SwitchInt {
                        discr: cond,
                        targets: vec![(0, exit_bb)],
                        otherwise: body_bb,
                    },
                    condition.span,
                );

                self.loops.push(LoopTarget {
                    continue_bb: header_bb,
                    break_bb: exit_bb,
                    break_place: dest.clone(),
                    scope_depth: self.scopes.len(),
                });

                self.current_bb = body_bb;
                let body_tmp = self.new_temp(self.types.void_ty, body.span);
                self.lower_block_into(body, Place::from_local(body_tmp));
                self.terminate(TerminatorKind::Goto { target: header_bb }, body.span);

                self.loops.pop();

                self.current_bb = exit_bb;
                self.push_stmt(
                    StatementKind::Assign(dest, Rvalue::Use(Operand::Const(ConstValue::Void))),
                    expr.span,
                );
            }
            HirExprKind::Loop { body } => {
                let body_bb = self.new_block(body.span);
                let exit_bb = self.new_block(expr.span);

                self.terminate(TerminatorKind::Goto { target: body_bb }, expr.span);

                self.loops.push(LoopTarget {
                    continue_bb: body_bb,
                    break_bb: exit_bb,
                    break_place: dest,
                    scope_depth: self.scopes.len(),
                });

                self.current_bb = body_bb;
                let body_tmp = self.new_temp(self.types.void_ty, body.span);
                self.lower_block_into(body, Place::from_local(body_tmp));
                self.terminate(TerminatorKind::Goto { target: body_bb }, body.span);

                self.loops.pop();
                self.current_bb = exit_bb;
            }
            HirExprKind::For {
                binding,
                iterable,
                body,
            } => {
                if let HirExprKind::Range {
                    start,
                    end,
                    inclusive,
                } = &iterable.kind
                {
                    let elem_ty = start.ty;
                    let idx_local = self.new_temp(elem_ty, start.span);
                    let end_local = self.new_temp(elem_ty, end.span);
                    self.lower_expr_into(start, Place::from_local(idx_local));
                    self.lower_expr_into(end, Place::from_local(end_local));

                    let header_bb = self.new_block(iterable.span);
                    let body_bb = self.new_block(body.span);
                    let step_bb = self.new_block(iterable.span);
                    let exit_bb = self.new_block(expr.span);

                    self.terminate(TerminatorKind::Goto { target: header_bb }, expr.span);

                    self.current_bb = header_bb;
                    let cmp_tmp = self.new_temp(self.types.bool_ty, iterable.span);
                    let cmp_op = if *inclusive {
                        BinaryOp::Le
                    } else {
                        BinaryOp::Lt
                    };
                    self.push_stmt(
                        StatementKind::Assign(
                            Place::from_local(cmp_tmp),
                            Rvalue::BinaryOp(
                                cmp_op,
                                Operand::Copy(Place::from_local(idx_local)),
                                Operand::Copy(Place::from_local(end_local)),
                            ),
                        ),
                        iterable.span,
                    );
                    self.terminate(
                        TerminatorKind::SwitchInt {
                            discr: Operand::Copy(Place::from_local(cmp_tmp)),
                            targets: vec![(0, exit_bb)],
                            otherwise: body_bb,
                        },
                        iterable.span,
                    );

                    self.current_bb = body_bb;
                    self.push_scope();
                    let bind_local = self.local_map[binding];
                    self.register_user_local_in_scope(bind_local, body.span);
                    self.push_stmt(
                        StatementKind::Assign(
                            Place::from_local(bind_local),
                            Rvalue::Use(Operand::Copy(Place::from_local(idx_local))),
                        ),
                        body.span,
                    );

                    self.loops.push(LoopTarget {
                        continue_bb: step_bb,
                        break_bb: exit_bb,
                        break_place: dest.clone(),
                        scope_depth: self.scopes.len(),
                    });

                    let body_tmp = self.new_temp(self.types.void_ty, body.span);
                    self.lower_block_into(body, Place::from_local(body_tmp));
                    self.loops.pop();
                    self.pop_scope(body.span);
                    self.terminate(TerminatorKind::Goto { target: step_bb }, body.span);

                    self.current_bb = step_bb;
                    self.push_stmt(
                        StatementKind::Assign(
                            Place::from_local(idx_local),
                            Rvalue::BinaryOp(
                                BinaryOp::Add,
                                Operand::Copy(Place::from_local(idx_local)),
                                Operand::Const(ConstValue::Int(1, elem_ty)),
                            ),
                        ),
                        iterable.span,
                    );
                    self.terminate(TerminatorKind::Goto { target: header_bb }, iterable.span);

                    self.current_bb = exit_bb;
                    self.push_stmt(
                        StatementKind::Assign(dest, Rvalue::Use(Operand::Const(ConstValue::Void))),
                        expr.span,
                    );
                }
            }
            HirExprKind::Match { scrutinee, arms } => {
                self.lower_match(scrutinee, arms, dest, expr.span);
            }
            HirExprKind::Return(val) => {
                let ret_place = Place::from_local(Body::return_local());
                if let Some(v) = val {
                    self.lower_expr_into(v, ret_place);
                } else {
                    self.push_stmt(
                        StatementKind::Assign(ret_place, Rvalue::Use(Operand::Const(ConstValue::Void))),
                        expr.span,
                    );
                }
                // Encerra todos os escopos locais antes do `Return` (detecta dangling refs!)
                self.emit_storage_dead_down_to(0, expr.span);
                self.terminate(TerminatorKind::Return, expr.span);
            }
            HirExprKind::Break(val) => {
                if let Some(target) = self.loops.last() {
                    let break_bb = target.break_bb;
                    let break_place = target.break_place.clone();
                    let scope_depth = target.scope_depth;
                    if let Some(v) = val {
                        self.lower_expr_into(v, break_place);
                    }
                    self.emit_storage_dead_down_to(scope_depth, expr.span);
                    self.terminate(TerminatorKind::Goto { target: break_bb }, expr.span);
                }
            }
            HirExprKind::Continue => {
                if let Some(target) = self.loops.last() {
                    let cont_bb = target.continue_bb;
                    let scope_depth = target.scope_depth;
                    self.emit_storage_dead_down_to(scope_depth, expr.span);
                    self.terminate(TerminatorKind::Goto { target: cont_bb }, expr.span);
                }
            }
            HirExprKind::Error => {
                self.push_stmt(StatementKind::Nop, expr.span);
            }
        }
    }

    fn lower_match(&mut self, scrutinee: &HirExpr, arms: &[HirMatchArm], dest: Place, span: Span) {
        let scr_local = self.new_temp(scrutinee.ty, scrutinee.span);
        let scr_place = Place::from_local(scr_local);
        self.lower_expr_into(scrutinee, scr_place.clone());

        let join_bb = self.new_block(span);

        let is_enum = matches!(self.types.get(scrutinee.ty), Type::Enum(_));
        let discr_op = if is_enum {
            let discr_tmp = self.new_temp(self.types.u64_ty, scrutinee.span);
            self.push_stmt(
                StatementKind::Assign(
                    Place::from_local(discr_tmp),
                    Rvalue::Discriminant(scr_place.clone()),
                ),
                scrutinee.span,
            );
            Operand::Copy(Place::from_local(discr_tmp))
        } else {
            self.operand_for_place(scr_place.clone(), scrutinee.ty)
        };

        let mut switch_targets = Vec::new();
        let mut arm_bbs = Vec::with_capacity(arms.len());
        let mut otherwise_bb = None;

        for arm in arms {
            let arm_bb = self.new_block(arm.span);
            arm_bbs.push(arm_bb);
            match &arm.pattern.kind {
                HirPatternKind::EnumVariant { variant_idx, .. } => {
                    switch_targets.push((*variant_idx as u128, arm_bb));
                }
                HirPatternKind::Literal(Literal::Bool(b)) => {
                    switch_targets.push((u128::from(*b), arm_bb));
                }
                HirPatternKind::Literal(Literal::Int { value, .. }) => {
                    switch_targets.push((*value, arm_bb));
                }
                HirPatternKind::Literal(Literal::Char(c)) => {
                    switch_targets.push((*c as u128, arm_bb));
                }
                HirPatternKind::NegativeInt(v) => {
                    let signed = -(*v as i64);
                    switch_targets.push((signed as u64 as u128, arm_bb));
                }
                HirPatternKind::Wildcard | HirPatternKind::Binding(_) => {
                    if otherwise_bb.is_none() {
                        otherwise_bb = Some(arm_bb);
                    }
                }
                HirPatternKind::Literal(Literal::Float { .. } | Literal::String(_)) => {
                    if otherwise_bb.is_none() {
                        otherwise_bb = Some(arm_bb);
                    }
                }
            }
        }

        let fallback = otherwise_bb.unwrap_or_else(|| self.new_block(span));
        self.terminate(
            TerminatorKind::SwitchInt {
                discr: discr_op,
                targets: switch_targets,
                otherwise: fallback,
            },
            span,
        );

        for (arm, &arm_bb) in arms.iter().zip(arm_bbs.iter()) {
            self.current_bb = arm_bb;
            self.push_scope();
            self.bind_pattern(&arm.pattern, &scr_place);
            self.lower_expr_into(&arm.body, dest.clone());
            self.pop_scope(arm.span);
            self.terminate(TerminatorKind::Goto { target: join_bb }, arm.span);
        }

        self.current_bb = join_bb;
    }

    fn bind_pattern(&mut self, pat: &HirPattern, source: &Place) {
        match &pat.kind {
            HirPatternKind::Binding(var) => {
                let local = self.local_map[var];
                self.register_user_local_in_scope(local, pat.span);
                let op = self.operand_for_place(source.clone(), pat.ty);
                self.push_stmt(
                    StatementKind::Assign(Place::from_local(local), Rvalue::Use(op)),
                    pat.span,
                );
            }
            HirPatternKind::EnumVariant {
                variant_idx,
                fields,
                ..
            } => {
                for (i, subpat) in fields.iter().enumerate() {
                    let field_place = source
                        .clone()
                        .project(PlaceElem::Downcast(*variant_idx))
                        .project(PlaceElem::Field(i));
                    self.bind_pattern(subpat, &field_place);
                }
            }
            HirPatternKind::Wildcard
            | HirPatternKind::Literal(_)
            | HirPatternKind::NegativeInt(_) => {}
        }
    }

    fn lower_operand(&mut self, expr: &HirExpr) -> Operand {
        match &expr.kind {
            HirExprKind::Literal(lit) => Operand::Const(literal_to_const(lit, expr.ty)),
            HirExprKind::Const(cid) => Operand::Const(ConstValue::ConstItem(*cid)),
            HirExprKind::Local(_)
            | HirExprKind::Field { .. }
            | HirExprKind::Unary {
                op: UnaryOp::Deref,
                ..
            } => {
                let place = self.lower_place(expr);
                self.operand_for_place(place, expr.ty)
            }
            _ => {
                let tmp = self.new_temp(expr.ty, expr.span);
                let place = Place::from_local(tmp);
                self.lower_expr_into(expr, place.clone());
                self.operand_for_place(place, expr.ty)
            }
        }
    }

    fn lower_place(&mut self, expr: &HirExpr) -> Place {
        match &expr.kind {
            HirExprKind::Local(var) => Place::from_local(self.local_map[var]),
            HirExprKind::Field { object, field_idx } => {
                self.lower_place(object).project(PlaceElem::Field(*field_idx))
            }
            HirExprKind::Unary {
                op: UnaryOp::Deref,
                operand,
            } => self.lower_place(operand).project(PlaceElem::Deref),
            _ => {
                // Temporário promovido para permitir `&expr`
                let tmp = self.new_temp(expr.ty, expr.span);
                let place = Place::from_local(tmp);
                self.lower_expr_into(expr, place.clone());
                place
            }
        }
    }
}

fn literal_to_const(lit: &Literal, ty: TypeId) -> ConstValue {
    match lit {
        Literal::Int { value, .. } => ConstValue::Int(*value, ty),
        Literal::Float { value, .. } => ConstValue::Float(*value, ty),
        Literal::Bool(b) => ConstValue::Bool(*b),
        Literal::Char(c) => ConstValue::Char(*c),
        Literal::String(s) => ConstValue::String(s.clone()),
    }
}
