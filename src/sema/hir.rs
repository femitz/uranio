use crate::ast::{AssignOp, BinaryOp, Literal, Mutability, UnaryOp};
use crate::span::Span;
use crate::types::{ConstId, EnumId, FunctionId, StructId, TypeArena, TypeId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LocalVarId(pub usize);

#[derive(Debug, Clone)]
pub struct HirLocal {
    pub id: LocalVarId,
    pub name: String,
    pub ty: TypeId,
    pub mutability: Mutability,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct HirProgram {
    pub types: TypeArena,
    pub consts: Vec<HirConst>,
    pub functions: Vec<HirFunction>,
}

#[derive(Debug, Clone)]
pub struct HirConst {
    pub id: ConstId,
    pub ty: TypeId,
    pub value: HirExpr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct HirFunction {
    pub id: FunctionId,
    pub name: String,
    pub params: Vec<LocalVarId>,
    pub locals: Vec<HirLocal>,
    pub ret_ty: TypeId,
    pub body: HirBlock,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct HirBlock {
    pub stmts: Vec<HirStmt>,
    pub tail_expr: Option<Box<HirExpr>>,
    pub ty: TypeId,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct HirStmt {
    pub kind: HirStmtKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum HirStmtKind {
    VarDecl {
        local: LocalVarId,
        init: HirExpr,
    },
    Expr(HirExpr),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinKind {
    Print,
    Println,
    Assert,
}

#[derive(Debug, Clone)]
pub struct HirExpr {
    pub kind: HirExprKind,
    pub ty: TypeId,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum HirExprKind {
    Literal(Literal),
    Local(LocalVarId),
    Const(ConstId),
    Block(HirBlock),
    Unary {
        op: UnaryOp,
        operand: Box<HirExpr>,
    },
    Borrow {
        mutable: bool,
        operand: Box<HirExpr>,
    },
    Binary {
        op: BinaryOp,
        left: Box<HirExpr>,
        right: Box<HirExpr>,
    },
    Assign {
        op: AssignOp,
        target: Box<HirExpr>,
        value: Box<HirExpr>,
    },
    Cast {
        expr: Box<HirExpr>,
        target_ty: TypeId,
    },
    Range {
        start: Box<HirExpr>,
        end: Box<HirExpr>,
        inclusive: bool,
    },
    Call {
        func: FunctionId,
        args: Vec<HirExpr>,
    },
    BuiltinCall {
        builtin: BuiltinKind,
        args: Vec<HirExpr>,
    },
    Field {
        object: Box<HirExpr>,
        field_idx: usize,
    },
    StructInit {
        struct_id: StructId,
        /// Campos ordenados exatamente por `field_idx` da definição do struct.
        fields: Vec<HirExpr>,
    },
    EnumInit {
        enum_id: EnumId,
        variant_idx: usize,
        fields: Vec<HirExpr>,
    },
    If {
        condition: Box<HirExpr>,
        then_branch: HirBlock,
        else_branch: Option<Box<HirExpr>>,
    },
    While {
        condition: Box<HirExpr>,
        body: HirBlock,
    },
    Loop {
        body: HirBlock,
    },
    For {
        binding: LocalVarId,
        iterable: Box<HirExpr>,
        body: HirBlock,
    },
    Match {
        scrutinee: Box<HirExpr>,
        arms: Vec<HirMatchArm>,
    },
    Return(Option<Box<HirExpr>>),
    Break(Option<Box<HirExpr>>),
    Continue,
    Error,
}

#[derive(Debug, Clone)]
pub struct HirMatchArm {
    pub pattern: HirPattern,
    pub body: HirExpr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct HirPattern {
    pub kind: HirPatternKind,
    pub ty: TypeId,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum HirPatternKind {
    Wildcard,
    Binding(LocalVarId),
    Literal(Literal),
    NegativeInt(u128),
    EnumVariant {
        enum_id: EnumId,
        variant_idx: usize,
        fields: Vec<HirPattern>,
    },
}
