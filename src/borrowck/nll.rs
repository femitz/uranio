use std::collections::{HashMap, HashSet};

use crate::ast::Mutability;
use crate::borrowck::liveness::LivenessAnalysis;
use crate::borrowck::move_check::{MoveAnalysis, step_stmt_move};
use crate::diagnostics::Diagnostic;
use crate::mir::*;
use crate::span::Span;
use crate::types::{Type, TypeArena, TypeId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct LoanId(usize);

#[derive(Debug, Clone)]
struct Loan {
    kind: BorrowKind,
    place: Place,
    span: Span,
}

type RefLoansMap = HashMap<LocalId, HashSet<LoanId>>;

pub fn check_borrows(
    types: &TypeArena,
    body: &Body,
    moves: &MoveAnalysis,
    liveness: &LivenessAnalysis,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let bb_count = body.basic_blocks.len();
    if bb_count == 0 {
        return;
    }

    // 1. Coleta todos os empréstimos (`Rvalue::Ref`) presentes no MIR
    let mut loans: Vec<Loan> = Vec::new();
    let mut loan_at_loc: HashMap<Location, LoanId> = HashMap::new();

    for (bb_idx, bb) in body.basic_blocks.iter().enumerate() {
        for (stmt_idx, stmt) in bb.statements.iter().enumerate() {
            if let StatementKind::Assign(_, Rvalue::Ref { kind, place }) = &stmt.kind {
                let id = LoanId(loans.len());
                let loc = Location {
                    block: BasicBlockId(bb_idx),
                    statement_index: stmt_idx,
                };
                loans.push(Loan {
                    kind: *kind,
                    place: place.clone(),
                    span: stmt.span,
                });
                loan_at_loc.insert(loc, id);
            }
        }
    }

    // 2. Análise forward de quais empréstimos cada local de referência pode carregar
    let mut ref_loans_entry: Vec<RefLoansMap> = vec![HashMap::new(); bb_count];
    let mut changed = true;
    while changed {
        changed = false;
        for bb_idx in 0..bb_count {
            if !moves.reachable[bb_idx] {
                continue;
            }
            let mut map = ref_loans_entry[bb_idx].clone();
            let bb = &body.basic_blocks[bb_idx];

            for (stmt_idx, stmt) in bb.statements.iter().enumerate() {
                let loc = Location {
                    block: BasicBlockId(bb_idx),
                    statement_index: stmt_idx,
                };
                transfer_ref_loans_stmt(stmt, loc, &loan_at_loc, &mut map, body, types);
            }
            transfer_ref_loans_term(&bb.terminator, &mut map, body, types);

            for succ in bb.terminator.successors() {
                if join_ref_loans(&mut ref_loans_entry[succ.0], &map) {
                    changed = true;
                }
            }
        }
    }

    // 3. Pré-computa um span de uso para cada local (para o 3º rótulo "borrow later used here")
    let last_use_spans = collect_use_spans(body);

    // 4. Passagem de verificação de mutabilidade, conflitos NLL e dangling references
    for bb_idx in 0..bb_count {
        if !moves.reachable[bb_idx] {
            continue;
        }
        let bb = &body.basic_blocks[bb_idx];
        let live_before = liveness.live_before_each_point(body, bb_idx);
        let live_after = liveness.live_after_each_stmt(body, bb_idx);

        let mut move_state = moves.entry_states[bb_idx].clone();
        let mut ref_loans = ref_loans_entry[bb_idx].clone();

        for (stmt_idx, stmt) in bb.statements.iter().enumerate() {
            let loc = Location {
                block: BasicBlockId(bb_idx),
                statement_index: stmt_idx,
            };

            let active_before = active_loans_for(&ref_loans, &live_before[stmt_idx], &loans);

            match &stmt.kind {
                StatementKind::Assign(target, rvalue) => {
                    // Checa acessos no rvalue
                    check_rvalue_borrows(
                        rvalue,
                        stmt.span,
                        &active_before,
                        &loans,
                        &last_use_spans,
                        body,
                        types,
                        diagnostics,
                    );

                    // Checa mutabilidade e conflitos na escrita de `target`
                    let is_first_init = target.projection.is_empty()
                        && move_state.is_definitely_uninit(target.local);
                    if !is_first_init {
                        check_place_mutable(
                            target,
                            stmt.span,
                            MutReason::Assign,
                            body,
                            types,
                            diagnostics,
                        );
                        check_write_conflicts(
                            target,
                            stmt.span,
                            &active_before,
                            &loans,
                            &last_use_spans,
                            body,
                            diagnostics,
                        );
                    }
                }
                StatementKind::StorageDead(dead_local) => {
                    // Se qualquer referência ainda VIVA após `StorageDead` aponta para `dead_local`,
                    // trata-se de uma dangling reference (E0304)!
                    let active_after = active_loans_for(&ref_loans, &live_after[stmt_idx], &loans);
                    for &(loan_id, holder) in &active_after {
                        let loan = &loans[loan_id.0];
                        if loan.place.local == *dead_local && !loan.place.has_deref() {
                            let decl = &body.locals[dead_local.0];
                            let name = local_display_name(body, *dead_local);
                            let mut diag = Diagnostic::error(
                                "E0304",
                                format!("`{name}` does not live long enough"),
                                loan.span,
                            )
                            .with_label(loan.span, format!("borrowed value `{name}` is created here"))
                            .with_secondary_label(
                                stmt.span,
                                format!("`{name}` dropped here while still borrowed"),
                            );
                            if holder == Body::return_local() {
                                diag = diag.with_help(
                                    "cannot return reference to local variable; return an owned value instead",
                                );
                            } else if let Some(&use_span) = last_use_spans.get(&holder) {
                                diag = diag.with_secondary_label(
                                    use_span,
                                    "borrow later used here",
                                );
                            }
                            if !decl.is_temp {
                                diag = diag.with_note(format!(
                                    "`{name}` goes out of scope before the reference stops being used"
                                ));
                            }
                            diagnostics.push(diag);
                            break;
                        }
                    }
                }
                StatementKind::StorageLive(_) | StatementKind::Nop => {}
            }

            // Avança os estados para o próximo statement
            step_stmt_move(stmt, &mut move_state, body, types);
            transfer_ref_loans_stmt(stmt, loc, &loan_at_loc, &mut ref_loans, body, types);
        }

        // Checa o terminator do bloco
        let active_term = active_loans_for(&ref_loans, &live_before[bb.statements.len()], &loans);
        check_terminator_borrows(
            &bb.terminator,
            &active_term,
            &loans,
            &last_use_spans,
            body,
            diagnostics,
        );
    }
}

fn transfer_ref_loans_stmt(
    stmt: &Statement,
    loc: Location,
    loan_at_loc: &HashMap<Location, LoanId>,
    ref_loans: &mut RefLoansMap,
    body: &Body,
    types: &TypeArena,
) {
    match &stmt.kind {
        StatementKind::StorageLive(l) | StatementKind::StorageDead(l) => {
            ref_loans.remove(l);
        }
        StatementKind::Assign(target, rvalue) => {
            if !target.projection.is_empty() {
                return;
            }
            let target_ty = body.locals[target.local.0].ty;
            if !matches!(types.get(target_ty), Type::Ref { .. }) {
                ref_loans.remove(&target.local);
                return;
            }

            let mut set = HashSet::new();
            match rvalue {
                Rvalue::Ref { place, .. } => {
                    if let Some(&lid) = loan_at_loc.get(&loc) {
                        set.insert(lid);
                    }
                    // Reborrow (`&*r` ou `&mut (*r).f`): herda os empréstimos da referência fonte!
                    if place.has_deref()
                        && let Some(src_loans) = ref_loans.get(&place.local)
                    {
                        set.extend(src_loans.iter().copied());
                    }
                }
                Rvalue::Use(Operand::Copy(p) | Operand::Move(p)) if p.projection.is_empty() => {
                    if let Some(src_loans) = ref_loans.get(&p.local) {
                        set.extend(src_loans.iter().copied());
                    }
                }
                _ => {}
            }
            ref_loans.insert(target.local, set);
        }
        StatementKind::Nop => {}
    }
}

fn transfer_ref_loans_term(
    term: &Terminator,
    ref_loans: &mut RefLoansMap,
    body: &Body,
    types: &TypeArena,
) {
    if let TerminatorKind::Call {
        args, destination, ..
    } = &term.kind
        && destination.projection.is_empty()
    {
        let dest_ty = body.locals[destination.local.0].ty;
        if matches!(types.get(dest_ty), Type::Ref { .. }) {
            let mut set = HashSet::new();
            for arg in args {
                if let Operand::Copy(p) | Operand::Move(p) = arg
                    && p.projection.is_empty()
                    && let Some(src) = ref_loans.get(&p.local)
                {
                    set.extend(src.iter().copied());
                }
            }
            ref_loans.insert(destination.local, set);
        }
    }
}

fn join_ref_loans(dest: &mut RefLoansMap, src: &RefLoansMap) -> bool {
    let mut changed = false;
    for (&local, src_set) in src {
        let entry = dest.entry(local).or_default();
        for &lid in src_set {
            if entry.insert(lid) {
                changed = true;
            }
        }
    }
    changed
}

/// Retorna todos os `(LoanId, holder_local)` atualmente ativos (carregados por alguma referência viva).
fn active_loans_for(
    ref_loans: &RefLoansMap,
    live_locals: &HashSet<LocalId>,
    loans: &[Loan],
) -> Vec<(LoanId, LocalId)> {
    let mut active = Vec::new();
    let mut seen_loans = HashSet::new();
    for &local in live_locals {
        if let Some(set) = ref_loans.get(&local) {
            for &lid in set {
                if lid.0 < loans.len() && seen_loans.insert(lid) {
                    active.push((lid, local));
                }
            }
        }
    }
    active
}

#[derive(Clone, Copy)]
enum MutReason {
    Assign,
    MutBorrow,
}

fn check_place_mutable(
    place: &Place,
    span: Span,
    reason: MutReason,
    body: &Body,
    types: &TypeArena,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let decl = &body.locals[place.local.0];
    if !place.has_deref() {
        if decl.mutability == Mutability::Const {
            let name = local_display_name(body, place.local);
            let msg = match reason {
                MutReason::Assign => format!("cannot assign to immutable variable `{name}`"),
                MutReason::MutBorrow => {
                    format!("cannot borrow immutable variable `{name}` as mutable")
                }
            };
            let label = match reason {
                MutReason::Assign => "cannot assign to immutable binding",
                MutReason::MutBorrow => "cannot borrow as mutable",
            };
            let mut diag = Diagnostic::error("E0305", msg, span).with_label(span, label);
            if !decl.is_temp {
                diag = diag
                    .with_secondary_label(decl.span, format!("`{name}` declared as `const` here"))
                    .with_help(format!(
                        "consider declaring `{name}` as mutable using `let {name} = ...`"
                    ));
            }
            diagnostics.push(diag);
        }
        return;
    }

    // Se atravessa `Deref`, o tipo da referência mais interna atravessada precisa ser `&mut T`.
    let mut cur_ty = decl.ty;
    let mut last_ref_mut = None;
    for elem in &place.projection {
        match *elem {
            PlaceElem::Deref => {
                if let Type::Ref { mutable, inner } = *types.get(cur_ty) {
                    last_ref_mut = Some(mutable);
                    cur_ty = inner;
                }
            }
            PlaceElem::Field(idx) => {
                cur_ty = field_type_of(types, cur_ty, idx).unwrap_or(types.error_ty);
            }
            PlaceElem::Downcast(_) => {}
        }
    }

    if last_ref_mut == Some(false) {
        let name = local_display_name(body, place.local);
        let msg = match reason {
            MutReason::Assign => format!("cannot assign through immutable reference `{name}`"),
            MutReason::MutBorrow => {
                format!("cannot borrow through immutable reference `{name}` as mutable")
            }
        };
        diagnostics.push(
            Diagnostic::error("E0305", msg, span)
                .with_label(span, "reference is `&`, not `&mut`")
                .with_help("change the reference type to `&mut` if mutation is intended"),
        );
    }
}

fn field_type_of(types: &TypeArena, ty: TypeId, field_idx: usize) -> Option<TypeId> {
    match types.get(ty) {
        Type::Struct(sid) => types.structs[sid.0].fields.get(field_idx).map(|f| f.ty),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn check_rvalue_borrows(
    rvalue: &Rvalue,
    span: Span,
    active: &[(LoanId, LocalId)],
    loans: &[Loan],
    use_spans: &HashMap<LocalId, Span>,
    body: &Body,
    types: &TypeArena,
    diagnostics: &mut Vec<Diagnostic>,
) {
    match rvalue {
        Rvalue::Ref { kind, place } => {
            if *kind == BorrowKind::Mut {
                check_place_mutable(place, span, MutReason::MutBorrow, body, types, diagnostics);
            }
            check_borrow_conflicts(*kind, place, span, active, loans, use_spans, body, diagnostics);
        }
        Rvalue::Use(op) | Rvalue::UnaryOp(_, op) | Rvalue::Cast(op, _) => {
            check_operand_borrows(op, span, active, loans, use_spans, body, diagnostics);
        }
        Rvalue::BinaryOp(_, l, r) => {
            check_operand_borrows(l, span, active, loans, use_spans, body, diagnostics);
            check_operand_borrows(r, span, active, loans, use_spans, body, diagnostics);
        }
        Rvalue::Aggregate(_, ops) => {
            for op in ops {
                check_operand_borrows(op, span, active, loans, use_spans, body, diagnostics);
            }
        }
        Rvalue::Discriminant(place) => {
            check_read_conflicts(place, span, active, loans, use_spans, body, diagnostics);
        }
    }
}

fn check_terminator_borrows(
    term: &Terminator,
    active: &[(LoanId, LocalId)],
    loans: &[Loan],
    use_spans: &HashMap<LocalId, Span>,
    body: &Body,
    diagnostics: &mut Vec<Diagnostic>,
) {
    match &term.kind {
        TerminatorKind::SwitchInt { discr, .. } => {
            check_operand_borrows(discr, term.span, active, loans, use_spans, body, diagnostics);
        }
        TerminatorKind::Call { args, .. } | TerminatorKind::BuiltinCall { args, .. } => {
            for arg in args {
                check_operand_borrows(arg, term.span, active, loans, use_spans, body, diagnostics);
            }
        }
        TerminatorKind::Drop { place, .. } => {
            check_write_conflicts(place, term.span, active, loans, use_spans, body, diagnostics);
        }
        TerminatorKind::Goto { .. } | TerminatorKind::Return | TerminatorKind::Unreachable => {}
    }
}

fn check_operand_borrows(
    op: &Operand,
    span: Span,
    active: &[(LoanId, LocalId)],
    loans: &[Loan],
    use_spans: &HashMap<LocalId, Span>,
    body: &Body,
    diagnostics: &mut Vec<Diagnostic>,
) {
    match op {
        Operand::Copy(place) => {
            check_read_conflicts(place, span, active, loans, use_spans, body, diagnostics);
        }
        Operand::Move(place) => {
            check_move_conflicts(place, span, active, loans, use_spans, body, diagnostics);
        }
        Operand::Const(_) => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn check_borrow_conflicts(
    new_kind: BorrowKind,
    place: &Place,
    span: Span,
    active: &[(LoanId, LocalId)],
    loans: &[Loan],
    use_spans: &HashMap<LocalId, Span>,
    body: &Body,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for &(loan_id, holder) in active {
        let existing = &loans[loan_id.0];
        if !existing.place.overlaps(place) {
            continue;
        }
        // Dois empréstimos compartilhados (`&` e `&`) são compatíveis.
        if new_kind == BorrowKind::Shared && existing.kind == BorrowKind::Shared {
            continue;
        }

        let name = local_display_name(body, place.local);
        let (title, existing_lbl, new_lbl) = match (existing.kind, new_kind) {
            (BorrowKind::Shared, BorrowKind::Mut) => (
                format!(
                    "cannot borrow `{name}` as mutable because it is also borrowed as immutable"
                ),
                "immutable borrow occurs here",
                "mutable borrow occurs here",
            ),
            (BorrowKind::Mut, BorrowKind::Shared) => (
                format!(
                    "cannot borrow `{name}` as immutable because it is also borrowed as mutable"
                ),
                "mutable borrow occurs here",
                "immutable borrow occurs here",
            ),
            (BorrowKind::Mut, BorrowKind::Mut) => (
                format!("cannot borrow `{name}` as mutable more than once at a time"),
                "first mutable borrow occurs here",
                "second mutable borrow occurs here",
            ),
            (BorrowKind::Shared, BorrowKind::Shared) => unreachable!(),
        };

        let mut diag = Diagnostic::error("E0302", title, span)
            .with_label(span, new_lbl)
            .with_secondary_label(existing.span, existing_lbl);

        if let Some(&later_span) = use_spans.get(&holder)
            && later_span != existing.span
            && later_span != span
        {
            let later_lbl = match existing.kind {
                BorrowKind::Shared => "immutable borrow later used here",
                BorrowKind::Mut => "first borrow later used here",
            };
            diag = diag.with_secondary_label(later_span, later_lbl);
        }

        diagnostics.push(diag);
        return;
    }
}

fn check_read_conflicts(
    place: &Place,
    span: Span,
    active: &[(LoanId, LocalId)],
    loans: &[Loan],
    use_spans: &HashMap<LocalId, Span>,
    body: &Body,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for &(loan_id, holder) in active {
        let existing = &loans[loan_id.0];
        if existing.kind != BorrowKind::Mut || !existing.place.overlaps(place) {
            continue;
        }
        let name = local_display_name(body, place.local);
        let mut diag = Diagnostic::error(
            "E0302",
            format!("cannot use `{name}` because it was mutably borrowed"),
            span,
        )
        .with_label(span, format!("use of borrowed `{name}`"))
        .with_secondary_label(existing.span, "mutable borrow occurs here");
        if let Some(&later_span) = use_spans.get(&holder)
            && later_span != existing.span
            && later_span != span
        {
            diag = diag.with_secondary_label(later_span, "mutable borrow later used here");
        }
        diagnostics.push(diag);
        return;
    }
}

fn check_write_conflicts(
    place: &Place,
    span: Span,
    active: &[(LoanId, LocalId)],
    loans: &[Loan],
    use_spans: &HashMap<LocalId, Span>,
    body: &Body,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for &(loan_id, holder) in active {
        let existing = &loans[loan_id.0];
        if !existing.place.overlaps(place) {
            continue;
        }
        let name = local_display_name(body, place.local);
        let mut diag = Diagnostic::error(
            "E0303",
            format!("cannot assign to `{name}` because it is borrowed"),
            span,
        )
        .with_label(span, format!("assignment to borrowed `{name}` occurs here"))
        .with_secondary_label(existing.span, "borrow occurs here");
        if let Some(&later_span) = use_spans.get(&holder)
            && later_span != existing.span
            && later_span != span
        {
            diag = diag.with_secondary_label(later_span, "borrow later used here");
        }
        diagnostics.push(diag);
        return;
    }
}

fn check_move_conflicts(
    place: &Place,
    span: Span,
    active: &[(LoanId, LocalId)],
    loans: &[Loan],
    use_spans: &HashMap<LocalId, Span>,
    body: &Body,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for &(loan_id, holder) in active {
        let existing = &loans[loan_id.0];
        if !existing.place.overlaps(place) {
            continue;
        }
        let name = local_display_name(body, place.local);
        let mut diag = Diagnostic::error(
            "E0303",
            format!("cannot move out of `{name}` because it is borrowed"),
            span,
        )
        .with_label(span, format!("move out of `{name}` occurs here"))
        .with_secondary_label(existing.span, "borrow occurs here");
        if let Some(&later_span) = use_spans.get(&holder)
            && later_span != existing.span
            && later_span != span
        {
            diag = diag.with_secondary_label(later_span, "borrow later used here");
        }
        diagnostics.push(diag);
        return;
    }
}

fn local_display_name(body: &Body, local: LocalId) -> String {
    body.locals[local.0]
        .name
        .clone()
        .unwrap_or_else(|| format!("_{}", local.0))
}

/// Coleta o último span de leitura conhecido de cada local (para enriquecer diagnósticos NLL).
fn collect_use_spans(body: &Body) -> HashMap<LocalId, Span> {
    let mut uses = HashMap::new();
    for bb in &body.basic_blocks {
        for stmt in &bb.statements {
            if let StatementKind::Assign(target, rvalue) = &stmt.kind {
                if !target.projection.is_empty() {
                    uses.insert(target.local, stmt.span);
                }
                record_rvalue_uses(rvalue, stmt.span, &mut uses);
            }
        }
        match &bb.terminator.kind {
            TerminatorKind::SwitchInt { discr, .. } => {
                record_operand_use(discr, bb.terminator.span, &mut uses);
            }
            TerminatorKind::Call { args, .. } | TerminatorKind::BuiltinCall { args, .. } => {
                for a in args {
                    record_operand_use(a, bb.terminator.span, &mut uses);
                }
            }
            _ => {}
        }
    }
    uses
}

fn record_rvalue_uses(rv: &Rvalue, span: Span, uses: &mut HashMap<LocalId, Span>) {
    match rv {
        Rvalue::Use(op) | Rvalue::UnaryOp(_, op) | Rvalue::Cast(op, _) => {
            record_operand_use(op, span, uses);
        }
        Rvalue::BinaryOp(_, l, r) => {
            record_operand_use(l, span, uses);
            record_operand_use(r, span, uses);
        }
        Rvalue::Aggregate(_, ops) => {
            for op in ops {
                record_operand_use(op, span, uses);
            }
        }
        Rvalue::Ref { place, .. } | Rvalue::Discriminant(place) => {
            if place.has_deref() {
                uses.insert(place.local, span);
            }
        }
    }
}

fn record_operand_use(op: &Operand, span: Span, uses: &mut HashMap<LocalId, Span>) {
    if let Operand::Copy(p) | Operand::Move(p) = op {
        uses.insert(p.local, span);
    }
}
