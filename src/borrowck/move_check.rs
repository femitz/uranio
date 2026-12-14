use std::collections::{HashMap, HashSet};

use crate::diagnostics::Diagnostic;
use crate::mir::*;
use crate::span::Span;
use crate::types::TypeArena;

/// Estado de inicialização e moves em um ponto do CFG.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveState {
    /// Locais que podem estar inicializados em pelo menos um caminho até este ponto.
    pub maybe_init: HashSet<LocalId>,
    /// Locais que podem estar não-inicializados em pelo menos um caminho até este ponto.
    pub maybe_uninit: HashSet<LocalId>,
    /// Caminhos que podem ter sido movidos, junto com o span onde o move ocorreu.
    pub moved_places: HashMap<Place, Span>,
}

impl MoveState {
    fn entry_for(body: &Body) -> Self {
        let mut maybe_init = HashSet::new();
        let mut maybe_uninit = HashSet::new();
        for idx in 0..body.locals.len() {
            let local = LocalId(idx);
            if body.is_param(local) {
                maybe_init.insert(local);
            } else {
                maybe_uninit.insert(local);
            }
        }
        Self {
            maybe_init,
            maybe_uninit,
            moved_places: HashMap::new(),
        }
    }

    fn bottom() -> Self {
        Self {
            maybe_init: HashSet::new(),
            maybe_uninit: HashSet::new(),
            moved_places: HashMap::new(),
        }
    }

    fn join(&mut self, other: &MoveState) -> bool {
        let mut changed = false;
        for &l in &other.maybe_init {
            if self.maybe_init.insert(l) {
                changed = true;
            }
        }
        for &l in &other.maybe_uninit {
            if self.maybe_uninit.insert(l) {
                changed = true;
            }
        }
        for (place, &span) in &other.moved_places {
            if !self.moved_places.contains_key(place) {
                self.moved_places.insert(place.clone(), span);
                changed = true;
            }
        }
        changed
    }

    pub fn is_definitely_init(&self, local: LocalId) -> bool {
        self.maybe_init.contains(&local)
            && !self.maybe_uninit.contains(&local)
            && !self.moved_places.keys().any(|p| p.local == local)
    }

    pub fn is_maybe_init(&self, local: LocalId) -> bool {
        self.maybe_init.contains(&local)
    }

    pub fn is_definitely_uninit(&self, local: LocalId) -> bool {
        !self.maybe_init.contains(&local)
    }
}

pub struct MoveAnalysis {
    pub entry_states: Vec<MoveState>,
    pub reachable: Vec<bool>,
}

pub fn analyze_moves(
    types: &TypeArena,
    body: &Body,
    diagnostics: &mut Vec<Diagnostic>,
) -> MoveAnalysis {
    let bb_count = body.basic_blocks.len();
    let mut entry_states = vec![MoveState::bottom(); bb_count];
    let mut reachable = vec![false; bb_count];

    if bb_count == 0 {
        return MoveAnalysis {
            entry_states,
            reachable,
        };
    }

    entry_states[0] = MoveState::entry_for(body);
    reachable[0] = true;

    // 1. Análise dataflow forward até ponto fixo (sem emitir diagnósticos duplicados)
    let mut changed = true;
    while changed {
        changed = false;
        for bb_idx in 0..bb_count {
            if !reachable[bb_idx] {
                continue;
            }
            let mut state = entry_states[bb_idx].clone();
            let bb = &body.basic_blocks[bb_idx];
            for stmt in &bb.statements {
                apply_stmt_move(stmt, &mut state, None, body, types);
            }
            apply_term_move(&bb.terminator, &mut state, None, body, types);

            for succ in bb.terminator.successors() {
                if !reachable[succ.0] {
                    reachable[succ.0] = true;
                    entry_states[succ.0] = state.clone();
                    changed = true;
                } else if entry_states[succ.0].join(&state) {
                    changed = true;
                }
            }
        }
    }

    // 2. Passagem única de diagnóstico por bloco alcançável
    for bb_idx in 0..bb_count {
        if !reachable[bb_idx] {
            continue;
        }
        let mut state = entry_states[bb_idx].clone();
        let bb = &body.basic_blocks[bb_idx];
        for stmt in &bb.statements {
            apply_stmt_move(stmt, &mut state, Some(diagnostics), body, types);
        }
        apply_term_move(&bb.terminator, &mut state, Some(diagnostics), body, types);
    }

    MoveAnalysis {
        entry_states,
        reachable,
    }
}

pub fn step_stmt_move(
    stmt: &Statement,
    state: &mut MoveState,
    body: &Body,
    types: &TypeArena,
) {
    apply_stmt_move(stmt, state, None, body, types);
}

fn apply_stmt_move(
    stmt: &Statement,
    state: &mut MoveState,
    mut diagnostics: Option<&mut Vec<Diagnostic>>,
    body: &Body,
    types: &TypeArena,
) {
    match &stmt.kind {
        StatementKind::StorageLive(local) => {
            state.maybe_init.remove(local);
            state.maybe_uninit.insert(*local);
            state.moved_places.retain(|p, _| p.local != *local);
        }
        StatementKind::StorageDead(local) => {
            state.maybe_init.remove(local);
            state.maybe_uninit.insert(*local);
            state.moved_places.retain(|p, _| p.local != *local);
        }
        StatementKind::Assign(target, rvalue) => {
            // Verifica leitura/move no rvalue primeiro
            check_rvalue_move(rvalue, stmt.span, state, diagnostics.as_deref_mut(), body, types);

            // Se o target tem deref (ex.: `(*r).0 = 1`), `r` é lido!
            if target.has_deref() {
                let root = Place::from_local(target.local);
                check_place_usable(&root, stmt.span, false, state, diagnostics, body, types);
            } else {
                // Atribuição reinicializa `target` (e limpa moves anteriores dentro de `target`)
                state.moved_places.retain(|p, _| !target.is_prefix_of(p));
                if target.projection.is_empty() {
                    state.maybe_init.insert(target.local);
                    state.maybe_uninit.remove(&target.local);
                }
            }
        }
        StatementKind::Nop => {}
    }
}

