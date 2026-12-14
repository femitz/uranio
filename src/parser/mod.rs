use crate::ast::*;
use crate::diagnostics::Diagnostic;
use crate::lexer::token::{Token, TokenKind};

pub struct ParseOutput {
    pub program: Program,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn parse(tokens: Vec<Token>) -> ParseOutput {
    let mut parser = Parser::new(tokens);
    let program = parser.parse_program();
    ParseOutput {
        program,
        diagnostics: parser.diagnostics,
    }
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    diagnostics: Vec<Diagnostic>,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            pos: 0,
            diagnostics: Vec::new(),
        }
    }

    fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().expect("tokens always end with Eof"))
    }

    fn peek_kind(&self) -> &TokenKind {
        &self.peek().kind
    }

    fn peek_next_kind(&self) -> &TokenKind {
        self.tokens
            .get(self.pos + 1)
            .map(|t| &t.kind)
            .unwrap_or(&TokenKind::Eof)
    }

    fn is_eof(&self) -> bool {
        matches!(self.peek_kind(), TokenKind::Eof)
    }

    fn bump(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn at(&self, expected: &TokenKind) -> bool {
        self.peek_kind() == expected
    }

    fn eat(&mut self, expected: &TokenKind) -> Option<Token> {
        if self.at(expected) {
            Some(self.bump())
        } else {
            None
        }
    }

    fn expect(&mut self, expected: &TokenKind) -> Result<Token, ()> {
        if self.at(expected) {
            Ok(self.bump())
        } else {
            let found = self.peek().clone();
            self.diagnostics.push(
                Diagnostic::error(
                    "E0100",
                    format!("expected {expected}, found {}", found.kind),
                    found.span,
                )
                .with_label(found.span, format!("expected {expected} here")),
            );
            Err(())
        }
    }

    fn expect_ident(&mut self) -> Result<Ident, ()> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Ident(name) => {
                self.bump();
                Ok(Ident {
                    name,
                    span: tok.span,
                })
            }
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0100",
                        format!("expected identifier, found {other}"),
                        tok.span,
                    )
                    .with_label(tok.span, "expected an identifier here"),
                );
                Err(())
            }
        }
    }

    fn expect_path_segment(&mut self) -> Result<Ident, ()> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Ident(name) => {
                self.bump();
                Ok(Ident {
                    name,
                    span: tok.span,
                })
            }
            TokenKind::KwSelfUpper => {
                self.bump();
                Ok(Ident {
                    name: "Self".to_string(),
                    span: tok.span,
                })
            }
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0100",
                        format!("expected path identifier, found {other}"),
                        tok.span,
                    )
                    .with_label(tok.span, "expected identifier here"),
                );
                Err(())
            }
        }
    }

    fn parse_path(&mut self) -> Result<Path, ()> {
        let first = self.expect_path_segment()?;
        let start = first.span;
        let mut end = start;
        let mut segments = vec![first];

        while self.eat(&TokenKind::ColonColon).is_some() {
            let seg = self.expect_path_segment()?;
            end = seg.span;
            segments.push(seg);
        }

        Ok(Path {
            segments,
            span: start.merge(end),
        })
    }

    fn parse_program(&mut self) -> Program {
        let mut items = Vec::new();
        while !self.is_eof() {
            match self.parse_item() {
                Ok(item) => items.push(item),
                Err(()) => self.synchronize_item(),
            }
        }
        Program { items }
    }

    fn is_item_start(&self) -> bool {
        matches!(
            self.peek_kind(),
            TokenKind::KwPub
                | TokenKind::KwFun
                | TokenKind::KwStruct
                | TokenKind::KwEnum
                | TokenKind::KwImpl
                | TokenKind::KwImport
                | TokenKind::KwMod
        )
    }

    fn parse_item(&mut self) -> Result<Item, ()> {
        let start_span = self.peek().span;
        let vis = if self.eat(&TokenKind::KwPub).is_some() {
            Visibility::Public
        } else {
            Visibility::Private
        };

        let kind = match self.peek_kind() {
            TokenKind::KwFun => ItemKind::Function(self.parse_function()?),
            TokenKind::KwStruct => ItemKind::Struct(self.parse_struct()?),
            TokenKind::KwEnum => ItemKind::Enum(self.parse_enum()?),
            TokenKind::KwImpl => ItemKind::Impl(self.parse_impl()?),
            TokenKind::KwConst => ItemKind::Const(self.parse_const_item()?),
            TokenKind::KwImport => {
                self.bump();
                let path = self.parse_path()?;
                self.expect(&TokenKind::Semicolon)?;
                ItemKind::Import(path)
            }
            TokenKind::KwMod => {
                self.bump();
                let name = self.expect_ident()?;
                if self.eat(&TokenKind::Semicolon).is_some() {
                    ItemKind::Mod { name, items: None }
                } else {
                    self.expect(&TokenKind::LBrace)?;
                    let mut inner = Vec::new();
                    while !self.at(&TokenKind::RBrace) && !self.is_eof() {
                        match self.parse_item() {
                            Ok(item) => inner.push(item),
                            Err(()) => self.synchronize_item(),
                        }
                    }
                    self.expect(&TokenKind::RBrace)?;
                    ItemKind::Mod {
                        name,
                        items: Some(inner),
                    }
                }
            }
            other => {
                let found = self.peek().clone();
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0100",
                        format!("expected item (`fun`, `struct`, `enum`, `impl`, `const`, `import`, `mod`), found {other}"),
                        found.span,
                    )
                    .with_label(found.span, "unexpected token at item position"),
                );
                return Err(());
            }
        };

        let end_span = self.tokens[self.pos.saturating_sub(1)].span;
        Ok(Item {
            vis,
            kind,
            span: start_span.merge(end_span),
        })
    }

    fn parse_const_item(&mut self) -> Result<ConstItem, ()> {
        let start = self.expect(&TokenKind::KwConst)?.span;
        let name = self.expect_ident()?;
        self.expect(&TokenKind::Colon)?;
        let ty = self.parse_type()?;
        self.expect(&TokenKind::Eq)?;
        let value = self.parse_expr(true)?;
        let semi = self.expect(&TokenKind::Semicolon)?.span;
        Ok(ConstItem {
            name,
            ty,
            value,
            span: start.merge(semi),
        })
    }

    fn parse_function(&mut self) -> Result<FunctionDecl, ()> {
        let start = self.expect(&TokenKind::KwFun)?.span;
        let name = self.expect_ident()?;
        self.expect(&TokenKind::LParen)?;

        let mut params = Vec::new();
        while !self.at(&TokenKind::RParen) && !self.is_eof() {
            params.push(self.parse_param()?);
            if self.eat(&TokenKind::Comma).is_none() {
                break;
            }
        }
        self.expect(&TokenKind::RParen)?;

        let return_type = if self.eat(&TokenKind::Colon).is_some() {
            Some(self.parse_type()?)
        } else {
            None
        };

        let body = self.parse_block()?;
        let span = start.merge(body.span);
        Ok(FunctionDecl {
            name,
            params,
            return_type,
            body,
            span,
        })
    }

    fn parse_param(&mut self) -> Result<Param, ()> {
        let start = self.peek().span;
        // `&self` ou `&mut self`
        if self.at(&TokenKind::Amp) {
            self.bump();
            let mutable = self.eat(&TokenKind::KwMut).is_some();
            let self_tok = self.expect(&TokenKind::KwSelfLower)?;
            return Ok(Param::SelfParam {
                by_ref: true,
                mutable,
                span: start.merge(self_tok.span),
            });
        }
        // `self` por valor (move)
        if self.eat(&TokenKind::KwSelfLower).is_some() {
            return Ok(Param::SelfParam {
                by_ref: false,
                mutable: false,
                span: start,
            });
        }

        let name = self.expect_ident()?;
        self.expect(&TokenKind::Colon)?;
        let ty = self.parse_type()?;
        let span = name.span.merge(ty.span);
        Ok(Param::Typed { name, ty, span })
    }

    fn parse_struct(&mut self) -> Result<StructDecl, ()> {
        let start = self.expect(&TokenKind::KwStruct)?.span;
        let name = self.expect_ident()?;
        self.expect(&TokenKind::LBrace)?;
        let fields = self.parse_struct_fields()?;
        let end = self.expect(&TokenKind::RBrace)?.span;
        Ok(StructDecl {
            name,
            fields,
            span: start.merge(end),
        })
    }

    fn parse_struct_fields(&mut self) -> Result<Vec<StructField>, ()> {
        let mut fields = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.is_eof() {
            let start = self.peek().span;
            let vis = if self.eat(&TokenKind::KwPub).is_some() {
                Visibility::Public
            } else {
                Visibility::Private
            };
            let name = self.expect_ident()?;
            self.expect(&TokenKind::Colon)?;
            let ty = self.parse_type()?;
            let span = start.merge(ty.span);
            fields.push(StructField {
                vis,
                name,
                ty,
                span,
            });
            if self.eat(&TokenKind::Comma).is_none() {
                break;
            }
        }
        Ok(fields)
    }

    fn parse_enum(&mut self) -> Result<EnumDecl, ()> {
        let start = self.expect(&TokenKind::KwEnum)?.span;
        let name = self.expect_ident()?;
        self.expect(&TokenKind::LBrace)?;

        let mut variants = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.is_eof() {
            let vname = self.expect_ident()?;
            let mut end = vname.span;
            let payload = if self.eat(&TokenKind::LParen).is_some() {
                let mut types = Vec::new();
                while !self.at(&TokenKind::RParen) && !self.is_eof() {
                    types.push(self.parse_type()?);
                    if self.eat(&TokenKind::Comma).is_none() {
                        break;
                    }
                }
                end = self.expect(&TokenKind::RParen)?.span;
                VariantPayload::Tuple(types)
            } else if self.eat(&TokenKind::LBrace).is_some() {
                let fields = self.parse_struct_fields()?;
                end = self.expect(&TokenKind::RBrace)?.span;
                VariantPayload::Struct(fields)
            } else {
                VariantPayload::Unit
            };

            let span = vname.span.merge(end);
            variants.push(EnumVariant {
                name: vname,
                payload,
                span,
            });
            if self.eat(&TokenKind::Comma).is_none() {
                break;
            }
        }

        let end = self.expect(&TokenKind::RBrace)?.span;
        Ok(EnumDecl {
            name,
            variants,
            span: start.merge(end),
        })
    }

    fn parse_impl(&mut self) -> Result<ImplBlock, ()> {
        let start = self.expect(&TokenKind::KwImpl)?.span;
        let target = self.parse_path()?;
        self.expect(&TokenKind::LBrace)?;

        let mut methods = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.is_eof() {
            let _vis = self.eat(&TokenKind::KwPub);
            match self.parse_function() {
                Ok(func) => methods.push(func),
                Err(()) => self.synchronize_item(),
            }
        }
        let end = self.expect(&TokenKind::RBrace)?.span;
        Ok(ImplBlock {
            target,
            methods,
            span: start.merge(end),
        })
    }

    fn parse_type(&mut self) -> Result<TypeExpr, ()> {
        let start = self.peek().span;
        if self.eat(&TokenKind::Amp).is_some() {
            let mutable = self.eat(&TokenKind::KwMut).is_some();
            let inner = self.parse_type()?;
            let span = start.merge(inner.span);
            return Ok(TypeExpr {
                kind: TypeKind::Ref {
                    mutable,
                    inner: Box::new(inner),
                },
                span,
            });
        }

        if let TokenKind::PrimType(prim) = *self.peek_kind() {
            let tok = self.bump();
            return Ok(TypeExpr {
                kind: TypeKind::Primitive(prim),
                span: tok.span,
            });
        }

        let path = self.parse_path()?;
        let span = path.span;
        Ok(TypeExpr {
            kind: TypeKind::Path(path),
            span,
        })
    }

    fn parse_block(&mut self) -> Result<Block, ()> {
        let start = self.expect(&TokenKind::LBrace)?.span;
        let mut stmts = Vec::new();
        let mut tail_expr = None;

        while !self.at(&TokenKind::RBrace) && !self.is_eof() {
            if matches!(self.peek_kind(), TokenKind::KwConst | TokenKind::KwLet) {
                match self.parse_var_stmt() {
                    Ok(stmt) => stmts.push(stmt),
                    Err(()) => self.synchronize_stmt(),
                }
                continue;
            }

            if self.is_item_start() {
                match self.parse_item() {
                    Ok(item) => {
                        let span = item.span;
                        stmts.push(Stmt {
                            kind: StmtKind::Item(Box::new(item)),
                            span,
                        });
                    }
                    Err(()) => self.synchronize_stmt(),
                }
                continue;
            }

            let expr_res = if self.starts_block_expr() {
                self.parse_block_stmt_expr()
            } else {
                self.parse_expr(true)
            };

            match expr_res {
                Ok(expr) => {
                    if self.eat(&TokenKind::Semicolon).is_some() {
                        let span = expr.span;
                        stmts.push(Stmt {
                            kind: StmtKind::Expr(expr),
                            span,
                        });
                    } else if self.at(&TokenKind::RBrace) {
                        tail_expr = Some(Box::new(expr));
                        break;
                    } else if expr.kind.is_block_like() {
                        let span = expr.span;
                        stmts.push(Stmt {
                            kind: StmtKind::Expr(expr),
                            span,
                        });
                    } else {
                        let found = self.peek().clone();
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0101",
                                format!("expected `;` after expression, found {}", found.kind),
                                found.span,
                            )
                            .with_label(found.span, "expected `;` here")
                            .with_help(
                                "statements in Uranio end with `;`; omit `;` only on the final return expression of a block",
                            ),
                        );
                        self.synchronize_stmt();
                    }
                }
                Err(()) => self.synchronize_stmt(),
            }
        }

        let end = self.expect(&TokenKind::RBrace)?.span;
        Ok(Block {
            stmts,
            tail_expr,
            span: start.merge(end),
        })
    }

    fn starts_block_expr(&self) -> bool {
        matches!(
            self.peek_kind(),
            TokenKind::KwIf
                | TokenKind::KwWhile
                | TokenKind::KwLoop
                | TokenKind::KwFor
                | TokenKind::KwMatch
                | TokenKind::LBrace
        )
    }

    /// Expressão iniciada por bloco no nível de statement (`if`, `while`, `loop`, `for`, `match`, `{}`).
    /// Assim como no `rustc`, não consome tokens ambíguos da linha seguinte (`(`, `*`, `-`, `&`)
    /// como operadores postfix/infix da expressão de bloco.
    fn parse_block_stmt_expr(&mut self) -> Result<Expr, ()> {
        let mut expr = self.parse_prefix_expr(true)?;
        while self.at(&TokenKind::Dot) {
            self.bump();
            let field = self.expect_ident()?;
            if self.eat(&TokenKind::LParen).is_some() {
                let mut args = Vec::new();
                while !self.at(&TokenKind::RParen) && !self.is_eof() {
                    args.push(self.parse_expr(true)?);
                    if self.eat(&TokenKind::Comma).is_none() {
                        break;
                    }
                }
                let end = self.expect(&TokenKind::RParen)?.span;
                let span = expr.span.merge(end);
                expr = Expr {
                    kind: ExprKind::MethodCall {
                        receiver: Box::new(expr),
                        method: field,
                        args,
                    },
                    span,
                };
            } else {
                let span = expr.span.merge(field.span);
                expr = Expr {
                    kind: ExprKind::FieldAccess {
                        object: Box::new(expr),
                        field,
                    },
                    span,
                };
            }
        }
        Ok(expr)
    }

    fn parse_var_stmt(&mut self) -> Result<Stmt, ()> {
        let kw = self.bump();
        let mutability = match kw.kind {
            TokenKind::KwConst => Mutability::Const,
            TokenKind::KwLet => Mutability::Let,
            _ => unreachable!(),
        };
        let name = self.expect_ident()?;
        let ty = if self.eat(&TokenKind::Colon).is_some() {
            Some(self.parse_type()?)
        } else {
            None
        };
        self.expect(&TokenKind::Eq)?;
        let init = self.parse_expr(true)?;
        let semi = self.expect(&TokenKind::Semicolon)?.span;
        Ok(Stmt {
            kind: StmtKind::VarDecl {
                mutability,
                name,
                ty,
                init,
            },
            span: kw.span.merge(semi),
        })
    }

    fn parse_expr(&mut self, allow_struct_lit: bool) -> Result<Expr, ()> {
        self.parse_expr_bp(0, allow_struct_lit)
    }

    /// Pratt Parser para expressões com precedência completa.
    fn parse_expr_bp(&mut self, min_bp: u8, allow_struct_lit: bool) -> Result<Expr, ()> {
        let mut lhs = self.parse_prefix_expr(allow_struct_lit)?;

        loop {
            // Operadores postfix: chamada `()`, acesso a campo/método `.`, índice `[]`
            match self.peek_kind() {
                TokenKind::LParen => {
                    self.bump();
                    let mut args = Vec::new();
                    while !self.at(&TokenKind::RParen) && !self.is_eof() {
                        args.push(self.parse_expr(true)?);
                        if self.eat(&TokenKind::Comma).is_none() {
                            break;
                        }
                    }
                    let end = self.expect(&TokenKind::RParen)?.span;
                    let span = lhs.span.merge(end);
                    lhs = Expr {
                        kind: ExprKind::Call {
                            callee: Box::new(lhs),
                            args,
                        },
                        span,
                    };
                    continue;
                }
                TokenKind::Dot => {
                    self.bump();
                    let field = self.expect_ident()?;
                    if self.eat(&TokenKind::LParen).is_some() {
                        let mut args = Vec::new();
                        while !self.at(&TokenKind::RParen) && !self.is_eof() {
                            args.push(self.parse_expr(true)?);
                            if self.eat(&TokenKind::Comma).is_none() {
                                break;
                            }
                        }
                        let end = self.expect(&TokenKind::RParen)?.span;
                        let span = lhs.span.merge(end);
                        lhs = Expr {
                            kind: ExprKind::MethodCall {
                                receiver: Box::new(lhs),
                                method: field,
                                args,
                            },
                            span,
                        };
                    } else {
                        let span = lhs.span.merge(field.span);
                        lhs = Expr {
                            kind: ExprKind::FieldAccess {
                                object: Box::new(lhs),
                                field,
                            },
                            span,
                        };
                    }
                    continue;
                }
                TokenKind::LBracket => {
                    self.bump();
                    let index = self.parse_expr(true)?;
                    let end = self.expect(&TokenKind::RBracket)?.span;
                    let span = lhs.span.merge(end);
                    lhs = Expr {
                        kind: ExprKind::Index {
                            object: Box::new(lhs),
                            index: Box::new(index),
                        },
                        span,
                    };
                    continue;
                }
                _ => {}
            }

            // Cast `expr as Type` (binding power 25)
            if matches!(self.peek_kind(), TokenKind::KwAs) {
                let l_bp = 25;
                if l_bp < min_bp {
                    break;
                }
                self.bump();
                let ty = self.parse_type()?;
                let span = lhs.span.merge(ty.span);
                lhs = Expr {
                    kind: ExprKind::Cast {
                        expr: Box::new(lhs),
                        ty,
                    },
                    span,
                };
                continue;
            }

            // Atribuição (associatividade à direita, bp = 2, 1)
            if let Some(assign_op) = peek_assign_op(self.peek_kind()) {
                let (l_bp, r_bp) = (2, 1);
                if l_bp < min_bp {
                    break;
                }
                self.bump();
                let rhs = self.parse_expr_bp(r_bp, allow_struct_lit)?;
                let span = lhs.span.merge(rhs.span);
                lhs = Expr {
                    kind: ExprKind::Assign {
                        op: assign_op,
                        target: Box::new(lhs),
                        value: Box::new(rhs),
                    },
                    span,
                };
                continue;
            }

            // Intervalo `..` e `..=` (bp = 4, 5)
            if matches!(self.peek_kind(), TokenKind::DotDot | TokenKind::DotDotEq) {
                let (l_bp, r_bp) = (4, 5);
                if l_bp < min_bp {
                    break;
                }
                let inclusive = matches!(self.bump().kind, TokenKind::DotDotEq);
                let rhs = self.parse_expr_bp(r_bp, allow_struct_lit)?;
                let span = lhs.span.merge(rhs.span);
                lhs = Expr {
                    kind: ExprKind::Range {
                        start: Box::new(lhs),
                        end: Box::new(rhs),
                        inclusive,
                    },
                    span,
                };
                continue;
            }

            // Operadores binários normais
            if let Some((bin_op, l_bp, r_bp)) = peek_binary_op(self.peek_kind()) {
                if l_bp < min_bp {
                    break;
                }
                self.bump();
                let rhs = self.parse_expr_bp(r_bp, allow_struct_lit)?;
                let span = lhs.span.merge(rhs.span);
                lhs = Expr {
                    kind: ExprKind::Binary {
                        op: bin_op,
                        left: Box::new(lhs),
                        right: Box::new(rhs),
                    },
                    span,
                };
                continue;
            }

            break;
        }

        Ok(lhs)
    }

    fn parse_prefix_expr(&mut self, allow_struct_lit: bool) -> Result<Expr, ()> {
        let start = self.peek().span;
        match self.peek_kind().clone() {
            // Unários
            TokenKind::Minus => {
                self.bump();
                let operand = self.parse_expr_bp(27, allow_struct_lit)?;
                let span = start.merge(operand.span);
                Ok(Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Neg,
                        operand: Box::new(operand),
                    },
                    span,
                })
            }
            TokenKind::Bang => {
                self.bump();
                let operand = self.parse_expr_bp(27, allow_struct_lit)?;
                let span = start.merge(operand.span);
                Ok(Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Not,
                        operand: Box::new(operand),
                    },
                    span,
                })
            }
            TokenKind::Star => {
                self.bump();
                let operand = self.parse_expr_bp(27, allow_struct_lit)?;
                let span = start.merge(operand.span);
                Ok(Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Deref,
                        operand: Box::new(operand),
                    },
                    span,
                })
            }
            TokenKind::Amp => {
                self.bump();
                let mutable = self.eat(&TokenKind::KwMut).is_some();
                let operand = self.parse_expr_bp(27, allow_struct_lit)?;
                let span = start.merge(operand.span);
                Ok(Expr {
                    kind: ExprKind::Borrow {
                        mutable,
                        operand: Box::new(operand),
                    },
                    span,
                })
            }

            // Controle de fluxo
            TokenKind::KwIf => self.parse_if_expr(),
            TokenKind::KwWhile => self.parse_while_expr(),
            TokenKind::KwLoop => {
                self.bump();
                let body = self.parse_block()?;
                let span = start.merge(body.span);
                Ok(Expr {
                    kind: ExprKind::Loop { body },
                    span,
                })
            }
            TokenKind::KwFor => {
                self.bump();
                let binding = self.expect_ident()?;
                self.expect(&TokenKind::KwIn)?;
                let iterable = self.parse_expr(false)?;
                let body = self.parse_block()?;
                let span = start.merge(body.span);
                Ok(Expr {
                    kind: ExprKind::For {
                        binding,
                        iterable: Box::new(iterable),
                        body,
                    },
                    span,
                })
            }
            TokenKind::KwMatch => self.parse_match_expr(),
            TokenKind::KwReturn => {
                self.bump();
                if matches!(
                    self.peek_kind(),
                    TokenKind::Semicolon | TokenKind::RBrace | TokenKind::Comma
                ) {
                    Ok(Expr {
                        kind: ExprKind::Return(None),
                        span: start,
                    })
                } else {
                    let val = self.parse_expr(allow_struct_lit)?;
                    let span = start.merge(val.span);
                    Ok(Expr {
                        kind: ExprKind::Return(Some(Box::new(val))),
                        span,
                    })
                }
            }
            TokenKind::KwBreak => {
                self.bump();
                if matches!(
                    self.peek_kind(),
                    TokenKind::Semicolon | TokenKind::RBrace | TokenKind::Comma
                ) {
                    Ok(Expr {
                        kind: ExprKind::Break(None),
                        span: start,
                    })
                } else {
                    let val = self.parse_expr(allow_struct_lit)?;
                    let span = start.merge(val.span);
                    Ok(Expr {
                        kind: ExprKind::Break(Some(Box::new(val))),
                        span,
                    })
                }
            }
            TokenKind::KwContinue => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Continue,
                    span: start,
                })
            }

            // Bloco como expressão
            TokenKind::LBrace => {
                let block = self.parse_block()?;
                let span = block.span;
                Ok(Expr {
                    kind: ExprKind::Block(block),
                    span,
                })
            }

            // Parênteses
            TokenKind::LParen => {
                self.bump();
                let expr = self.parse_expr(true)?;
                let end = self.expect(&TokenKind::RParen)?.span;
                Ok(Expr {
                    kind: expr.kind,
                    span: start.merge(end),
                })
            }

            // Literais
            TokenKind::IntLit { value, suffix } => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Literal(Literal::Int { value, suffix }),
                    span: start,
                })
            }
            TokenKind::FloatLit { value, suffix } => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Literal(Literal::Float { value, suffix }),
                    span: start,
                })
            }
            TokenKind::CharLit(c) => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Literal(Literal::Char(c)),
                    span: start,
                })
            }
            TokenKind::StringLit(s) => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Literal(Literal::String(s)),
                    span: start,
                })
            }
            TokenKind::KwTrue => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Literal(Literal::Bool(true)),
                    span: start,
                })
            }
            TokenKind::KwFalse => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Literal(Literal::Bool(false)),
                    span: start,
                })
            }
            TokenKind::KwSelfLower => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::SelfValue,
                    span: start,
                })
            }

            // Caminhos e inicializadores de struct (`Counter { value: 10 }`)
            TokenKind::Ident(_) | TokenKind::KwSelfUpper => {
                let path = self.parse_path()?;
                if allow_struct_lit && self.at(&TokenKind::LBrace) {
                    self.parse_struct_init(path)
                } else {
                    let span = path.span;
                    Ok(Expr {
                        kind: ExprKind::Path(path),
                        span,
                    })
                }
            }

            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0100",
                        format!("expected expression, found {other}"),
                        start,
                    )
                    .with_label(start, "expected an expression here"),
                );
                Err(())
            }
        }
    }

    fn parse_struct_init(&mut self, path: Path) -> Result<Expr, ()> {
        let start = path.span;
        self.expect(&TokenKind::LBrace)?;
        let mut fields = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.is_eof() {
            let name = self.expect_ident()?;
            let (value, span) = if self.eat(&TokenKind::Colon).is_some() {
                let val = self.parse_expr(true)?;
                let span = name.span.merge(val.span);
                (val, span)
            } else {
                // Shorthand: `Counter { value }`
                let span = name.span;
                let val = Expr {
                    kind: ExprKind::Path(Path {
                        segments: vec![name.clone()],
                        span,
                    }),
                    span,
                };
                (val, span)
            };
            fields.push(FieldInit { name, value, span });
            if self.eat(&TokenKind::Comma).is_none() {
                break;
            }
        }
        let end = self.expect(&TokenKind::RBrace)?.span;
        Ok(Expr {
            kind: ExprKind::StructInit { path, fields },
            span: start.merge(end),
        })
    }

    fn parse_if_expr(&mut self) -> Result<Expr, ()> {
        let start = self.expect(&TokenKind::KwIf)?.span;
        let condition = self.parse_expr(false)?;
        let then_branch = self.parse_block()?;
        let mut end = then_branch.span;

        let else_branch = if self.eat(&TokenKind::KwElse).is_some() {
            let else_expr = if self.at(&TokenKind::KwIf) {
                self.parse_if_expr()?
            } else {
                let block = self.parse_block()?;
                let span = block.span;
                Expr {
                    kind: ExprKind::Block(block),
                    span,
                }
            };
            end = else_expr.span;
            Some(Box::new(else_expr))
        } else {
            None
        };

        Ok(Expr {
            kind: ExprKind::If {
                condition: Box::new(condition),
                then_branch,
                else_branch,
            },
            span: start.merge(end),
        })
    }

    fn parse_while_expr(&mut self) -> Result<Expr, ()> {
        let start = self.expect(&TokenKind::KwWhile)?.span;
        let condition = self.parse_expr(false)?;
        let body = self.parse_block()?;
        let span = start.merge(body.span);
        Ok(Expr {
            kind: ExprKind::While {
                condition: Box::new(condition),
                body,
            },
            span,
        })
    }

    fn parse_match_expr(&mut self) -> Result<Expr, ()> {
        let start = self.expect(&TokenKind::KwMatch)?.span;
        let scrutinee = self.parse_expr(false)?;
        self.expect(&TokenKind::LBrace)?;

        let mut arms = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.is_eof() {
            let pattern = self.parse_pattern()?;
            self.expect(&TokenKind::FatArrow)?;
            let body = self.parse_expr(true)?;
            let arm_span = pattern.span.merge(body.span);
            let is_block = body.kind.is_block_like();
            arms.push(MatchArm {
                pattern,
                body,
                span: arm_span,
            });

            if self.eat(&TokenKind::Comma).is_none() && !is_block && !self.at(&TokenKind::RBrace) {
                let found = self.peek().clone();
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0102",
                        format!("expected `,` after match arm, found {}", found.kind),
                        found.span,
                    )
                    .with_label(found.span, "expected `,` here"),
                );
                break;
            }
        }

        let end = self.expect(&TokenKind::RBrace)?.span;
        Ok(Expr {
            kind: ExprKind::Match {
                scrutinee: Box::new(scrutinee),
                arms,
            },
            span: start.merge(end),
        })
    }

    fn parse_pattern(&mut self) -> Result<Pattern, ()> {
        let start = self.peek().span;
        match self.peek_kind().clone() {
            TokenKind::Underscore => {
                self.bump();
                Ok(Pattern {
                    kind: PatternKind::Wildcard,
                    span: start,
                })
            }
            TokenKind::IntLit { value, suffix } => {
                self.bump();
                Ok(Pattern {
                    kind: PatternKind::Literal(Literal::Int { value, suffix }),
                    span: start,
                })
            }
            TokenKind::Minus if matches!(self.peek_next_kind(), TokenKind::IntLit { .. }) => {
                self.bump();
                let num = self.bump();
                let value = match num.kind {
                    TokenKind::IntLit { value, .. } => value,
                    _ => unreachable!(),
                };
                Ok(Pattern {
                    kind: PatternKind::NegativeInt(value),
                    span: start.merge(num.span),
                })
            }
            TokenKind::CharLit(c) => {
                self.bump();
                Ok(Pattern {
                    kind: PatternKind::Literal(Literal::Char(c)),
                    span: start,
                })
            }
            TokenKind::StringLit(s) => {
                self.bump();
                Ok(Pattern {
                    kind: PatternKind::Literal(Literal::String(s)),
                    span: start,
                })
            }
            TokenKind::KwTrue => {
                self.bump();
                Ok(Pattern {
                    kind: PatternKind::Literal(Literal::Bool(true)),
                    span: start,
                })
            }
            TokenKind::KwFalse => {
                self.bump();
                Ok(Pattern {
                    kind: PatternKind::Literal(Literal::Bool(false)),
                    span: start,
                })
            }
            TokenKind::Ident(_) | TokenKind::KwSelfUpper => {
                let path = self.parse_path()?;
                if self.eat(&TokenKind::LParen).is_some() {
                    let mut fields = Vec::new();
                    while !self.at(&TokenKind::RParen) && !self.is_eof() {
                        fields.push(self.parse_pattern()?);
                        if self.eat(&TokenKind::Comma).is_none() {
                            break;
                        }
                    }
                    let end = self.expect(&TokenKind::RParen)?.span;
                    let span = path.span.merge(end);
                    Ok(Pattern {
                        kind: PatternKind::TupleVariant { path, fields },
                        span,
                    })
                } else {
                    let span = path.span;
                    Ok(Pattern {
                        kind: PatternKind::Path(path),
                        span,
                    })
                }
            }
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0102",
                        format!("expected pattern in `match`, found {other}"),
                        start,
                    )
                    .with_label(start, "invalid pattern here"),
                );
                Err(())
            }
        }
    }

    fn synchronize_item(&mut self) {
        while !self.is_eof() {
            if self.is_item_start() || self.at(&TokenKind::KwConst) {
                return;
            }
            let tok = self.bump();
            if matches!(tok.kind, TokenKind::Semicolon | TokenKind::RBrace) {
                return;
            }
        }
    }

    fn synchronize_stmt(&mut self) {
        while !self.is_eof() {
            if matches!(
                self.peek_kind(),
                TokenKind::RBrace | TokenKind::KwConst | TokenKind::KwLet
            ) || self.is_item_start()
            {
                return;
            }
            if matches!(self.bump().kind, TokenKind::Semicolon) {
                return;
            }
        }
    }
}

