pub mod lower;
pub mod pretty;

use crate::ast::{BinaryOp, Mutability, UnaryOp};
use crate::sema::hir::BuiltinKind;
use crate::span::Span;
use crate::types::{ConstId, EnumId, FunctionId, StructId, TypeArena, TypeId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LocalId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BasicBlockId(pub usize);

/// Ponto exato no CFG: `(bloco, índice do statement)`.
/// Se `statement_index == block.statements.len()`, representa o terminator do bloco.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Location {
    pub block: BasicBlockId,
    pub statement_index: usize,
}

#[derive(Debug, Clone)]
pub struct MirProgram {
    pub types: TypeArena,
    pub consts: Vec<ConstValue>,
    pub bodies: Vec<Body>,
}

#[derive(Debug, Clone)]
pub struct Body {
    pub func_id: FunctionId,
    pub name: String,
    pub arg_count: usize,
    pub locals: Vec<LocalDecl>,
    pub basic_blocks: Vec<BasicBlockData>,
    pub span: Span,
}

impl Body {
    pub fn return_local() -> LocalId {
        LocalId(0)
    }

    pub fn is_param(&self, local: LocalId) -> bool {
        local.0 >= 1 && local.0 <= self.arg_count
    }

    /// Retorna os blocos predecessores de cada bloco básico do CFG.
    pub fn predecessors(&self) -> Vec<Vec<BasicBlockId>> {
        let mut preds = vec![Vec::new(); self.basic_blocks.len()];
        for (idx, bb) in self.basic_blocks.iter().enumerate() {
            let from = BasicBlockId(idx);
            for succ in bb.terminator.successors() {
                preds[succ.0].push(from);
            }
        }
        preds
    }
}

#[derive(Debug, Clone)]
pub struct LocalDecl {
    pub ty: TypeId,
    pub mutability: Mutability,
    pub name: Option<String>,
    pub is_temp: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct BasicBlockData {
    pub statements: Vec<Statement>,
    pub terminator: Terminator,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Place {
    pub local: LocalId,
    pub projection: Vec<PlaceElem>,
}

impl Place {
    pub fn from_local(local: LocalId) -> Self {
        Self {
            local,
            projection: Vec::new(),
        }
    }

    pub fn project(mut self, elem: PlaceElem) -> Self {
        self.projection.push(elem);
        self
    }

    /// Verifica se `self` e `other` podem referir-se a regiões de memória sobrepostas.
    /// Exemplos:
    /// - `_1` e `_1.0` se sobrepõem (prefixo).
    /// - `_1.0` e `_1.1` são disjuntos!
    /// - `_1` e `_2` são disjuntos.
    pub fn overlaps(&self, other: &Place) -> bool {
        if self.local != other.local {
            return false;
        }
        for (a, b) in self.projection.iter().zip(other.projection.iter()) {
            if a != b {
                return false;
            }
        }
        true
    }

    /// Retorna `true` se `self` é prefixo (ou igual) de `other` (ex.: `_1` é prefixo de `_1.0`).
    pub fn is_prefix_of(&self, other: &Place) -> bool {
        self.local == other.local
            && self.projection.len() <= other.projection.len()
            && self
                .projection
                .iter()
                .zip(other.projection.iter())
                .all(|(a, b)| a == b)
    }

    pub fn has_deref(&self) -> bool {
        self.projection
            .iter()
            .any(|e| matches!(e, PlaceElem::Deref))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlaceElem {
    Deref,
    Field(usize),
    Downcast(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BorrowKind {
    Shared,
    Mut,
}

#[derive(Debug, Clone)]
pub enum ConstValue {
    Int(u128, TypeId),
    Float(f64, TypeId),
    Bool(bool),
    Char(char),
    String(String),
    Void,
    ConstItem(ConstId),
}

#[derive(Debug, Clone)]
pub enum Operand {
    Copy(Place),
    Move(Place),
    Const(ConstValue),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AggregateKind {
    Struct(StructId),
    EnumVariant(EnumId, usize),
}

#[derive(Debug, Clone)]
pub enum Rvalue {
    Use(Operand),
    Ref {
        kind: BorrowKind,
        place: Place,
    },
    UnaryOp(UnaryOp, Operand),
    BinaryOp(BinaryOp, Operand, Operand),
    Cast(Operand, TypeId),
    Aggregate(AggregateKind, Vec<Operand>),
    Discriminant(Place),
}

#[derive(Debug, Clone)]
pub struct Statement {
    pub kind: StatementKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum StatementKind {
    Assign(Place, Rvalue),
    StorageLive(LocalId),
    StorageDead(LocalId),
    Nop,
}

#[derive(Debug, Clone)]
pub struct Terminator {
    pub kind: TerminatorKind,
    pub span: Span,
}

impl Terminator {
    pub fn successors(&self) -> Vec<BasicBlockId> {
        match &self.kind {
            TerminatorKind::Goto { target } => vec![*target],
            TerminatorKind::SwitchInt {
                targets, otherwise, ..
            } => {
                let mut out: Vec<BasicBlockId> = targets.iter().map(|(_, bb)| *bb).collect();
                out.push(*otherwise);
                out
            }
            TerminatorKind::Call { target, .. }
            | TerminatorKind::BuiltinCall { target, .. }
            | TerminatorKind::Drop { target, .. } => vec![*target],
            TerminatorKind::Return | TerminatorKind::Unreachable => Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum TerminatorKind {
    Goto {
        target: BasicBlockId,
    },
    SwitchInt {
        discr: Operand,
        targets: Vec<(u128, BasicBlockId)>,
        otherwise: BasicBlockId,
    },
    Call {
        func: FunctionId,
        args: Vec<Operand>,
        destination: Place,
        target: BasicBlockId,
    },
    BuiltinCall {
        builtin: BuiltinKind,
        args: Vec<Operand>,
        destination: Place,
        target: BasicBlockId,
    },
    Drop {
        place: Place,
        target: BasicBlockId,
    },
    Return,
    Unreachable,
}
