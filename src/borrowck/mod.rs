pub mod drop_elab;
pub mod liveness;
pub mod move_check;
pub mod nll;

use crate::diagnostics::Diagnostic;
use crate::mir::MirProgram;

/// Executa o Borrow Checker NLL completo + Drop Elaboration sobre todo o `MirProgram`.
pub fn check_program(mir: &mut MirProgram) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let types = mir.types.clone();

    for body in &mut mir.bodies {
        let prev_err_count = diagnostics.len();

        let moves = move_check::analyze_moves(&types, body, &mut diagnostics);
        let liveness = liveness::LivenessAnalysis::compute(body);
        nll::check_borrows(&types, body, &moves, &liveness, &mut diagnostics);

        // Só elabora drops se a função passou limpa pelo Borrow Checker
        if diagnostics.len() == prev_err_count {
            drop_elab::elaborate_drops(&types, body, &moves);
        }
    }

    diagnostics
}
