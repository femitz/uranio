use std::collections::HashMap;

use crate::lexer::token::PrimitiveKind;
use crate::span::Span;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TypeId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StructId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EnumId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FunctionId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConstId(pub usize);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
    Primitive(PrimitiveKind),
    Struct(StructId),
    Enum(EnumId),
    Ref { mutable: bool, inner: TypeId },
    Range { elem: TypeId, inclusive: bool },
    /// Tipo divergente (`return`, `break`, `continue`). Unifica com qualquer tipo esperado.
    Never,
    /// Tipo sentinela emitido após erro de tipo para evitar erros em cascata.
    Error,
}

#[derive(Debug, Clone)]
pub struct FieldDef {
    pub name: String,
    pub ty: TypeId,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct StructDef {
    pub id: StructId,
    pub name: String,
    pub fields: Vec<FieldDef>,
    pub span: Span,
}

impl StructDef {
    pub fn field_index(&self, name: &str) -> Option<(usize, &FieldDef)> {
        self.fields
            .iter()
            .enumerate()
            .find(|(_, f)| f.name == name)
    }
}

#[derive(Debug, Clone)]
pub enum VariantFieldsDef {
    Unit,
    Tuple(Vec<TypeId>),
    Struct(Vec<FieldDef>),
}

#[derive(Debug, Clone)]
pub struct VariantDef {
    pub name: String,
    pub fields: VariantFieldsDef,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct EnumDef {
    pub id: EnumId,
    pub name: String,
    pub variants: Vec<VariantDef>,
    pub span: Span,
}

impl EnumDef {
    pub fn variant_index(&self, name: &str) -> Option<(usize, &VariantDef)> {
        self.variants
            .iter()
            .enumerate()
            .find(|(_, v)| v.name == name)
    }
}

#[derive(Debug, Clone)]
pub struct ParamSig {
    pub name: String,
    pub ty: TypeId,
    pub is_self: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FunctionSig {
    pub id: FunctionId,
    pub name: String,
    pub owner: Option<TypeId>,
    pub params: Vec<ParamSig>,
    pub ret: TypeId,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ConstDef {
    pub id: ConstId,
    pub name: String,
    pub ty: TypeId,
    pub span: Span,
}

/// Arena de tipos com interning de `TypeId` e definições globais de structs, enums e funções.
#[derive(Debug, Clone)]
pub struct TypeArena {
    types: Vec<Type>,
    intern: HashMap<Type, TypeId>,
    pub structs: Vec<StructDef>,
    pub enums: Vec<EnumDef>,
    pub functions: Vec<FunctionSig>,
    pub consts: Vec<ConstDef>,

    // Atalhos pré-internados para primitivos frequentes
    pub i8_ty: TypeId,
    pub i16_ty: TypeId,
    pub i32_ty: TypeId,
    pub i64_ty: TypeId,
    pub u8_ty: TypeId,
    pub u16_ty: TypeId,
    pub u32_ty: TypeId,
    pub u64_ty: TypeId,
    pub usize_ty: TypeId,
    pub f32_ty: TypeId,
    pub f64_ty: TypeId,
    pub bool_ty: TypeId,
    pub char_ty: TypeId,
    pub string_ty: TypeId,
    pub void_ty: TypeId,
    pub never_ty: TypeId,
    pub error_ty: TypeId,
}

impl Default for TypeArena {
    fn default() -> Self {
        Self::new()
    }
}

impl TypeArena {
    pub fn new() -> Self {
        let mut arena = Self {
            types: Vec::new(),
            intern: HashMap::new(),
            structs: Vec::new(),
            enums: Vec::new(),
            functions: Vec::new(),
            consts: Vec::new(),
            i8_ty: TypeId(0),
            i16_ty: TypeId(0),
            i32_ty: TypeId(0),
            i64_ty: TypeId(0),
            u8_ty: TypeId(0),
            u16_ty: TypeId(0),
            u32_ty: TypeId(0),
            u64_ty: TypeId(0),
            usize_ty: TypeId(0),
            f32_ty: TypeId(0),
            f64_ty: TypeId(0),
            bool_ty: TypeId(0),
            char_ty: TypeId(0),
            string_ty: TypeId(0),
            void_ty: TypeId(0),
            never_ty: TypeId(0),
            error_ty: TypeId(0),
        };

        arena.i8_ty = arena.intern(Type::Primitive(PrimitiveKind::I8));
        arena.i16_ty = arena.intern(Type::Primitive(PrimitiveKind::I16));
        arena.i32_ty = arena.intern(Type::Primitive(PrimitiveKind::I32));
        arena.i64_ty = arena.intern(Type::Primitive(PrimitiveKind::I64));
        arena.u8_ty = arena.intern(Type::Primitive(PrimitiveKind::U8));
        arena.u16_ty = arena.intern(Type::Primitive(PrimitiveKind::U16));
        arena.u32_ty = arena.intern(Type::Primitive(PrimitiveKind::U32));
        arena.u64_ty = arena.intern(Type::Primitive(PrimitiveKind::U64));
        arena.usize_ty = arena.intern(Type::Primitive(PrimitiveKind::Usize));
        arena.f32_ty = arena.intern(Type::Primitive(PrimitiveKind::F32));
        arena.f64_ty = arena.intern(Type::Primitive(PrimitiveKind::F64));
        arena.bool_ty = arena.intern(Type::Primitive(PrimitiveKind::Bool));
        arena.char_ty = arena.intern(Type::Primitive(PrimitiveKind::Char));
        arena.string_ty = arena.intern(Type::Primitive(PrimitiveKind::String));
        arena.void_ty = arena.intern(Type::Primitive(PrimitiveKind::Void));
        arena.never_ty = arena.intern(Type::Never);
        arena.error_ty = arena.intern(Type::Error);

        arena
    }

    pub fn intern(&mut self, ty: Type) -> TypeId {
        if let Some(&id) = self.intern.get(&ty) {
            return id;
        }
        let id = TypeId(self.types.len());
        self.types.push(ty.clone());
        self.intern.insert(ty, id);
        id
    }

    pub fn get(&self, id: TypeId) -> &Type {
        &self.types[id.0]
    }

    pub fn primitive(&self, kind: PrimitiveKind) -> TypeId {
        match kind {
            PrimitiveKind::I8 => self.i8_ty,
            PrimitiveKind::I16 => self.i16_ty,
            PrimitiveKind::I32 => self.i32_ty,
            PrimitiveKind::I64 => self.i64_ty,
            PrimitiveKind::U8 => self.u8_ty,
            PrimitiveKind::U16 => self.u16_ty,
            PrimitiveKind::U32 => self.u32_ty,
            PrimitiveKind::U64 => self.u64_ty,
            PrimitiveKind::Usize => self.usize_ty,
            PrimitiveKind::F32 => self.f32_ty,
            PrimitiveKind::F64 => self.f64_ty,
            PrimitiveKind::Bool => self.bool_ty,
            PrimitiveKind::Char => self.char_ty,
            PrimitiveKind::String => self.string_ty,
            PrimitiveKind::Void => self.void_ty,
        }
    }

    pub fn make_ref(&mut self, mutable: bool, inner: TypeId) -> TypeId {
        self.intern(Type::Ref { mutable, inner })
    }

    pub fn make_range(&mut self, elem: TypeId, inclusive: bool) -> TypeId {
        self.intern(Type::Range { elem, inclusive })
    }

    /// Conforme spec v0.1 §4.3: primitivos escalares e `&T` são `Copy`.
    /// `string`, `&mut T`, `struct` e `enum` seguem semântica de `Move`.
    pub fn is_copy(&self, id: TypeId) -> bool {
        match self.get(id) {
            Type::Primitive(p) => !matches!(p, PrimitiveKind::String),
            Type::Ref { mutable: false, .. } => true,
            Type::Ref { mutable: true, .. } => false,
            Type::Struct(_) | Type::Enum(_) => false,
            Type::Range { elem, .. } => self.is_copy(*elem),
            Type::Never | Type::Error => true,
        }
    }

    pub fn is_int(&self, id: TypeId) -> bool {
        matches!(
            self.get(id),
            Type::Primitive(
                PrimitiveKind::I8
                    | PrimitiveKind::I16
                    | PrimitiveKind::I32
                    | PrimitiveKind::I64
                    | PrimitiveKind::U8
                    | PrimitiveKind::U16
                    | PrimitiveKind::U32
                    | PrimitiveKind::U64
                    | PrimitiveKind::Usize
            )
        )
    }

    pub fn is_signed_int(&self, id: TypeId) -> bool {
        matches!(
            self.get(id),
            Type::Primitive(
                PrimitiveKind::I8 | PrimitiveKind::I16 | PrimitiveKind::I32 | PrimitiveKind::I64
            )
        )
    }

    pub fn is_float(&self, id: TypeId) -> bool {
        matches!(
            self.get(id),
            Type::Primitive(PrimitiveKind::F32 | PrimitiveKind::F64)
        )
    }

    pub fn is_numeric(&self, id: TypeId) -> bool {
        self.is_int(id) || self.is_float(id)
    }

    pub fn is_error(&self, id: TypeId) -> bool {
        matches!(self.get(id), Type::Error)
    }

    pub fn is_never(&self, id: TypeId) -> bool {
        matches!(self.get(id), Type::Never)
    }

    /// Verifica se `actual` é compatível com `expected` (incluindo `Never` e `Error`).
    pub fn is_compatible(&self, expected: TypeId, actual: TypeId) -> bool {
        expected == actual
            || self.is_error(expected)
            || self.is_error(actual)
            || self.is_never(actual)
    }

    /// Formata um tipo de maneira legível para mensagens de diagnóstico.
    pub fn display(&self, id: TypeId) -> String {
        match self.get(id) {
            Type::Primitive(p) => p.to_string(),
            Type::Struct(sid) => self.structs[sid.0].name.clone(),
            Type::Enum(eid) => self.enums[eid.0].name.clone(),
            Type::Ref { mutable, inner } => {
                if *mutable {
                    format!("&mut {}", self.display(*inner))
                } else {
                    format!("&{}", self.display(*inner))
                }
            }
            Type::Range { elem, inclusive } => {
                if *inclusive {
                    format!("RangeInclusive<{}>", self.display(*elem))
                } else {
                    format!("Range<{}>", self.display(*elem))
                }
            }
            Type::Never => "!".to_string(),
            Type::Error => "{error}".to_string(),
        }
    }
}
