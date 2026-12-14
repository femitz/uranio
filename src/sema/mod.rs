pub mod hir;

use std::collections::{HashMap, HashSet};

use crate::ast::{
    self, AssignOp, BinaryOp, Block, ConstItem, EnumDecl, Expr, ExprKind, FunctionDecl, Item,
    ItemKind, Literal, Mutability, Param, Path, Pattern, PatternKind, Program, StmtKind,
    StructDecl, TypeExpr, TypeKind, UnaryOp, VariantPayload,
};
use crate::diagnostics::Diagnostic;
use crate::lexer::token::PrimitiveKind;
use crate::span::Span;
use crate::types::{
    ConstDef, ConstId, EnumDef, EnumId, FieldDef, FunctionId, FunctionSig, ParamSig, StructDef,
    StructId, Type, TypeArena, TypeId, VariantDef, VariantFieldsDef,
};
use hir::*;

pub struct SemaOutput {
    pub hir: HirProgram,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn check(program: &Program) -> SemaOutput {
    let mut checker = TypeChecker::new();
    checker.check_program(program);
    SemaOutput {
        hir: HirProgram {
            types: checker.types,
            consts: checker.hir_consts,
            functions: checker.hir_functions,
        },
        diagnostics: checker.diagnostics,
    }
}

#[derive(Debug, Clone, Copy)]
enum TypeDecl {
    Struct(StructId),
    Enum(EnumId),
}

struct LoopContext {
    break_ty: Option<TypeId>,
}

struct FnContext {
    ret_ty: TypeId,
    self_ty: Option<TypeId>,
    locals: Vec<HirLocal>,
    scopes: Vec<HashMap<String, LocalVarId>>,
    loops: Vec<LoopContext>,
}

impl FnContext {
    fn new(ret_ty: TypeId, self_ty: Option<TypeId>) -> Self {
        Self {
            ret_ty,
            self_ty,
            locals: Vec::new(),
            scopes: vec![HashMap::new()],
            loops: Vec::new(),
        }
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn add_local(
        &mut self,
        name: String,
        ty: TypeId,
        mutability: Mutability,
        span: Span,
    ) -> LocalVarId {
        let id = LocalVarId(self.locals.len());
        self.locals.push(HirLocal {
            id,
            name: name.clone(),
            ty,
            mutability,
            span,
        });
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name, id);
        }
        id
    }

    fn lookup(&self, name: &str) -> Option<LocalVarId> {
        for scope in self.scopes.iter().rev() {
            if let Some(&id) = scope.get(name) {
                return Some(id);
            }
        }
        None
    }
}

struct PendingFn<'a> {
    id: FunctionId,
    decl: &'a FunctionDecl,
    self_ty: Option<TypeId>,
}

struct PendingConst<'a> {
    id: ConstId,
    item: &'a ConstItem,
}

struct TypeChecker {
    types: TypeArena,
    type_names: HashMap<String, TypeDecl>,
    func_names: HashMap<String, FunctionId>,
    const_names: HashMap<String, ConstId>,
    methods: HashMap<(TypeId, String), FunctionId>,
    diagnostics: Vec<Diagnostic>,
    hir_consts: Vec<HirConst>,
    hir_functions: Vec<HirFunction>,
}

impl TypeChecker {
    fn new() -> Self {
        Self {
            types: TypeArena::new(),
            type_names: HashMap::new(),
            func_names: HashMap::new(),
            const_names: HashMap::new(),
            methods: HashMap::new(),
            diagnostics: Vec::new(),
            hir_consts: Vec::new(),
            hir_functions: Vec::new(),
        }
    }

    fn check_program(&mut self, program: &Program) {
        // Pass 1: registrar todos os nomes de `struct` e `enum` (permite referências mútuas)
        for item in &program.items {
            self.register_type_decl(item);
        }

        // Pass 2: resolver campos de structs, variantes de enums, constantes e assinaturas
        let mut pending_consts = Vec::new();
        let mut pending_fns = Vec::new();
        for item in &program.items {
            self.collect_item_signatures(item, &mut pending_consts, &mut pending_fns);
        }

        // Pass 3: checar inicializadores de constantes de módulo e corpos de funções/métodos
        for pc in pending_consts {
            self.check_const_item(pc);
        }
        for pf in pending_fns {
            self.check_function_body(pf);
        }
    }

    // -------------------------------------------------------------------------
    // Pass 1: Declaração de nomes de tipos
    // -------------------------------------------------------------------------

