use cranelift_codegen::ir::types as cl_types;

use crate::lexer::token::PrimitiveKind;
use crate::types::{EnumId, StructId, Type, TypeArena, TypeId, VariantFieldsDef};

/// Layout de memória em bytes de um tipo do Uranio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypeLayout {
    pub size: u32,
    pub align: u32,
}

/// Layout detalhado de um `struct` com o offset de cada campo.
#[derive(Debug, Clone)]
pub struct StructLayout {
    pub size: u32,
    pub align: u32,
    pub field_offsets: Vec<u32>,
}

/// Layout detalhado de uma variante de `enum`.
#[derive(Debug, Clone)]
pub struct VariantLayout {
    pub field_offsets: Vec<u32>,
}

/// Layout detalhado de um `enum` (tag `u64` no offset 0 + payload alinhado).
#[derive(Debug, Clone)]
pub struct EnumLayout {
    pub size: u32,
    pub align: u32,
    pub payload_offset: u32,
    pub variants: Vec<VariantLayout>,
}

pub const STRING_SIZE: u32 = 24;
pub const STRING_ALIGN: u32 = 8;

/// Retorna `true` se o tipo é um valor escalar que cabe em um registrador do Cranelift.
pub fn is_scalar(types: &TypeArena, ty: TypeId) -> bool {
    matches!(
        types.get(ty),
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
                | PrimitiveKind::F32
                | PrimitiveKind::F64
                | PrimitiveKind::Bool
                | PrimitiveKind::Char
        ) | Type::Ref { .. }
    )
}

/// Retorna `true` se o tipo tem tamanho 0 (`void`, `Never`, ou struct/enum vazio).
pub fn is_zst(types: &TypeArena, ty: TypeId, ptr_bytes: u32) -> bool {
    layout_of(types, ty, ptr_bytes).size == 0
}

/// Retorna o tipo Cranelift correspondente a um tipo escalar do Uranio.
pub fn cl_type_of(types: &TypeArena, ty: TypeId, ptr_type: cl_types::Type) -> Option<cl_types::Type> {
    match types.get(ty) {
        Type::Primitive(p) => match p {
            PrimitiveKind::I8 | PrimitiveKind::U8 | PrimitiveKind::Bool => Some(cl_types::I8),
            PrimitiveKind::I16 | PrimitiveKind::U16 => Some(cl_types::I16),
            PrimitiveKind::I32 | PrimitiveKind::U32 | PrimitiveKind::Char => Some(cl_types::I32),
            PrimitiveKind::I64 | PrimitiveKind::U64 => Some(cl_types::I64),
            PrimitiveKind::Usize => Some(ptr_type),
            PrimitiveKind::F32 => Some(cl_types::F32),
            PrimitiveKind::F64 => Some(cl_types::F64),
            PrimitiveKind::String | PrimitiveKind::Void => None,
        },
        Type::Ref { .. } => Some(ptr_type),
        Type::Struct(_) | Type::Enum(_) | Type::Range { .. } | Type::Never | Type::Error => None,
    }
}

pub fn layout_of(types: &TypeArena, ty: TypeId, ptr_bytes: u32) -> TypeLayout {
    match types.get(ty) {
        Type::Primitive(p) => match p {
            PrimitiveKind::I8 | PrimitiveKind::U8 | PrimitiveKind::Bool => {
                TypeLayout { size: 1, align: 1 }
            }
            PrimitiveKind::I16 | PrimitiveKind::U16 => TypeLayout { size: 2, align: 2 },
            PrimitiveKind::I32 | PrimitiveKind::U32 | PrimitiveKind::Char | PrimitiveKind::F32 => {
                TypeLayout { size: 4, align: 4 }
            }
            PrimitiveKind::I64 | PrimitiveKind::U64 | PrimitiveKind::F64 => {
                TypeLayout { size: 8, align: 8 }
            }
            PrimitiveKind::Usize => TypeLayout {
                size: ptr_bytes,
                align: ptr_bytes,
            },
            PrimitiveKind::String => TypeLayout {
                size: STRING_SIZE,
                align: STRING_ALIGN,
            },
            PrimitiveKind::Void => TypeLayout { size: 0, align: 1 },
        },
        Type::Ref { .. } => TypeLayout {
            size: ptr_bytes,
            align: ptr_bytes,
        },
        Type::Struct(sid) => {
            let sl = struct_layout(types, *sid, ptr_bytes);
            TypeLayout {
                size: sl.size,
                align: sl.align,
            }
        }
        Type::Enum(eid) => {
            let el = enum_layout(types, *eid, ptr_bytes);
            TypeLayout {
                size: el.size,
                align: el.align,
            }
        }
        Type::Range { .. } | Type::Never | Type::Error => TypeLayout { size: 0, align: 1 },
    }
}

pub fn struct_layout(types: &TypeArena, sid: StructId, ptr_bytes: u32) -> StructLayout {
    let sdef = &types.structs[sid.0];
    let mut offset = 0u32;
    let mut max_align = 1u32;
    let mut field_offsets = Vec::with_capacity(sdef.fields.len());

    for f in &sdef.fields {
        let fl = layout_of(types, f.ty, ptr_bytes);
        offset = align_up(offset, fl.align);
        field_offsets.push(offset);
        offset += fl.size;
        max_align = max_align.max(fl.align);
    }

    let size = align_up(offset, max_align);
    StructLayout {
        size,
        align: max_align,
        field_offsets,
    }
}

pub fn enum_layout(types: &TypeArena, eid: EnumId, ptr_bytes: u32) -> EnumLayout {
    let edef = &types.enums[eid.0];
    // Tag u64 no offset 0 (8 bytes, alinhamento 8)
    let mut max_align = 8u32;
    let mut max_payload_size = 0u32;
    let mut variant_layouts = Vec::with_capacity(edef.variants.len());

    // Primeiro calcula alinhamento máximo das variantes
    for v in &edef.variants {
        match &v.fields {
            VariantFieldsDef::Unit => {}
            VariantFieldsDef::Tuple(tys) => {
                for &t in tys {
                    let fl = layout_of(types, t, ptr_bytes);
                    max_align = max_align.max(fl.align);
                }
            }
            VariantFieldsDef::Struct(flds) => {
                for f in flds {
                    let fl = layout_of(types, f.ty, ptr_bytes);
                    max_align = max_align.max(fl.align);
                }
            }
        }
    }

    let payload_offset = align_up(8, max_align);

    for v in &edef.variants {
        let mut cur = payload_offset;
        let mut offsets = Vec::new();
        match &v.fields {
            VariantFieldsDef::Unit => {}
            VariantFieldsDef::Tuple(tys) => {
                for &t in tys {
                    let fl = layout_of(types, t, ptr_bytes);
                    cur = align_up(cur, fl.align);
                    offsets.push(cur);
                    cur += fl.size;
                }
            }
            VariantFieldsDef::Struct(flds) => {
                for f in flds {
                    let fl = layout_of(types, f.ty, ptr_bytes);
                    cur = align_up(cur, fl.align);
                    offsets.push(cur);
                    cur += fl.size;
                }
            }
        }
        max_payload_size = max_payload_size.max(cur - payload_offset);
        variant_layouts.push(VariantLayout {
            field_offsets: offsets,
        });
    }

    let size = align_up(payload_offset + max_payload_size, max_align);
    EnumLayout {
        size,
        align: max_align,
        payload_offset,
        variants: variant_layouts,
    }
}

pub const fn align_up(value: u32, align: u32) -> u32 {
    if align <= 1 {
        value
    } else {
        (value + align - 1) & !(align - 1)
    }
}