fn peek_assign_op(kind: &TokenKind) -> Option<AssignOp> {
    match kind {
        TokenKind::Eq => Some(AssignOp::Assign),
        TokenKind::PlusEq => Some(AssignOp::AddAssign),
        TokenKind::MinusEq => Some(AssignOp::SubAssign),
        TokenKind::StarEq => Some(AssignOp::MulAssign),
        TokenKind::SlashEq => Some(AssignOp::DivAssign),
        TokenKind::PercentEq => Some(AssignOp::RemAssign),
        _ => None,
    }
}

fn peek_binary_op(kind: &TokenKind) -> Option<(BinaryOp, u8, u8)> {
    match kind {
        TokenKind::PipePipe => Some((BinaryOp::Or, 6, 7)),
        TokenKind::AmpAmp => Some((BinaryOp::And, 8, 9)),
        TokenKind::EqEq => Some((BinaryOp::Eq, 10, 11)),
        TokenKind::BangEq => Some((BinaryOp::Ne, 10, 11)),
        TokenKind::Lt => Some((BinaryOp::Lt, 12, 13)),
        TokenKind::LtEq => Some((BinaryOp::Le, 12, 13)),
        TokenKind::Gt => Some((BinaryOp::Gt, 12, 13)),
        TokenKind::GtEq => Some((BinaryOp::Ge, 12, 13)),
        TokenKind::Pipe => Some((BinaryOp::BitOr, 14, 15)),
        TokenKind::Caret => Some((BinaryOp::BitXor, 16, 17)),
        TokenKind::Amp => Some((BinaryOp::BitAnd, 18, 19)),
        TokenKind::Shl => Some((BinaryOp::Shl, 20, 21)),
        TokenKind::Shr => Some((BinaryOp::Shr, 20, 21)),
        TokenKind::Plus => Some((BinaryOp::Add, 22, 23)),
        TokenKind::Minus => Some((BinaryOp::Sub, 22, 23)),
        TokenKind::Star => Some((BinaryOp::Mul, 24, 25)),
        TokenKind::Slash => Some((BinaryOp::Div, 24, 25)),
        TokenKind::Percent => Some((BinaryOp::Rem, 24, 25)),
        _ => None,
    }
}