    fn register_type_decl(&mut self, item: &Item) {
        match &item.kind {
            ItemKind::Struct(s) => {
                if self.type_names.contains_key(&s.name.name) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0200",
                            format!("duplicate type definition `{}`", s.name.name),
                            s.name.span,
                        )
                        .with_label(s.name.span, "redefined here"),
                    );
                    return;
                }
                let id = StructId(self.types.structs.len());
                self.types.structs.push(StructDef {
                    id,
                    name: s.name.name.clone(),
                    fields: Vec::new(),
                    span: s.span,
                });
                self.types.intern(Type::Struct(id));
                self.type_names
                    .insert(s.name.name.clone(), TypeDecl::Struct(id));
            }
            ItemKind::Enum(e) => {
                if self.type_names.contains_key(&e.name.name) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0200",
                            format!("duplicate type definition `{}`", e.name.name),
                            e.name.span,
                        )
                        .with_label(e.name.span, "redefined here"),
                    );
                    return;
                }
                let id = EnumId(self.types.enums.len());
                self.types.enums.push(EnumDef {
                    id,
                    name: e.name.name.clone(),
                    variants: Vec::new(),
                    span: e.span,
                });
                self.types.intern(Type::Enum(id));
                self.type_names
                    .insert(e.name.name.clone(), TypeDecl::Enum(id));
            }
            _ => {}
        }
    }

    // -------------------------------------------------------------------------
    // Pass 2: Resolução de assinaturas e definições
    // -------------------------------------------------------------------------

    fn collect_item_signatures<'a>(
        &mut self,
        item: &'a Item,
        pending_consts: &mut Vec<PendingConst<'a>>,
        pending_fns: &mut Vec<PendingFn<'a>>,
    ) {
        match &item.kind {
            ItemKind::Struct(s) => self.resolve_struct_fields(s),
            ItemKind::Enum(e) => self.resolve_enum_variants(e),
            ItemKind::Const(c) => {
                if self.const_names.contains_key(&c.name.name) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0200",
                            format!("duplicate constant `{}`", c.name.name),
                            c.name.span,
                        )
                        .with_label(c.name.span, "redefined here"),
                    );
                    return;
                }
                let ty = self.resolve_type(&c.ty, None);
                let id = ConstId(self.types.consts.len());
                self.types.consts.push(ConstDef {
                    id,
                    name: c.name.name.clone(),
                    ty,
                    span: c.span,
                });
                self.const_names.insert(c.name.name.clone(), id);
                pending_consts.push(PendingConst { id, item: c });
            }
            ItemKind::Function(f) => {
                if self.func_names.contains_key(&f.name.name) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0200",
                            format!("duplicate function `{}`", f.name.name),
                            f.name.span,
                        )
                        .with_label(f.name.span, "redefined here"),
                    );
                    return;
                }
                let id = self.register_function_sig(f, None);
                self.func_names.insert(f.name.name.clone(), id);
                pending_fns.push(PendingFn {
                    id,
                    decl: f,
                    self_ty: None,
                });
            }
            ItemKind::Impl(imp) => {
                let target_ty = self.resolve_type_path(&imp.target, None);
                if self.types.is_error(target_ty) {
                    return;
                }
                for method in &imp.methods {
                    let key = (target_ty, method.name.name.clone());
                    if self.methods.contains_key(&key) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0200",
                                format!(
                                    "duplicate method `{}` for type `{}`",
                                    method.name.name,
                                    self.types.display(target_ty)
                                ),
                                method.name.span,
                            )
                            .with_label(method.name.span, "redefined here"),
                        );
                        continue;
                    }
                    let id = self.register_function_sig(method, Some(target_ty));
                    self.methods.insert(key, id);
                    pending_fns.push(PendingFn {
                        id,
                        decl: method,
                        self_ty: Some(target_ty),
                    });
                }
            }
            ItemKind::Import(_) | ItemKind::Mod { .. } => {}
        }
    }

    fn resolve_struct_fields(&mut self, s: &StructDecl) {
        let Some(TypeDecl::Struct(sid)) = self.type_names.get(&s.name.name).copied() else {
            return;
        };
        let mut seen = HashSet::new();
        let mut fields = Vec::new();
        for f in &s.fields {
            if !seen.insert(f.name.name.clone()) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0200",
                        format!("duplicate field `{}` in struct `{}`", f.name.name, s.name.name),
                        f.name.span,
                    )
                    .with_label(f.name.span, "duplicate field here"),
                );
                continue;
            }
            let ty = self.resolve_type(&f.ty, None);
            self.forbid_ref_in_data_type(ty, f.ty.span);
            fields.push(FieldDef {
                name: f.name.name.clone(),
                ty,
                span: f.span,
            });
        }
        self.types.structs[sid.0].fields = fields;
    }

    fn resolve_enum_variants(&mut self, e: &EnumDecl) {
        let Some(TypeDecl::Enum(eid)) = self.type_names.get(&e.name.name).copied() else {
            return;
        };
        let mut seen = HashSet::new();
        let mut variants = Vec::new();
        for v in &e.variants {
            if !seen.insert(v.name.name.clone()) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0200",
                        format!("duplicate variant `{}` in enum `{}`", v.name.name, e.name.name),
                        v.name.span,
                    )
                    .with_label(v.name.span, "duplicate variant here"),
                );
                continue;
            }
            let fields = match &v.payload {
                VariantPayload::Unit => VariantFieldsDef::Unit,
                VariantPayload::Tuple(tys) => {
                    let resolved = tys
                        .iter()
                        .map(|t| {
                            let ty = self.resolve_type(t, None);
                            self.forbid_ref_in_data_type(ty, t.span);
                            ty
                        })
                        .collect();
                    VariantFieldsDef::Tuple(resolved)
                }
                VariantPayload::Struct(flds) => {
                    let resolved = flds
                        .iter()
                        .map(|f| {
                            let ty = self.resolve_type(&f.ty, None);
                            self.forbid_ref_in_data_type(ty, f.ty.span);
                            FieldDef {
                                name: f.name.name.clone(),
                                ty,
                                span: f.span,
                            }
                        })
                        .collect();
                    VariantFieldsDef::Struct(resolved)
                }
            };
            variants.push(VariantDef {
                name: v.name.name.clone(),
                fields,
                span: v.span,
            });
        }
        self.types.enums[eid.0].variants = variants;
    }

    /// Spec v0.1 §5.4: structs e enums guardam apenas valores owned na v0.1 (`&'a T` entra na v0.2).
    fn forbid_ref_in_data_type(&mut self, ty: TypeId, span: Span) {
        if matches!(self.types.get(ty), Type::Ref { .. }) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0210",
                    format!(
                        "reference type `{}` is not allowed inside `struct` or `enum` in Uranio v0.1",
                        self.types.display(ty)
                    ),
                    span,
                )
                .with_label(span, "reference field requires explicit lifetimes (planned for v0.2)")
                .with_help("store an owned value instead (for example `string` instead of `&string`)"),
            );
        }
    }

    fn register_function_sig(&mut self, f: &FunctionDecl, self_ty: Option<TypeId>) -> FunctionId {
        let mut params = Vec::new();
        let mut seen_params = HashSet::new();

        for (idx, p) in f.params.iter().enumerate() {
            match p {
                Param::SelfParam {
                    by_ref,
                    mutable,
                    span,
                } => {
                    if idx != 0 || self_ty.is_none() {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0202",
                                "`self` parameter is only allowed as the first parameter of a method inside `impl`",
                                *span,
                            )
                            .with_label(*span, "invalid `self` parameter here"),
                        );
                        continue;
                    }
                    let owner = self_ty.unwrap();
                    let ty = if *by_ref {
                        self.types.make_ref(*mutable, owner)
                    } else {
                        owner
                    };
                    params.push(ParamSig {
                        name: "self".to_string(),
                        ty,
                        is_self: true,
                        span: *span,
                    });
                }
                Param::Typed { name, ty, span } => {
                    if !seen_params.insert(name.name.clone()) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0200",
                                format!("duplicate parameter `{}`", name.name),
                                name.span,
                            )
                            .with_label(name.span, "redefined here"),
                        );
                    }
                    let resolved = self.resolve_type(ty, self_ty);
                    params.push(ParamSig {
                        name: name.name.clone(),
                        ty: resolved,
                        is_self: false,
                        span: *span,
                    });
                }
            }
        }

        let ret = match &f.return_type {
            Some(rt) => self.resolve_type(rt, self_ty),
            None => self.types.void_ty,
        };

        // Regra de elisão de retorno por referência (§5.4)
        if matches!(self.types.get(ret), Type::Ref { .. }) {
            let has_ref_self = params
                .first()
                .is_some_and(|p| p.is_self && matches!(self.types.get(p.ty), Type::Ref { .. }));
            let ref_param_count = params
                .iter()
                .filter(|p| matches!(self.types.get(p.ty), Type::Ref { .. }))
                .count();
            if !has_ref_self && ref_param_count != 1 {
                let ret_span = f.return_type.as_ref().map_or(f.name.span, |t| t.span);
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0306",
                        "ambiguous lifetime for returned reference",
                        ret_span,
                    )
                    .with_label(
                        ret_span,
                        "returning a reference requires `&self`/`&mut self` or exactly one reference parameter in v0.1",
                    )
                    .with_help("return an owned value or pass a single reference parameter"),
                );
            }
        }

        let id = FunctionId(self.types.functions.len());
        self.types.functions.push(FunctionSig {
            id,
            name: f.name.name.clone(),
            owner: self_ty,
            params,
            ret,
            span: f.span,
        });
        id
    }

    fn resolve_type(&mut self, ty_expr: &TypeExpr, self_ty: Option<TypeId>) -> TypeId {
        match &ty_expr.kind {
            TypeKind::Primitive(p) => self.types.primitive(*p),
            TypeKind::Ref { mutable, inner } => {
                let inner_id = self.resolve_type(inner, self_ty);
                self.types.make_ref(*mutable, inner_id)
            }
            TypeKind::Path(path) => self.resolve_type_path(path, self_ty),
        }
    }

    fn resolve_type_path(&mut self, path: &Path, self_ty: Option<TypeId>) -> TypeId {
        if path.segments.len() == 1 {
            let seg = &path.segments[0];
            if seg.name == "Self" {
                return match self_ty {
                    Some(ty) => ty,
                    None => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0200",
                                "`Self` is only valid inside an `impl` block",
                                seg.span,
                            )
                            .with_label(seg.span, "not inside an `impl` block"),
                        );
                        self.types.error_ty
                    }
                };
            }
            if let Some(decl) = self.type_names.get(&seg.name).copied() {
                return match decl {
                    TypeDecl::Struct(sid) => self.types.intern(Type::Struct(sid)),
                    TypeDecl::Enum(eid) => self.types.intern(Type::Enum(eid)),
                };
            }
        }

        let joined = join_path(path);
        self.diagnostics.push(
            Diagnostic::error("E0200", format!("unknown type `{joined}`"), path.span)
                .with_label(path.span, "type not found in scope"),
        );
        self.types.error_ty
    }

    // -------------------------------------------------------------------------
    // Pass 3: Checagem de corpos e geração da HIR tipada
    // -------------------------------------------------------------------------

    fn check_const_item(&mut self, pc: PendingConst<'_>) {
        let expected = self.types.consts[pc.id.0].ty;
        let mut ctx = FnContext::new(expected, None);
        let value = self.check_expr(&mut ctx, &pc.item.value, Some(expected));
        self.expect_type(expected, value.ty, value.span, "constant value");
        self.hir_consts.push(HirConst {
            id: pc.id,
            ty: expected,
            value,
            span: pc.item.span,
        });
    }

    fn check_function_body(&mut self, pf: PendingFn<'_>) {
        let sig = self.types.functions[pf.id.0].clone();
        let mut ctx = FnContext::new(sig.ret, pf.self_ty);
        let mut param_ids = Vec::with_capacity(sig.params.len());

        for p in &sig.params {
            // Parâmetros por valor podem ser movidos; `&mut self` é binding imutável para ref mutável.
            let id = ctx.add_local(p.name.clone(), p.ty, Mutability::Const, p.span);
            param_ids.push(id);
        }

        let body = self.check_block(&mut ctx, &pf.decl.body, Some(sig.ret));

        if !self.types.is_compatible(sig.ret, body.ty) {
            let err_span = body
                .tail_expr
                .as_ref()
                .map_or(body.span, |tail| tail.span);
            self.diagnostics.push(
                Diagnostic::error(
                    "E0201",
                    format!(
                        "mismatched return type in function `{}`: expected `{}`, found `{}`",
                        sig.name,
                        self.types.display(sig.ret),
                        self.types.display(body.ty)
                    ),
                    err_span,
                )
                .with_label(
                    err_span,
                    format!(
                        "expected `{}`, found `{}`",
                        self.types.display(sig.ret),
                        self.types.display(body.ty)
                    ),
                )
                .with_secondary_label(sig.span, "return type declared here"),
            );
        }

        self.hir_functions.push(HirFunction {
            id: pf.id,
            name: sig.name,
            params: param_ids,
            locals: ctx.locals,
            ret_ty: sig.ret,
            body,
            span: pf.decl.span,
        });
    }

    fn check_block(
        &mut self,
        ctx: &mut FnContext,
        block: &Block,
        expected: Option<TypeId>,
    ) -> HirBlock {
        ctx.push_scope();
        let mut stmts = Vec::new();
        let mut diverged = false;

        for stmt in &block.stmts {
            match &stmt.kind {
                StmtKind::VarDecl {
                    mutability,
                    name,
                    ty,
                    init,
                } => {
                    let annotated = ty.as_ref().map(|t| self.resolve_type(t, ctx.self_ty));
                    let init_hir = self.check_expr(ctx, init, annotated);
                    let var_ty = if let Some(exp) = annotated {
                        self.expect_type(exp, init_hir.ty, init_hir.span, "variable initializer");
                        exp
                    } else {
                        init_hir.ty
                    };
                    if self.types.is_never(init_hir.ty) {
                        diverged = true;
                    }
                    let local = ctx.add_local(name.name.clone(), var_ty, *mutability, name.span);
                    stmts.push(HirStmt {
                        kind: HirStmtKind::VarDecl {
                            local,
                            init: init_hir,
                        },
                        span: stmt.span,
                    });
                }
                StmtKind::Expr(expr) => {
                    let expr_hir = self.check_expr(ctx, expr, None);
                    if self.types.is_never(expr_hir.ty) {
                        diverged = true;
                    }
                    stmts.push(HirStmt {
                        kind: HirStmtKind::Expr(expr_hir),
                        span: stmt.span,
                    });
                }
                StmtKind::Item(nested) => {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0202",
                            "nested item declarations inside functions are not supported in v0.1",
                            nested.span,
                        )
                        .with_label(nested.span, "move this item to module scope"),
                    );
                }
            }
        }

        let (tail_expr, ty) = if let Some(tail) = &block.tail_expr {
            let tail_hir = self.check_expr(ctx, tail, expected);
            let t = tail_hir.ty;
            (Some(Box::new(tail_hir)), t)
        } else if diverged {
            (None, self.types.never_ty)
        } else {
            (None, self.types.void_ty)
        };

        ctx.pop_scope();
        HirBlock {
            stmts,
            tail_expr,
            ty,
            span: block.span,
        }
    }

    fn check_expr(
        &mut self,
        ctx: &mut FnContext,
        expr: &Expr,
        expected: Option<TypeId>,
    ) -> HirExpr {
        match &expr.kind {
            ExprKind::Literal(lit) => self.check_literal(lit, expr.span, expected),

            ExprKind::SelfValue => {
                if let Some(id) = ctx.lookup("self") {
                    let ty = ctx.locals[id.0].ty;
                    HirExpr {
                        kind: HirExprKind::Local(id),
                        ty,
                        span: expr.span,
                    }
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0200",
                            "`self` is not available in this function",
                            expr.span,
                        )
                        .with_label(expr.span, "no `self` parameter in scope"),
                    );
                    self.error_expr(expr.span)
                }
            }

            ExprKind::Path(path) => self.check_path_expr(ctx, path),

            ExprKind::Block(block) => {
                let hir_block = self.check_block(ctx, block, expected);
                let ty = hir_block.ty;
                HirExpr {
                    kind: HirExprKind::Block(hir_block),
                    ty,
                    span: expr.span,
                }
            }

            ExprKind::Unary { op, operand } => {
                let expected_operand = match op {
                    UnaryOp::Neg => expected.filter(|&t| self.types.is_numeric(t)),
                    UnaryOp::Not => expected.filter(|&t| t == self.types.bool_ty || self.types.is_int(t)),
                    UnaryOp::Deref => None,
                };
                let inner = self.check_expr(ctx, operand, expected_operand);
                if self.types.is_error(inner.ty) {
                    return self.error_expr(expr.span);
                }
                let ty = match op {
                    UnaryOp::Neg => {
                        if self.types.is_signed_int(inner.ty) || self.types.is_float(inner.ty) {
                            inner.ty
                        } else {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0201",
                                    format!(
                                        "cannot apply unary `-` to type `{}`",
                                        self.types.display(inner.ty)
                                    ),
                                    expr.span,
                                )
                                .with_label(inner.span, "expected signed integer or float"),
                            );
                            self.types.error_ty
                        }
                    }
                    UnaryOp::Not => {
                        if inner.ty == self.types.bool_ty || self.types.is_int(inner.ty) {
                            inner.ty
                        } else {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0201",
                                    format!(
                                        "cannot apply `!` to type `{}`",
                                        self.types.display(inner.ty)
                                    ),
                                    expr.span,
                                )
                                .with_label(inner.span, "expected `bool` or integer"),
                            );
                            self.types.error_ty
                        }
                    }
                    UnaryOp::Deref => match self.types.get(inner.ty) {
                        Type::Ref { inner: pointee, .. } => *pointee,
                        _ => {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0201",
                                    format!(
                                        "cannot dereference non-reference type `{}`",
                                        self.types.display(inner.ty)
                                    ),
                                    expr.span,
                                )
                                .with_label(inner.span, "expected `&T` or `&mut T`"),
                            );
                            self.types.error_ty
                        }
                    },
                };
                HirExpr {
                    kind: HirExprKind::Unary {
                        op: *op,
                        operand: Box::new(inner),
                    },
                    ty,
                    span: expr.span,
                }
            }

            ExprKind::Borrow { mutable, operand } => {
                let inner_expected = expected.and_then(|t| match self.types.get(t) {
                    Type::Ref { inner, .. } => Some(*inner),
                    _ => None,
                });
                let inner = self.check_expr(ctx, operand, inner_expected);
                let ty = if self.types.is_error(inner.ty) {
                    self.types.error_ty
                } else {
                    self.types.make_ref(*mutable, inner.ty)
                };
                HirExpr {
                    kind: HirExprKind::Borrow {
                        mutable: *mutable,
                        operand: Box::new(inner),
                    },
                    ty,
                    span: expr.span,
                }
            }

            ExprKind::Binary { op, left, right } => {
                self.check_binary(ctx, *op, left, right, expr.span, expected)
            }

            ExprKind::Assign { op, target, value } => {
                self.check_assign(ctx, *op, target, value, expr.span)
            }

            ExprKind::Cast { expr: inner, ty } => {
                let target_ty = self.resolve_type(ty, ctx.self_ty);
                let inner_hir = self.check_expr(ctx, inner, None);
                if !self.types.is_error(inner_hir.ty)
                    && !self.types.is_error(target_ty)
                    && !self.is_valid_cast(inner_hir.ty, target_ty)
                {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0201",
                            format!(
                                "invalid cast from `{}` to `{}`",
                                self.types.display(inner_hir.ty),
                                self.types.display(target_ty)
                            ),
                            expr.span,
                        )
                        .with_label(expr.span, "non-primitive cast is not supported"),
                    );
                }
                HirExpr {
                    kind: HirExprKind::Cast {
                        expr: Box::new(inner_hir),
                        target_ty,
                    },
                    ty: target_ty,
                    span: expr.span,
                }
            }

            ExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                let s = self.check_expr(ctx, start, None);
                let e = self.check_expr(ctx, end, Some(s.ty));
                self.expect_type(s.ty, e.ty, e.span, "range bound");
                if !self.types.is_error(s.ty) && !self.types.is_int(s.ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0201",
                            format!(
                                "range bounds must be integers, found `{}`",
                                self.types.display(s.ty)
                            ),
                            expr.span,
                        )
                        .with_label(s.span, "expected integer type"),
                    );
                }
                let ty = self.types.make_range(s.ty, *inclusive);
                HirExpr {
                    kind: HirExprKind::Range {
                        start: Box::new(s),
                        end: Box::new(e),
                        inclusive: *inclusive,
                    },
                    ty,
                    span: expr.span,
                }
            }

            ExprKind::Call { callee, args } => self.check_call(ctx, callee, args, expr.span),

            ExprKind::MethodCall {
                receiver,
                method,
                args,
            } => self.check_method_call(ctx, receiver, method, args, expr.span),

            ExprKind::FieldAccess { object, field } => {
                self.check_field_access(ctx, object, field, expr.span)
            }

            ExprKind::Index { object, index } => {
                let _obj = self.check_expr(ctx, object, None);
                let _idx = self.check_expr(ctx, index, Some(self.types.usize_ty));
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0201",
                        "indexing operator `[]` is not supported on this type in v0.1",
                        expr.span,
                    )
                    .with_label(expr.span, "indexable collections are not yet implemented"),
                );
                self.error_expr(expr.span)
            }

            ExprKind::StructInit { path, fields } => {
                self.check_struct_init(ctx, path, fields, expr.span)
            }

            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => self.check_if(ctx, condition, then_branch, else_branch.as_deref(), expr.span, expected),

            ExprKind::While { condition, body } => {
                let cond = self.check_expr(ctx, condition, Some(self.types.bool_ty));
                self.expect_type(self.types.bool_ty, cond.ty, cond.span, "`while` condition");
                ctx.loops.push(LoopContext {
                    break_ty: Some(self.types.void_ty),
                });
                let body_hir = self.check_block(ctx, body, Some(self.types.void_ty));
                ctx.loops.pop();
                self.expect_type(self.types.void_ty, body_hir.ty, body_hir.span, "`while` body");
                HirExpr {
                    kind: HirExprKind::While {
                        condition: Box::new(cond),
                        body: body_hir,
                    },
                    ty: self.types.void_ty,
                    span: expr.span,
                }
            }

            ExprKind::Loop { body } => {
                ctx.loops.push(LoopContext { break_ty: None });
                let body_hir = self.check_block(ctx, body, Some(self.types.void_ty));
                let loop_ctx = ctx.loops.pop().unwrap();
                self.expect_type(self.types.void_ty, body_hir.ty, body_hir.span, "`loop` body");
                let ty = loop_ctx.break_ty.unwrap_or(self.types.never_ty);
                HirExpr {
                    kind: HirExprKind::Loop { body: body_hir },
                    ty,
                    span: expr.span,
                }
            }

            ExprKind::For {
                binding,
                iterable,
                body,
            } => {
                let iter_hir = self.check_expr(ctx, iterable, None);
                let elem_ty = match self.types.get(iter_hir.ty) {
                    Type::Range { elem, .. } => *elem,
                    Type::Error => self.types.error_ty,
                    _ => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0201",
                                format!(
                                    "cannot iterate over type `{}`",
                                    self.types.display(iter_hir.ty)
                                ),
                                iter_hir.span,
                            )
                            .with_label(iter_hir.span, "expected a range like `0..10`"),
                        );
                        self.types.error_ty
                    }
                };
                ctx.push_scope();
                let local = ctx.add_local(
                    binding.name.clone(),
                    elem_ty,
                    Mutability::Const,
                    binding.span,
                );
                ctx.loops.push(LoopContext {
                    break_ty: Some(self.types.void_ty),
                });
                let body_hir = self.check_block(ctx, body, Some(self.types.void_ty));
                ctx.loops.pop();
                ctx.pop_scope();
                self.expect_type(self.types.void_ty, body_hir.ty, body_hir.span, "`for` body");
                HirExpr {
                    kind: HirExprKind::For {
                        binding: local,
                        iterable: Box::new(iter_hir),
                        body: body_hir,
                    },
                    ty: self.types.void_ty,
                    span: expr.span,
                }
            }

            ExprKind::Match { scrutinee, arms } => {
                self.check_match(ctx, scrutinee, arms, expr.span, expected)
            }

            ExprKind::Return(val) => {
                let ret_ty = ctx.ret_ty;
                let hir_val = match val {
                    Some(v) => {
                        let v_hir = self.check_expr(ctx, v, Some(ret_ty));
                        self.expect_type(ret_ty, v_hir.ty, v_hir.span, "`return` value");
                        Some(Box::new(v_hir))
                    }
                    None => {
                        self.expect_type(ret_ty, self.types.void_ty, expr.span, "`return` value");
                        None
                    }
                };
                HirExpr {
                    kind: HirExprKind::Return(hir_val),
                    ty: self.types.never_ty,
                    span: expr.span,
                }
            }

            ExprKind::Break(val) => {
                if ctx.loops.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error("E0205", "`break` outside of a loop", expr.span)
                            .with_label(expr.span, "not inside `while`, `loop`, or `for`"),
                    );
                    return self.error_expr(expr.span);
                }
                let expected_break = ctx.loops.last().and_then(|l| l.break_ty);
                let (hir_val, val_ty) = match val {
                    Some(v) => {
                        let v_hir = self.check_expr(ctx, v, expected_break);
                        let t = v_hir.ty;
                        (Some(Box::new(v_hir)), t)
                    }
                    None => (None, self.types.void_ty),
                };
                if let Some(loop_ctx) = ctx.loops.last_mut() {
                    if let Some(prev_ty) = loop_ctx.break_ty {
                        self.expect_type(prev_ty, val_ty, expr.span, "`break` value");
                    } else {
                        loop_ctx.break_ty = Some(val_ty);
                    }
                }
                HirExpr {
                    kind: HirExprKind::Break(hir_val),
                    ty: self.types.never_ty,
                    span: expr.span,
                }
            }

            ExprKind::Continue => {
                if ctx.loops.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error("E0205", "`continue` outside of a loop", expr.span)
                            .with_label(expr.span, "not inside `while`, `loop`, or `for`"),
                    );
                    return self.error_expr(expr.span);
                }
                HirExpr {
                    kind: HirExprKind::Continue,
                    ty: self.types.never_ty,
                    span: expr.span,
                }
            }
        }
    }

    fn check_literal(&self, lit: &Literal, span: Span, expected: Option<TypeId>) -> HirExpr {
        let ty = match lit {
            Literal::Int { suffix: Some(p), .. } => self.types.primitive(*p),
            Literal::Int { suffix: None, .. } => match expected {
                Some(exp) if self.types.is_int(exp) => exp,
                _ => self.types.i64_ty,
            },
            Literal::Float { suffix: Some(p), .. } => self.types.primitive(*p),
            Literal::Float { suffix: None, .. } => match expected {
                Some(exp) if self.types.is_float(exp) => exp,
                _ => self.types.f64_ty,
            },
            Literal::Bool(_) => self.types.bool_ty,
            Literal::Char(_) => self.types.char_ty,
            Literal::String(_) => self.types.string_ty,
        };
        HirExpr {
            kind: HirExprKind::Literal(lit.clone()),
            ty,
            span,
        }
    }

    fn check_path_expr(&mut self, ctx: &FnContext, path: &Path) -> HirExpr {
        if path.segments.len() == 1 {
            let name = &path.segments[0].name;
            if let Some(local_id) = ctx.lookup(name) {
                let ty = ctx.locals[local_id.0].ty;
                return HirExpr {
                    kind: HirExprKind::Local(local_id),
                    ty,
                    span: path.span,
                };
            }
            if let Some(&const_id) = self.const_names.get(name) {
                let ty = self.types.consts[const_id.0].ty;
                return HirExpr {
                    kind: HirExprKind::Const(const_id),
                    ty,
                    span: path.span,
                };
            }
        }

        // Variante unitária de enum: `Status::Overflow`
        if path.segments.len() == 2 {
            let enum_name = &path.segments[0].name;
            let variant_name = &path.segments[1].name;
            if let Some(TypeDecl::Enum(eid)) = self.type_names.get(enum_name).copied()
                && let Some((vidx, vdef)) = self.types.enums[eid.0].variant_index(variant_name)
            {
                if !matches!(vdef.fields, VariantFieldsDef::Unit) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0203",
                            format!(
                                "enum variant `{enum_name}::{variant_name}` requires payload arguments"
                            ),
                            path.span,
                        )
                        .with_label(path.span, "expected tuple arguments like `Variant(...)`"),
                    );
                    return self.error_expr(path.span);
                }
                let ty = self.types.intern(Type::Enum(eid));
                return HirExpr {
                    kind: HirExprKind::EnumInit {
                        enum_id: eid,
                        variant_idx: vidx,
                        fields: Vec::new(),
                    },
                    ty,
                    span: path.span,
                };
            }
        }

        let joined = join_path(path);
        self.diagnostics.push(
            Diagnostic::error("E0200", format!("cannot find value `{joined}` in this scope"), path.span)
                .with_label(path.span, "not found in scope"),
        );
        self.error_expr(path.span)
    }

    fn check_binary(
        &mut self,
        ctx: &mut FnContext,
        op: BinaryOp,
        left: &Expr,
        right: &Expr,
        span: Span,
        expected: Option<TypeId>,
    ) -> HirExpr {
        match op {
            BinaryOp::And | BinaryOp::Or => {
                let l = self.check_expr(ctx, left, Some(self.types.bool_ty));
                let r = self.check_expr(ctx, right, Some(self.types.bool_ty));
                self.expect_type(self.types.bool_ty, l.ty, l.span, "logical operand");
                self.expect_type(self.types.bool_ty, r.ty, r.span, "logical operand");
                HirExpr {
                    kind: HirExprKind::Binary {
                        op,
                        left: Box::new(l),
                        right: Box::new(r),
                    },
                    ty: self.types.bool_ty,
                    span,
                }
            }
            BinaryOp::Eq | BinaryOp::Ne => {
                let l = self.check_expr(ctx, left, None);
                let r = self.check_expr(ctx, right, Some(l.ty));
                self.expect_type(l.ty, r.ty, r.span, "comparison operand");
                HirExpr {
                    kind: HirExprKind::Binary {
                        op,
                        left: Box::new(l),
                        right: Box::new(r),
                    },
                    ty: self.types.bool_ty,
                    span,
                }
            }
            BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                let l = self.check_expr(ctx, left, None);
                let r = self.check_expr(ctx, right, Some(l.ty));
                if !self.types.is_error(l.ty) && !self.types.is_numeric(l.ty) && l.ty != self.types.char_ty {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0201",
                            format!("cannot order values of type `{}`", self.types.display(l.ty)),
                            span,
                        )
                        .with_label(l.span, "expected numeric or `char` type"),
                    );
                }
                self.expect_type(l.ty, r.ty, r.span, "comparison operand");
                HirExpr {
                    kind: HirExprKind::Binary {
                        op,
                        left: Box::new(l),
                        right: Box::new(r),
                    },
                    ty: self.types.bool_ty,
                    span,
                }
            }
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem => {
                let num_hint = expected.filter(|&t| self.types.is_numeric(t));
                let l = self.check_expr(ctx, left, num_hint);
                let r = self.check_expr(ctx, right, Some(l.ty));
                if !self.types.is_error(l.ty) && !self.types.is_numeric(l.ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0201",
                            format!(
                                "cannot apply arithmetic operator to type `{}`",
                                self.types.display(l.ty)
                            ),
                            span,
                        )
                        .with_label(l.span, "expected numeric type"),
                    );
                }
                self.expect_type(l.ty, r.ty, r.span, "arithmetic operand");
                let ty = if self.types.is_error(l.ty) { r.ty } else { l.ty };
                HirExpr {
                    kind: HirExprKind::Binary {
                        op,
                        left: Box::new(l),
                        right: Box::new(r),
                    },
                    ty,
                    span,
                }
            }
            BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor | BinaryOp::Shl | BinaryOp::Shr => {
                let int_hint = expected.filter(|&t| self.types.is_int(t));
                let l = self.check_expr(ctx, left, int_hint);
                let r = self.check_expr(ctx, right, Some(l.ty));
                if !self.types.is_error(l.ty) && !self.types.is_int(l.ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0201",
                            format!(
                                "cannot apply bitwise operator to type `{}`",
                                self.types.display(l.ty)
                            ),
                            span,
                        )
                        .with_label(l.span, "expected integer type"),
                    );
                }
                self.expect_type(l.ty, r.ty, r.span, "bitwise operand");
                let ty = if self.types.is_error(l.ty) { r.ty } else { l.ty };
                HirExpr {
                    kind: HirExprKind::Binary {
                        op,
                        left: Box::new(l),
                        right: Box::new(r),
                    },
                    ty,
                    span,
                }
            }
        }
    }

    fn check_assign(
        &mut self,
        ctx: &mut FnContext,
        op: AssignOp,
        target: &Expr,
        value: &Expr,
        span: Span,
    ) -> HirExpr {
        let tgt = self.check_expr(ctx, target, None);
        if !is_assignable_place(&tgt.kind) && !self.types.is_error(tgt.ty) {
            self.diagnostics.push(
                Diagnostic::error("E0204", "invalid left-hand side of assignment", tgt.span)
                    .with_label(tgt.span, "cannot assign to this expression"),
            );
        }
        let val = self.check_expr(ctx, value, Some(tgt.ty));
        if op != AssignOp::Assign && !self.types.is_error(tgt.ty) && !self.types.is_numeric(tgt.ty)
        {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0201",
                    format!(
                        "compound assignment requires numeric type, found `{}`",
                        self.types.display(tgt.ty)
                    ),
                    span,
                )
                .with_label(tgt.span, "expected numeric type"),
            );
        }
        self.expect_type(tgt.ty, val.ty, val.span, "assigned value");
        HirExpr {
            kind: HirExprKind::Assign {
                op,
                target: Box::new(tgt),
                value: Box::new(val),
            },
            ty: self.types.void_ty,
            span,
        }
    }

    fn check_call(
        &mut self,
        ctx: &mut FnContext,
        callee: &Expr,
        args: &[Expr],
        span: Span,
    ) -> HirExpr {
        let ExprKind::Path(path) = &callee.kind else {
            self.diagnostics.push(
                Diagnostic::error("E0203", "callee expression is not callable", callee.span)
                    .with_label(callee.span, "expected function or enum variant name"),
            );
            return self.error_expr(span);
        };

        // 1. Chamada simples: função livre ou built-in (`print`, `println`, `assert`)
        if path.segments.len() == 1 {
            let name = &path.segments[0].name;
            if let Some(builtin) = match name.as_str() {
                "print" => Some(BuiltinKind::Print),
                "println" => Some(BuiltinKind::Println),
                "assert" => Some(BuiltinKind::Assert),
                _ => None,
            } {
                return self.check_builtin_call(ctx, builtin, args, span);
            }

            if let Some(&func_id) = self.func_names.get(name) {
                return self.check_function_call(ctx, func_id, args, span);
            }
        }

        // 2. Chamada qualificada: `Counter::new(...)` ou `Status::Ok(...)`
        if path.segments.len() == 2 {
            let type_name = &path.segments[0].name;
            let member = &path.segments[1].name;

            let resolved_type = if type_name == "Self" {
                ctx.self_ty
            } else {
                self.type_names.get(type_name).copied().map(|d| match d {
                    TypeDecl::Struct(sid) => self.types.intern(Type::Struct(sid)),
                    TypeDecl::Enum(eid) => self.types.intern(Type::Enum(eid)),
                })
            };

            if let Some(owner_ty) = resolved_type {
                // Função associada em `impl`
                if let Some(&func_id) = self.methods.get(&(owner_ty, member.clone())) {
                    return self.check_function_call(ctx, func_id, args, span);
                }

                // Construtor de variante tupla de `enum`
                if let Type::Enum(eid) = *self.types.get(owner_ty)
                    && let Some((vidx, vdef)) = self.types.enums[eid.0]
                        .variant_index(member)
                        .map(|(i, v)| (i, v.clone()))
                {
                    return match vdef.fields {
                        VariantFieldsDef::Tuple(field_tys) => {
                            if args.len() != field_tys.len() {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E0203",
                                        format!(
                                            "variant `{type_name}::{member}` expects {} argument(s), found {}",
                                            field_tys.len(),
                                            args.len()
                                        ),
                                        span,
                                    )
                                    .with_label(span, "wrong number of arguments"),
                                );
                                return self.error_expr(span);
                            }
                            let mut hir_args = Vec::with_capacity(args.len());
                            for (arg, &exp_ty) in args.iter().zip(field_tys.iter()) {
                                let a = self.check_expr(ctx, arg, Some(exp_ty));
                                self.expect_type(exp_ty, a.ty, a.span, "variant field");
                                hir_args.push(a);
                            }
                            HirExpr {
                                kind: HirExprKind::EnumInit {
                                    enum_id: eid,
                                    variant_idx: vidx,
                                    fields: hir_args,
                                },
                                ty: owner_ty,
                                span,
                            }
                        }
                        VariantFieldsDef::Unit => {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0203",
                                    format!("unit variant `{type_name}::{member}` takes no arguments"),
                                    span,
                                )
                                .with_label(span, "remove the parentheses"),
                            );
                            self.error_expr(span)
                        }
                        VariantFieldsDef::Struct(_) => {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0203",
                                    format!("struct variant `{type_name}::{member}` must be constructed with `{{ ... }}`"),
                                    span,
                                )
                                .with_label(span, "struct variant cannot be called like a tuple"),
                            );
                            self.error_expr(span)
                        }
                    };
                }
            }
        }

        let joined = join_path(path);
        self.diagnostics.push(
            Diagnostic::error("E0200", format!("cannot find function `{joined}`"), callee.span)
                .with_label(callee.span, "not found in scope"),
        );
        self.error_expr(span)
    }

    fn check_builtin_call(
        &mut self,
        ctx: &mut FnContext,
        builtin: BuiltinKind,
        args: &[Expr],
        span: Span,
    ) -> HirExpr {
        if args.len() != 1 {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0203",
                    format!("built-in expects 1 argument, found {}", args.len()),
                    span,
                )
                .with_label(span, "expected exactly 1 argument"),
            );
            return self.error_expr(span);
        }

        match builtin {
            BuiltinKind::Assert => {
                let cond = self.check_expr(ctx, &args[0], Some(self.types.bool_ty));
                self.expect_type(self.types.bool_ty, cond.ty, cond.span, "`assert` argument");
                HirExpr {
                    kind: HirExprKind::BuiltinCall {
                        builtin,
                        args: vec![cond],
                    },
                    ty: self.types.void_ty,
                    span,
                }
            }
            BuiltinKind::Print | BuiltinKind::Println => {
                let arg = self.check_expr(ctx, &args[0], None);
                let printable = match self.types.get(arg.ty) {
                    Type::Primitive(p) => !matches!(p, PrimitiveKind::Void),
                    Type::Ref { inner, .. } => matches!(
                        self.types.get(*inner),
                        Type::Primitive(p) if !matches!(p, PrimitiveKind::Void)
                    ),
                    Type::Error => true,
                    _ => false,
                };
                if !printable {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0201",
                            format!(
                                "type `{}` cannot be printed directly",
                                self.types.display(arg.ty)
                            ),
                            arg.span,
                        )
                        .with_label(arg.span, "expected primitive type or reference to primitive"),
                    );
                }
                HirExpr {
                    kind: HirExprKind::BuiltinCall {
                        builtin,
                        args: vec![arg],
                    },
                    ty: self.types.void_ty,
                    span,
                }
            }
        }
    }

    fn check_function_call(
        &mut self,
        ctx: &mut FnContext,
        func_id: FunctionId,
        args: &[Expr],
        span: Span,
    ) -> HirExpr {
        let sig = self.types.functions[func_id.0].clone();
        if args.len() != sig.params.len() {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0203",
                    format!(
                        "function `{}` expects {} argument(s), found {}",
                        sig.name,
                        sig.params.len(),
                        args.len()
                    ),
                    span,
                )
                .with_label(span, "wrong number of arguments")
                .with_secondary_label(sig.span, "function defined here"),
            );
            return self.error_expr(span);
        }

        let mut hir_args = Vec::with_capacity(args.len());
        for (arg, param) in args.iter().zip(sig.params.iter()) {
            let a = self.check_expr(ctx, arg, Some(param.ty));
            self.expect_type(param.ty, a.ty, a.span, "function argument");
            hir_args.push(a);
        }

        HirExpr {
            kind: HirExprKind::Call {
                func: func_id,
                args: hir_args,
            },
            ty: sig.ret,
            span,
        }
    }

    fn check_method_call(
        &mut self,
        ctx: &mut FnContext,
        receiver: &Expr,
        method: &ast::Ident,
        args: &[Expr],
        span: Span,
    ) -> HirExpr {
        let recv_hir = self.check_expr(ctx, receiver, None);
        if self.types.is_error(recv_hir.ty) {
            return self.error_expr(span);
        }

        // Remove camada de referência para localizar o tipo dono do método
        let owner_ty = match *self.types.get(recv_hir.ty) {
            Type::Ref { inner, .. } => inner,
            _ => recv_hir.ty,
        };

        let Some(&func_id) = self.methods.get(&(owner_ty, method.name.clone())) else {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0200",
                    format!(
                        "no method named `{}` found for type `{}`",
                        method.name,
                        self.types.display(owner_ty)
                    ),
                    method.span,
                )
                .with_label(method.span, "method not found"),
            );
            return self.error_expr(span);
        };

        let sig = self.types.functions[func_id.0].clone();
        let Some(self_param) = sig.params.first().filter(|p| p.is_self) else {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0203",
                    format!(
                        "`{}` is an associated function, not a method with `self`",
                        method.name
                    ),
                    method.span,
                )
                .with_label(method.span, "call it using `Type::method(...)` syntax"),
            );
            return self.error_expr(span);
        };

        // Ajusta o receiver via auto-borrow / reborrow explícito na HIR (essencial para o Borrow Checker!)
        let adjusted_recv = match (self.types.get(self_param.ty).clone(), self.types.get(recv_hir.ty).clone()) {
            // Método espera `&self`
            (Type::Ref { mutable: false, .. }, Type::Ref { mutable: false, .. }) => recv_hir,
            (Type::Ref { mutable: false, .. }, Type::Ref { mutable: true, inner }) => {
                let deref_span = recv_hir.span;
                let deref = HirExpr {
                    kind: HirExprKind::Unary {
                        op: UnaryOp::Deref,
                        operand: Box::new(recv_hir),
                    },
                    ty: inner,
                    span: deref_span,
                };
                HirExpr {
                    kind: HirExprKind::Borrow {
                        mutable: false,
                        operand: Box::new(deref),
                    },
                    ty: self_param.ty,
                    span: deref_span,
                }
            }
            (Type::Ref { mutable: false, .. }, _) => {
                let rspan = recv_hir.span;
                HirExpr {
                    kind: HirExprKind::Borrow {
                        mutable: false,
                        operand: Box::new(recv_hir),
                    },
                    ty: self_param.ty,
                    span: rspan,
                }
            }
            // Método espera `&mut self`
            (Type::Ref { mutable: true, .. }, Type::Ref { mutable: true, .. }) => recv_hir,
            (Type::Ref { mutable: true, .. }, Type::Ref { mutable: false, .. }) => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0204",
                        format!(
                            "cannot call `&mut self` method `{}` on immutable reference `{}`",
                            method.name,
                            self.types.display(recv_hir.ty)
                        ),
                        span,
                    )
                    .with_label(recv_hir.span, "receiver is an immutable reference")
                    .with_secondary_label(self_param.span, "method requires `&mut self`"),
                );
                return self.error_expr(span);
            }
            (Type::Ref { mutable: true, .. }, _) => {
                let rspan = recv_hir.span;
                HirExpr {
                    kind: HirExprKind::Borrow {
                        mutable: true,
                        operand: Box::new(recv_hir),
                    },
                    ty: self_param.ty,
                    span: rspan,
                }
            }
            // Método espera `self` por valor (move)
            (_, Type::Ref { .. }) => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0204",
                        format!(
                            "cannot move out of borrowed receiver `{}` to call method `{}`",
                            self.types.display(recv_hir.ty),
                            method.name
                        ),
                        span,
                    )
                    .with_label(recv_hir.span, "cannot move out of a reference")
                    .with_secondary_label(self_param.span, "method takes `self` by value"),
                );
                return self.error_expr(span);
            }
            (_, _) => recv_hir,
        };

        let expected_args = &sig.params[1..];
        if args.len() != expected_args.len() {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0203",
                    format!(
                        "method `{}` expects {} argument(s), found {}",
                        method.name,
                        expected_args.len(),
                        args.len()
                    ),
                    span,
                )
                .with_label(span, "wrong number of arguments")
                .with_secondary_label(sig.span, "method defined here"),
            );
            return self.error_expr(span);
        }

        let mut hir_args = Vec::with_capacity(args.len() + 1);
        hir_args.push(adjusted_recv);
        for (arg, param) in args.iter().zip(expected_args.iter()) {
            let a = self.check_expr(ctx, arg, Some(param.ty));
            self.expect_type(param.ty, a.ty, a.span, "method argument");
            hir_args.push(a);
        }

        HirExpr {
            kind: HirExprKind::Call {
                func: func_id,
                args: hir_args,
            },
            ty: sig.ret,
            span,
        }
    }

    fn check_field_access(
        &mut self,
        ctx: &mut FnContext,
        object: &Expr,
        field: &ast::Ident,
        span: Span,
    ) -> HirExpr {
        let mut obj = self.check_expr(ctx, object, None);
        if self.types.is_error(obj.ty) {
            return self.error_expr(span);
        }

        // Auto-deref explícito na HIR (ex.: `self.value` onde `self: &mut Counter`)
        while let Type::Ref { inner, .. } = *self.types.get(obj.ty) {
            let ospan = obj.span;
            obj = HirExpr {
                kind: HirExprKind::Unary {
                    op: UnaryOp::Deref,
                    operand: Box::new(obj),
                },
                ty: inner,
                span: ospan,
            };
        }

        let Type::Struct(sid) = *self.types.get(obj.ty) else {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0201",
                    format!(
                        "cannot access field `{}` on non-struct type `{}`",
                        field.name,
                        self.types.display(obj.ty)
                    ),
                    field.span,
                )
                .with_label(obj.span, "not a struct"),
            );
            return self.error_expr(span);
        };

        let sdef = &self.types.structs[sid.0];
        let Some((field_idx, fdef)) = sdef.field_index(&field.name) else {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0200",
                    format!("no field `{}` on struct `{}`", field.name, sdef.name),
                    field.span,
                )
                .with_label(field.span, "unknown field"),
            );
            return self.error_expr(span);
        };

        let field_ty = fdef.ty;
        HirExpr {
            kind: HirExprKind::Field {
                object: Box::new(obj),
                field_idx,
            },
            ty: field_ty,
            span,
        }
    }

    fn check_struct_init(
        &mut self,
        ctx: &mut FnContext,
        path: &Path,
        fields: &[ast::FieldInit],
        span: Span,
    ) -> HirExpr {
        let ty = self.resolve_type_path(path, ctx.self_ty);
        if self.types.is_error(ty) {
            return self.error_expr(span);
        }

        let Type::Struct(sid) = *self.types.get(ty) else {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0201",
                    format!("`{}` is not a struct", self.types.display(ty)),
                    path.span,
                )
                .with_label(path.span, "expected a struct type"),
            );
            return self.error_expr(span);
        };

        let sdef = self.types.structs[sid.0].clone();
        let mut ordered: Vec<Option<HirExpr>> = vec![None; sdef.fields.len()];

        for init in fields {
            let Some((idx, fdef)) = sdef.field_index(&init.name.name) else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0200",
                        format!("unknown field `{}` on struct `{}`", init.name.name, sdef.name),
                        init.name.span,
                    )
                    .with_label(init.name.span, "no such field"),
                );
                continue;
            };
            if ordered[idx].is_some() {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0200",
                        format!("field `{}` specified more than once", init.name.name),
                        init.name.span,
                    )
                    .with_label(init.name.span, "duplicate field initializer"),
                );
                continue;
            }
            let val = self.check_expr(ctx, &init.value, Some(fdef.ty));
            self.expect_type(fdef.ty, val.ty, val.span, "struct field value");
            ordered[idx] = Some(val);
        }

        let mut missing = Vec::new();
        let mut final_fields = Vec::with_capacity(sdef.fields.len());
        for (idx, slot) in ordered.into_iter().enumerate() {
            match slot {
                Some(expr) => final_fields.push(expr),
                None => {
                    missing.push(sdef.fields[idx].name.clone());
                    final_fields.push(self.error_expr(span));
                }
            }
        }

        if !missing.is_empty() {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0203",
                    format!(
                        "missing field(s) in initializer of `{}`: {}",
                        sdef.name,
                        missing.join(", ")
                    ),
                    span,
                )
                .with_label(span, "incomplete struct initializer"),
            );
        }

        HirExpr {
            kind: HirExprKind::StructInit {
                struct_id: sid,
                fields: final_fields,
            },
            ty,
            span,
        }
    }

    fn check_if(
        &mut self,
        ctx: &mut FnContext,
        condition: &Expr,
        then_branch: &Block,
        else_branch: Option<&Expr>,
        span: Span,
        expected: Option<TypeId>,
    ) -> HirExpr {
        let cond = self.check_expr(ctx, condition, Some(self.types.bool_ty));
        self.expect_type(self.types.bool_ty, cond.ty, cond.span, "`if` condition");

        if let Some(else_expr) = else_branch {
            let then_hir = self.check_block(ctx, then_branch, expected);
            let else_hint = expected.or_else(|| {
                (!self.types.is_never(then_hir.ty) && !self.types.is_error(then_hir.ty))
                    .then_some(then_hir.ty)
            });
            let else_hir = self.check_expr(ctx, else_expr, else_hint);

            let ty = self.unify_branches(then_hir.ty, then_hir.span, else_hir.ty, else_hir.span);
            HirExpr {
                kind: HirExprKind::If {
                    condition: Box::new(cond),
                    then_branch: then_hir,
                    else_branch: Some(Box::new(else_hir)),
                },
                ty,
                span,
            }
        } else {
            let then_hir = self.check_block(ctx, then_branch, Some(self.types.void_ty));
            self.expect_type(
                self.types.void_ty,
                then_hir.ty,
                then_hir.span,
                "`if` without `else` branch",
            );
            HirExpr {
                kind: HirExprKind::If {
                    condition: Box::new(cond),
                    then_branch: then_hir,
                    else_branch: None,
                },
                ty: self.types.void_ty,
                span,
            }
        }
    }

    fn check_match(
        &mut self,
        ctx: &mut FnContext,
        scrutinee: &Expr,
        arms: &[ast::MatchArm],
        span: Span,
        expected: Option<TypeId>,
    ) -> HirExpr {
        let scr_hir = self.check_expr(ctx, scrutinee, None);
        let scr_ty = scr_hir.ty;

        let mut hir_arms = Vec::with_capacity(arms.len());
        let mut arm_ty: Option<TypeId> = expected;

        for arm in arms {
            ctx.push_scope();
            let pat_hir = self.check_pattern(ctx, &arm.pattern, scr_ty);
            let body_hir = self.check_expr(ctx, &arm.body, arm_ty);
            ctx.pop_scope();

            if let Some(prev) = arm_ty {
                let unified = self.unify_branches(prev, span, body_hir.ty, body_hir.span);
                arm_ty = Some(unified);
            } else if !self.types.is_never(body_hir.ty) {
                arm_ty = Some(body_hir.ty);
            }

            hir_arms.push(HirMatchArm {
                pattern: pat_hir,
                body: body_hir,
                span: arm.span,
            });
        }

        if !self.types.is_error(scr_ty) {
            self.check_match_exhaustiveness(scr_ty, &hir_arms, span);
        }

        let final_ty = arm_ty.unwrap_or(self.types.never_ty);
        HirExpr {
            kind: HirExprKind::Match {
                scrutinee: Box::new(scr_hir),
                arms: hir_arms,
            },
            ty: final_ty,
            span,
        }
    }

    fn check_pattern(&mut self, ctx: &mut FnContext, pat: &Pattern, expected_ty: TypeId) -> HirPattern {
        match &pat.kind {
            PatternKind::Wildcard => HirPattern {
                kind: HirPatternKind::Wildcard,
                ty: expected_ty,
                span: pat.span,
            },
            PatternKind::Literal(lit) => {
                let lit_expr = self.check_literal(lit, pat.span, Some(expected_ty));
                self.expect_type(expected_ty, lit_expr.ty, pat.span, "match pattern");
                HirPattern {
                    kind: HirPatternKind::Literal(lit.clone()),
                    ty: lit_expr.ty,
                    span: pat.span,
                }
            }
            PatternKind::NegativeInt(val) => {
                if !self.types.is_error(expected_ty) && !self.types.is_signed_int(expected_ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0201",
                            format!(
                                "negative integer pattern cannot match type `{}`",
                                self.types.display(expected_ty)
                            ),
                            pat.span,
                        )
                        .with_label(pat.span, "expected signed integer type"),
                    );
                }
                HirPattern {
                    kind: HirPatternKind::NegativeInt(*val),
                    ty: expected_ty,
                    span: pat.span,
                }
            }
            PatternKind::Path(path) => {
                // Caminho qualificado `Enum::Variant` (variante unitária)
                if path.segments.len() == 2 {
                    return self.check_enum_variant_pattern(ctx, path, &[], pat.span, expected_ty);
                }

                // Identificador simples: vincula variável local no escopo do braço
                let ident = &path.segments[0];
                let local = ctx.add_local(
                    ident.name.clone(),
                    expected_ty,
                    Mutability::Const,
                    ident.span,
                );
                HirPattern {
                    kind: HirPatternKind::Binding(local),
                    ty: expected_ty,
                    span: pat.span,
                }
            }
            PatternKind::TupleVariant { path, fields } => {
                self.check_enum_variant_pattern(ctx, path, fields, pat.span, expected_ty)
            }
        }
    }

    fn check_enum_variant_pattern(
        &mut self,
        ctx: &mut FnContext,
        path: &Path,
        subpats: &[Pattern],
        span: Span,
        expected_ty: TypeId,
    ) -> HirPattern {
        if path.segments.len() != 2 {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0200",
                    format!("expected `Enum::Variant` pattern, found `{}`", join_path(path)),
                    path.span,
                )
                .with_label(path.span, "invalid variant path"),
            );
            return HirPattern {
                kind: HirPatternKind::Wildcard,
                ty: self.types.error_ty,
                span,
            };
        }

        let enum_name = &path.segments[0].name;
        let variant_name = &path.segments[1].name;

        let Some(TypeDecl::Enum(eid)) = self.type_names.get(enum_name).copied() else {
            self.diagnostics.push(
                Diagnostic::error("E0200", format!("unknown enum `{enum_name}`"), path.span)
                    .with_label(path.span, "not an enum type"),
            );
            return HirPattern {
                kind: HirPatternKind::Wildcard,
                ty: self.types.error_ty,
                span,
            };
        };

        let enum_ty = self.types.intern(Type::Enum(eid));
        self.expect_type(expected_ty, enum_ty, span, "match pattern");

        let Some((vidx, vdef)) = self.types.enums[eid.0]
            .variant_index(variant_name)
            .map(|(i, v)| (i, v.clone()))
        else {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0200",
                    format!("no variant named `{variant_name}` in enum `{enum_name}`"),
                    path.span,
                )
                .with_label(path.span, "unknown variant"),
            );
            return HirPattern {
                kind: HirPatternKind::Wildcard,
                ty: enum_ty,
                span,
            };
        };

        let hir_fields = match vdef.fields {
            VariantFieldsDef::Unit => {
                if !subpats.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0203",
                            format!("unit variant `{enum_name}::{variant_name}` has no fields"),
                            span,
                        )
                        .with_label(span, "unexpected sub-patterns"),
                    );
                }
                Vec::new()
            }
            VariantFieldsDef::Tuple(field_tys) => {
                if subpats.len() != field_tys.len() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0203",
                            format!(
                                "variant `{enum_name}::{variant_name}` has {} field(s), pattern binds {}",
                                field_tys.len(),
                                subpats.len()
                            ),
                            span,
                        )
                        .with_label(span, "wrong number of pattern fields"),
                    );
                }
                subpats
                    .iter()
                    .zip(field_tys.iter())
                    .map(|(p, &ty)| self.check_pattern(ctx, p, ty))
                    .collect()
            }
            VariantFieldsDef::Struct(_) => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0203",
                        format!("struct variant patterns for `{enum_name}::{variant_name}` are not yet supported"),
                        span,
                    )
                    .with_label(span, "use a tuple variant or wildcard `_`"),
                );
                Vec::new()
            }
        };

        HirPattern {
            kind: HirPatternKind::EnumVariant {
                enum_id: eid,
                variant_idx: vidx,
                fields: hir_fields,
            },
            ty: enum_ty,
            span,
        }
    }

    fn check_match_exhaustiveness(&mut self, scr_ty: TypeId, arms: &[HirMatchArm], span: Span) {
        let has_catch_all = arms.iter().any(|arm| {
            matches!(
                arm.pattern.kind,
                HirPatternKind::Wildcard | HirPatternKind::Binding(_)
            )
        });
        if has_catch_all {
            return;
        }

        match self.types.get(scr_ty).clone() {
            Type::Enum(eid) => {
                let edef = &self.types.enums[eid.0];
                let covered: HashSet<usize> = arms
                    .iter()
                    .filter_map(|arm| match arm.pattern.kind {
                        HirPatternKind::EnumVariant {
                            enum_id,
                            variant_idx,
                            ..
                        } if enum_id == eid => Some(variant_idx),
                        _ => None,
                    })
                    .collect();

                let missing: Vec<String> = edef
                    .variants
                    .iter()
                    .enumerate()
                    .filter(|(idx, _)| !covered.contains(idx))
                    .map(|(_, v)| format!("{}::{}", edef.name, v.name))
                    .collect();

                if !missing.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0209",
                            format!(
                                "non-exhaustive `match`: missing variant(s): {}",
                                missing.join(", ")
                            ),
                            span,
                        )
                        .with_label(span, "not all variants are covered")
                        .with_help("add arms for the missing variants or a wildcard `_ => ...`"),
                    );
                }
            }
            Type::Primitive(PrimitiveKind::Bool) => {
                let mut has_true = false;
                let mut has_false = false;
                for arm in arms {
                    if let HirPatternKind::Literal(Literal::Bool(b)) = arm.pattern.kind {
                        if b {
                            has_true = true;
                        } else {
                            has_false = true;
                        }
                    }
                }
                if !has_true || !has_false {
                    let missing = if !has_true && !has_false {
                        "`true` and `false`"
                    } else if !has_true {
                        "`true`"
                    } else {
                        "`false`"
                    };
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0209",
                            format!("non-exhaustive `match` on `bool`: missing {missing}"),
                            span,
                        )
                        .with_label(span, "missing boolean case"),
                    );
                }
            }
            _ => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0209",
                        format!(
                            "non-exhaustive `match` on type `{}`",
                            self.types.display(scr_ty)
                        ),
                        span,
                    )
                    .with_label(span, "patterns do not cover all possible values")
                    .with_help("add a catch-all arm `_ => ...`"),
                );
            }
        }
    }

    // -------------------------------------------------------------------------
    // Helpers
    // -------------------------------------------------------------------------

    fn is_valid_cast(&self, from: TypeId, to: TypeId) -> bool {
        if from == to {
            return true;
        }
        (self.types.is_numeric(from) || from == self.types.bool_ty || from == self.types.char_ty)
            && (self.types.is_numeric(to) || to == self.types.char_ty)
    }

    fn unify_branches(
        &mut self,
        a: TypeId,
        _a_span: Span,
        b: TypeId,
        b_span: Span,
    ) -> TypeId {
        if self.types.is_error(a) || self.types.is_error(b) {
            return self.types.error_ty;
        }
        if self.types.is_never(a) {
            return b;
        }
        if self.types.is_never(b) {
            return a;
        }
        if a == b {
            return a;
        }
        self.diagnostics.push(
            Diagnostic::error(
                "E0201",
                format!(
                    "incompatible branch types: expected `{}`, found `{}`",
                    self.types.display(a),
                    self.types.display(b)
                ),
                b_span,
            )
            .with_label(
                b_span,
                format!(
                    "expected `{}`, found `{}`",
                    self.types.display(a),
                    self.types.display(b)
                ),
            ),
        );
        self.types.error_ty
    }

    fn expect_type(&mut self, expected: TypeId, actual: TypeId, span: Span, context: &str) {
        if self.types.is_compatible(expected, actual) {
            return;
        }
        self.diagnostics.push(
            Diagnostic::error(
                "E0201",
                format!(
                    "mismatched types in {context}: expected `{}`, found `{}`",
                    self.types.display(expected),
                    self.types.display(actual)
                ),
                span,
            )
            .with_label(
                span,
                format!(
                    "expected `{}`, found `{}`",
                    self.types.display(expected),
                    self.types.display(actual)
                ),
            ),
        );
    }

    fn error_expr(&self, span: Span) -> HirExpr {
        HirExpr {
            kind: HirExprKind::Error,
            ty: self.types.error_ty,
            span,
        }
    }
}

fn is_assignable_place(kind: &HirExprKind) -> bool {
    matches!(
        kind,
        HirExprKind::Local(_)
            | HirExprKind::Field { .. }
            | HirExprKind::Unary {
                op: UnaryOp::Deref,
                ..
            }
    )
}

fn join_path(path: &Path) -> String {
    path.segments
        .iter()
        .map(|s| s.name.as_str())
        .collect::<Vec<_>>()
        .join("::")
}