fn apply_term_move(
    term: &Terminator,
    state: &mut MoveState,
    mut diagnostics: Option<&mut Vec<Diagnostic>>,
    body: &Body,
    types: &TypeArena,
) {
    match &term.kind {
        TerminatorKind::SwitchInt { discr, .. } => {
            check_operand_move(discr, term.span, state, diagnostics, body, types);
        }
        TerminatorKind::Call {
            args, destination, ..
        }
        | TerminatorKind::BuiltinCall {
            args, destination, ..
        } => {
            for arg in args {
                check_operand_move(arg, term.span, state, diagnostics.as_deref_mut(), body, types);
            }
            if destination.has_deref() {
                let root = Place::from_local(destination.local);
                check_place_usable(&root, term.span, false, state, diagnostics, body, types);
            } else {
                state
                    .moved_places
                    .retain(|p, _| !destination.is_prefix_of(p));
                if destination.projection.is_empty() {
                    state.maybe_init.insert(destination.local);
                    state.maybe_uninit.remove(&destination.local);
                }
            }
        }
        TerminatorKind::Drop { place, .. } => {
            state.moved_places.retain(|p, _| !place.is_prefix_of(p));
            if place.projection.is_empty() {
                state.maybe_init.remove(&place.local);
                state.maybe_uninit.insert(place.local);
            }
        }
        TerminatorKind::Goto { .. } | TerminatorKind::Return | TerminatorKind::Unreachable => {}
    }
}

fn check_rvalue_move(
    rvalue: &Rvalue,
    span: Span,
    state: &mut MoveState,
    mut diagnostics: Option<&mut Vec<Diagnostic>>,
    body: &Body,
    types: &TypeArena,
) {
    match rvalue {
        Rvalue::Use(op) | Rvalue::UnaryOp(_, op) | Rvalue::Cast(op, _) => {
            check_operand_move(op, span, state, diagnostics, body, types);
        }
        Rvalue::BinaryOp(_, l, r) => {
            check_operand_move(l, span, state, diagnostics.as_deref_mut(), body, types);
            check_operand_move(r, span, state, diagnostics, body, types);
        }
        Rvalue::Aggregate(_, ops) => {
            for op in ops {
                check_operand_move(op, span, state, diagnostics.as_deref_mut(), body, types);
            }
        }
        Rvalue::Ref { place, .. } | Rvalue::Discriminant(place) => {
            check_place_usable(place, span, false, state, diagnostics, body, types);
        }
    }
}

fn check_operand_move(
    op: &Operand,
    span: Span,
    state: &mut MoveState,
    diagnostics: Option<&mut Vec<Diagnostic>>,
    body: &Body,
    types: &TypeArena,
) {
    match op {
        Operand::Copy(place) => {
            check_place_usable(place, span, false, state, diagnostics, body, types);
        }
        Operand::Move(place) => {
            check_place_usable(place, span, true, state, diagnostics, body, types);
        }
        Operand::Const(_) => {}
    }
}

fn check_place_usable(
    place: &Place,
    span: Span,
    is_move: bool,
    state: &mut MoveState,
    diagnostics: Option<&mut Vec<Diagnostic>>,
    body: &Body,
    types: &TypeArena,
) {
    // Mover um valor !Copy de trás de uma referência (`*r`) é proibido!
    if is_move && place.has_deref() {
        if let Some(diags) = diagnostics {
            let root_decl = &body.locals[place.local.0];
            let name = root_decl.name.as_deref().unwrap_or("value");
            diags.push(
                Diagnostic::error(
                    "E0301",
                    format!("cannot move out of borrowed reference `{name}`"),
                    span,
                )
                .with_label(span, "move occurs behind a reference")
                .with_help("borrow the value instead of moving it out of a reference"),
            );
        }
        return;
    }

    // Se há deref (leitura/reborrow), verificamos apenas se a própria referência local não foi movida.
    let check_target = if place.has_deref() {
        Place::from_local(place.local)
    } else {
        place.clone()
    };

    if let Some((moved_place, &move_span)) = state
        .moved_places
        .iter()
        .find(|(mp, _)| mp.overlaps(&check_target))
    {
        if let Some(diags) = diagnostics {
            let decl = &body.locals[check_target.local.0];
            let name = decl
                .name
                .as_deref()
                .map(|n| format!("`{n}`"))
                .unwrap_or_else(|| format!("`_{}`", check_target.local.0));
            let ty_str = types.display(decl.ty);
            let is_partial = !moved_place.projection.is_empty() && check_target.projection.is_empty();
            let title = if is_partial {
                format!("use of partially moved value {name}")
            } else {
                format!("use of moved value {name}")
            };

            let mut diag = Diagnostic::error("E0301", title, span)
                .with_label(span, "value used here after move")
                .with_secondary_label(move_span, "value moved here");
            if !decl.is_temp {
                diag = diag.with_secondary_label(
                    decl.span,
                    format!("move occurs because {name} has type `{ty_str}`, which is not `Copy`"),
                );
            }
            diag = diag.with_help("consider borrowing with `&` instead of moving ownership");
            diags.push(diag);
        }
        return;
    }

    if is_move {
        state.moved_places.insert(place.clone(), span);
        if place.projection.is_empty() {
            state.maybe_uninit.insert(place.local);
            state.maybe_init.remove(&place.local);
        }
    }
}
