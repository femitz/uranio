use std::collections::HashSet;

use crate::mir::*;

/// Resultado da análise backward de *liveness* para todos os pontos do CFG.
pub struct LivenessAnalysis {
    /// Locais vivos na saída de cada bloco básico.
    pub live_out_block: Vec<HashSet<LocalId>>,
    /// Locais vivos na entrada de cada bloco básico.
    pub live_in_block: Vec<HashSet<LocalId>>,
}

impl LivenessAnalysis {
    pub fn compute(body: &Body) -> Self {
        let bb_count = body.basic_blocks.len();
        let mut live_in = vec![HashSet::new(); bb_count];
        let mut live_out = vec![HashSet::new(); bb_count];

        let mut changed = true;
        while changed {
            changed = false;
            for bb_idx in (0..bb_count).rev() {
                let bb = &body.basic_blocks[bb_idx];

                let mut out_set = HashSet::new();
                for succ in bb.terminator.successors() {
                    out_set.extend(live_in[succ.0].iter().copied());
                }

                let mut cur = out_set.clone();
                apply_term_liveness(&bb.terminator, &mut cur);

                for stmt in bb.statements.iter().rev() {
                    apply_stmt_liveness(stmt, &mut cur);
                }

                if out_set != live_out[bb_idx] || cur != live_in[bb_idx] {
                    live_out[bb_idx] = out_set;
                    live_in[bb_idx] = cur;
                    changed = true;
                }
            }
        }

        Self {
            live_out_block: live_out,
            live_in_block: live_in,
        }
    }

    /// Calcula os locais vivos **antes** de cada ponto `(bb, i)` onde `0 <= i <= bb.statements.len()`.
    /// O índice `bb.statements.len()` corresponde ao ponto imediatamente antes do terminator.
    pub fn live_before_each_point(&self, body: &Body, bb_idx: usize) -> Vec<HashSet<LocalId>> {
        let bb = &body.basic_blocks[bb_idx];
        let n = bb.statements.len();
        let mut points = vec![HashSet::new(); n + 1];

        let mut cur = self.live_out_block[bb_idx].clone();
        apply_term_liveness(&bb.terminator, &mut cur);
        points[n] = cur.clone();

        for i in (0..n).rev() {
            apply_stmt_liveness(&bb.statements[i], &mut cur);
            points[i] = cur.clone();
        }
        points
    }

    /// Calcula os locais vivos **após** cada statement `i` (útil para checar conflitos depois de um statement).
    pub fn live_after_each_stmt(&self, body: &Body, bb_idx: usize) -> Vec<HashSet<LocalId>> {
        let before = self.live_before_each_point(body, bb_idx);
        // O estado após statement `i` é exatamente o estado antes de `i + 1`!
        let n = body.basic_blocks[bb_idx].statements.len();
        (0..n).map(|i| before[i + 1].clone()).collect()
    }
}

fn apply_term_liveness(term: &Terminator, live: &mut HashSet<LocalId>) {
    match &term.kind {
        TerminatorKind::Return => {
            // `_0` (valor retornado) está vivo no ponto de retorno!
            live.insert(Body::return_local());
        }
        TerminatorKind::SwitchInt { discr, .. } => {
            add_operand_uses(discr, live);
        }
        TerminatorKind::Call {
            args, destination, ..
        }
        | TerminatorKind::BuiltinCall {
            args, destination, ..
        } => {
            if destination.projection.is_empty() {
                live.remove(&destination.local);
            } else {
                live.insert(destination.local);
            }
            for arg in args {
                add_operand_uses(arg, live);
            }
        }
        TerminatorKind::Drop { place, .. } => {
            live.insert(place.local);
        }
        TerminatorKind::Goto { .. } | TerminatorKind::Unreachable => {}
    }
}

fn apply_stmt_liveness(stmt: &Statement, live: &mut HashSet<LocalId>) {
    match &stmt.kind {
        StatementKind::Assign(target, rvalue) => {
            // Se sobrescreve toda a variável (`_x = ...`), mata liveness anterior de `_x`.
            // Se escreve em projeção (`(*_r).0 = ...` ou `_s.0 = ...`), `_r`/`_s` é usado.
            if target.projection.is_empty() {
                live.remove(&target.local);
            } else {
                live.insert(target.local);
            }
            add_rvalue_uses(rvalue, live);
        }
        StatementKind::StorageDead(local) => {
            live.remove(local);
        }
        StatementKind::StorageLive(_) | StatementKind::Nop => {}
    }
}

fn add_rvalue_uses(rv: &Rvalue, live: &mut HashSet<LocalId>) {
    match rv {
        Rvalue::Use(op) | Rvalue::UnaryOp(_, op) | Rvalue::Cast(op, _) => {
            add_operand_uses(op, live);
        }
        Rvalue::BinaryOp(_, l, r) => {
            add_operand_uses(l, live);
            add_operand_uses(r, live);
        }
        Rvalue::Aggregate(_, ops) => {
            for op in ops {
                add_operand_uses(op, live);
            }
        }
        Rvalue::Ref { place, .. } | Rvalue::Discriminant(place) => {
            live.insert(place.local);
        }
    }
}

fn add_operand_uses(op: &Operand, live: &mut HashSet<LocalId>) {
    match op {
        Operand::Copy(p) | Operand::Move(p) => {
            live.insert(p.local);
        }
        Operand::Const(_) => {}
    }
}
