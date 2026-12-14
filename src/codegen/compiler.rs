use std::collections::HashMap;

use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::types as cl_types;
use cranelift_codegen::ir::{
    AbiParam, Block, InstBuilder, MemFlagsData, Signature, StackSlot, StackSlotData, StackSlotKind,
    TrapCode, Value,
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Switch};
use cranelift_module::{DataDescription, FuncId, Linkage, Module};

use crate::ast::{BinaryOp, UnaryOp};
use crate::borrowck::drop_elab::needs_drop;
use crate::codegen::layout::{
    cl_type_of, enum_layout, is_scalar, is_zst, layout_of, struct_layout,
};
use crate::lexer::token::PrimitiveKind;
use crate::mir::*;
use crate::sema::hir::BuiltinKind;
use crate::types::{FunctionId, Type, TypeArena, TypeId, VariantFieldsDef};

pub struct RuntimeFuncs {
    pub print_i64: FuncId,
    pub println_i64: FuncId,
    pub print_u64: FuncId,
    pub println_u64: FuncId,
    pub print_f64: FuncId,
    pub println_f64: FuncId,
    pub print_bool: FuncId,
    pub println_bool: FuncId,
    pub print_char: FuncId,
    pub println_char: FuncId,
    pub print_str: FuncId,
    pub println_str: FuncId,
    pub str_from_lit: FuncId,
    pub str_drop: FuncId,
    pub assert_fn: FuncId,
}

/// Compila todo um `MirProgram` (já validado pelo Borrow Checker) para um `Module` Cranelift
/// (tanto `JITModule` quanto `ObjectModule`).
/// Retorna o `FuncId` da função `main` (`uranio_main`) se existir.
pub fn compile_mir_module<M: Module>(
    module: &mut M,
    mir: &MirProgram,
) -> Result<Option<FuncId>, String> {
    let ptr_type = module.target_config().pointer_type();
    let ptr_bytes = module.target_config().pointer_bytes() as u32;

    let rt = declare_runtime_funcs(module, ptr_type)?;

    // 1. Declara todas as funções do programa antecipadamente (permite chamadas recursivas/mútuas)
    let mut func_ids: HashMap<FunctionId, FuncId> = HashMap::new();
    let mut main_id = None;

    for body in &mir.bodies {
        let sig = &mir.types.functions[body.func_id.0];
        let cl_sig = build_function_signature(module, &mir.types, body, ptr_type, ptr_bytes);

        let (symbol_name, linkage) = if sig.owner.is_none() && body.name == "main" {
            ("uranio_main".to_string(), Linkage::Export)
        } else {
            (
                format!("ura_fn_{}_{}", body.func_id.0, body.name),
                Linkage::Local,
            )
        };

        let fid = module
            .declare_function(&symbol_name, linkage, &cl_sig)
            .map_err(|e| format!("cranelift declare error for `{symbol_name}`: {e}"))?;
        if symbol_name == "uranio_main" {
            main_id = Some(fid);
        }
        func_ids.insert(body.func_id, fid);
    }

    // 2. Compila o corpo de cada função MIR para Cranelift IR
    let mut fb_ctx = FunctionBuilderContext::new();
    let mut str_counter: usize = 0;

    for body in &mir.bodies {
        let fid = func_ids[&body.func_id];
        let mut ctx = module.make_context();
        ctx.func.signature =
            build_function_signature(module, &mir.types, body, ptr_type, ptr_bytes);

        {
            let builder = FunctionBuilder::new(&mut ctx.func, &mut fb_ctx);
            let fcomp = FunctionCompiler {
                module,
                builder,
                mir,
                body,
                ptr_type,
                ptr_bytes,
                func_ids: &func_ids,
                rt: &rt,
                str_counter: &mut str_counter,
                memflags: MemFlagsData::new(),
                slots: Vec::new(),
                sret_ptr: None,
                cl_blocks: Vec::new(),
            };
            fcomp.compile()?;
        }

        module
            .define_function(fid, &mut ctx)
            .map_err(|e| format!("cranelift define error for `{}`: {e:?}", body.name))?;
        module.clear_context(&mut ctx);
    }

    Ok(main_id)
}

fn declare_runtime_funcs<M: Module>(
    module: &mut M,
    ptr_type: cl_types::Type,
) -> Result<RuntimeFuncs, String> {
    let mut decl = |name: &str, params: &[cl_types::Type]| -> Result<FuncId, String> {
        let mut sig = module.make_signature();
        for &p in params {
            sig.params.push(AbiParam::new(p));
        }
        module
            .declare_function(name, Linkage::Import, &sig)
            .map_err(|e| format!("failed to declare runtime `{name}`: {e}"))
    };

    Ok(RuntimeFuncs {
        print_i64: decl("uranio_print_i64", &[cl_types::I64])?,
        println_i64: decl("uranio_println_i64", &[cl_types::I64])?,
        print_u64: decl("uranio_print_u64", &[cl_types::I64])?,
        println_u64: decl("uranio_println_u64", &[cl_types::I64])?,
        print_f64: decl("uranio_print_f64", &[cl_types::F64])?,
        println_f64: decl("uranio_println_f64", &[cl_types::F64])?,
        print_bool: decl("uranio_print_bool", &[cl_types::I8])?,
        println_bool: decl("uranio_println_bool", &[cl_types::I8])?,
        print_char: decl("uranio_print_char", &[cl_types::I32])?,
        println_char: decl("uranio_println_char", &[cl_types::I32])?,
        print_str: decl("uranio_print_str", &[ptr_type])?,
        println_str: decl("uranio_println_str", &[ptr_type])?,
        str_from_lit: decl("uranio_str_from_lit", &[ptr_type, ptr_type, cl_types::I64])?,
        str_drop: decl("uranio_str_drop", &[ptr_type])?,
        assert_fn: decl("uranio_assert", &[cl_types::I8])?,
    })
}

fn build_function_signature<M: Module>(
    module: &M,
    types: &TypeArena,
    body: &Body,
    ptr_type: cl_types::Type,
    ptr_bytes: u32,
) -> Signature {
    let mut sig = module.make_signature();
    let ret_ty = body.locals[0].ty;

    // Retorno agregado usa ponteiro oculto `sret` como primeiro parâmetro
    if !is_scalar(types, ret_ty) && !is_zst(types, ret_ty, ptr_bytes) {
        sig.params.push(AbiParam::new(ptr_type));
    }

    for decl in &body.locals[1..=body.arg_count] {
        let ty = decl.ty;
        if is_zst(types, ty, ptr_bytes) {
            continue;
        }
        if let Some(cl_ty) = cl_type_of(types, ty, ptr_type) {
            sig.params.push(AbiParam::new(cl_ty));
        } else {
            sig.params.push(AbiParam::new(ptr_type));
        }
    }

    if let Some(cl_ret) = cl_type_of(types, ret_ty, ptr_type) {
        sig.returns.push(AbiParam::new(cl_ret));
    }

    sig
}

struct FunctionCompiler<'a, 'b, M: Module> {
    module: &'a mut M,
    builder: FunctionBuilder<'b>,
    mir: &'a MirProgram,
    body: &'a Body,
    ptr_type: cl_types::Type,
    ptr_bytes: u32,
    func_ids: &'a HashMap<FunctionId, FuncId>,
    rt: &'a RuntimeFuncs,
    str_counter: &'a mut usize,
    memflags: MemFlagsData,
    /// Stack slot para cada local do MIR (`None` para ZSTs ou `_0` quando via `sret`).
    slots: Vec<Option<StackSlot>>,
    sret_ptr: Option<Value>,
    cl_blocks: Vec<Block>,
}

impl<'a, 'b, M: Module> FunctionCompiler<'a, 'b, M> {
    fn compile(mut self) -> Result<(), String> {
        let types = &self.mir.types;

        // 1. Cria um `Block` Cranelift por `BasicBlock` do MIR
        self.cl_blocks = (0..self.body.basic_blocks.len())
            .map(|_| self.builder.create_block())
            .collect();

        // 2. Cria stack slots para cada local não-ZST
        let ret_ty = self.body.locals[0].ty;
        let ret_is_sret = !is_scalar(types, ret_ty) && !is_zst(types, ret_ty, self.ptr_bytes);

        self.slots = Vec::with_capacity(self.body.locals.len());
        for (idx, decl) in self.body.locals.iter().enumerate() {
            if idx == 0 && ret_is_sret {
                self.slots.push(None);
                continue;
            }
            let layout = layout_of(types, decl.ty, self.ptr_bytes);
            if layout.size == 0 {
                self.slots.push(None);
            } else {
                let align_shift = layout.align.trailing_zeros() as u8;
                let slot = self.builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    layout.size,
                    align_shift,
                ));
                self.slots.push(Some(slot));
            }
        }

        // 3. Configura o bloco de entrada (`bb0`) com parâmetros da função
        let entry = self.cl_blocks[0];
        self.builder.append_block_params_for_function_params(entry);
        self.builder.switch_to_block(entry);

        let block_params: Vec<Value> = self.builder.block_params(entry).to_vec();
        let mut p_cursor = 0usize;

        if ret_is_sret {
            self.sret_ptr = Some(block_params[0]);
            p_cursor = 1;
        }

        for i in 1..=self.body.arg_count {
            let ty = self.body.locals[i].ty;
            let layout = layout_of(types, ty, self.ptr_bytes);
            if layout.size == 0 {
                continue;
            }
            let incoming = block_params[p_cursor];
            p_cursor += 1;

            let dst = self.local_addr(LocalId(i));
            if is_scalar(types, ty) {
                self.builder.ins().store(self.memflags, incoming, dst, 0);
            } else {
                self.emit_memcpy(dst, incoming, layout.size);
            }
        }

        // 4. Traduz cada BasicBlock do MIR
        for bb_idx in 0..self.body.basic_blocks.len() {
            if bb_idx > 0 {
                self.builder.switch_to_block(self.cl_blocks[bb_idx]);
            }

            let bb = &self.body.basic_blocks[bb_idx];
            for stmt in &bb.statements {
                self.compile_statement(stmt)?;
            }
            self.compile_terminator(&bb.terminator)?;
        }

        self.builder.seal_all_blocks();
        self.builder.finalize(self.module.target_config());
        Ok(())
    }

    fn local_addr(&mut self, local: LocalId) -> Value {
        if local.0 == 0
            && let Some(sret) = self.sret_ptr
        {
            return sret;
        }
        let slot = self.slots[local.0]
            .unwrap_or_else(|| panic!("attempted to take address of ZST local _{}", local.0));
        self.builder.ins().stack_addr(self.ptr_type, slot, 0)
    }

    fn place_addr_and_ty(&mut self, place: &Place) -> (Option<Value>, TypeId) {
        let types = &self.mir.types;
        let mut cur_ty = self.body.locals[place.local.0].ty;

        if is_zst(types, cur_ty, self.ptr_bytes) && place.projection.is_empty() {
            return (None, cur_ty);
        }

        let mut addr = self.local_addr(place.local);
        let mut active_variant: Option<usize> = None;

        for elem in &place.projection {
            match *elem {
                PlaceElem::Deref => {
                    addr = self.builder.ins().load(self.ptr_type, self.memflags, addr, 0);
                    if let Type::Ref { inner, .. } = *types.get(cur_ty) {
                        cur_ty = inner;
                    }
                    active_variant = None;
                }
                PlaceElem::Downcast(vidx) => {
                    active_variant = Some(vidx);
                }
                PlaceElem::Field(fidx) => {
                    if let Some(vidx) = active_variant.take() {
                        if let Type::Enum(eid) = *types.get(cur_ty) {
                            let el = enum_layout(types, eid, self.ptr_bytes);
                            let offset = el.variants[vidx].field_offsets[fidx];
                            if offset > 0 {
                                addr = self.builder.ins().iadd_imm_u(addr, offset as i64);
                            }
                            cur_ty = match &types.enums[eid.0].variants[vidx].fields {
                                VariantFieldsDef::Tuple(tys) => tys[fidx],
                                VariantFieldsDef::Struct(flds) => flds[fidx].ty,
                                VariantFieldsDef::Unit => types.void_ty,
                            };
                        }
                    } else if let Type::Struct(sid) = *types.get(cur_ty) {
                        let sl = struct_layout(types, sid, self.ptr_bytes);
                        let offset = sl.field_offsets[fidx];
                        if offset > 0 {
                            addr = self.builder.ins().iadd_imm_u(addr, offset as i64);
                        }
                        cur_ty = types.structs[sid.0].fields[fidx].ty;
                    }
                }
            }
        }

        if is_zst(types, cur_ty, self.ptr_bytes) {
            (None, cur_ty)
        } else {
            (Some(addr), cur_ty)
        }
    }

    fn emit_memcpy(&mut self, dst: Value, src: Value, size: u32) {
        let mut offset = 0i32;
        let mut rem = size;
        while rem >= 8 {
            let v = self.builder.ins().load(cl_types::I64, self.memflags, src, offset);
            self.builder.ins().store(self.memflags, v, dst, offset);
            offset += 8;
            rem -= 8;
        }
        while rem >= 4 {
            let v = self.builder.ins().load(cl_types::I32, self.memflags, src, offset);
            self.builder.ins().store(self.memflags, v, dst, offset);
            offset += 4;
            rem -= 4;
        }
        while rem >= 2 {
            let v = self.builder.ins().load(cl_types::I16, self.memflags, src, offset);
            self.builder.ins().store(self.memflags, v, dst, offset);
            offset += 2;
            rem -= 2;
        }
        if rem == 1 {
            let v = self.builder.ins().load(cl_types::I8, self.memflags, src, offset);
            self.builder.ins().store(self.memflags, v, dst, offset);
        }
    }

    fn compile_statement(&mut self, stmt: &Statement) -> Result<(), String> {
        match &stmt.kind {
            StatementKind::Assign(dest, rvalue) => self.compile_assign(dest, rvalue),
            StatementKind::StorageLive(_) | StatementKind::StorageDead(_) | StatementKind::Nop => {
                Ok(())
            }
        }
    }

    fn compile_assign(&mut self, dest: &Place, rvalue: &Rvalue) -> Result<(), String> {
        let (dest_addr, dest_ty) = self.place_addr_and_ty(dest);
        let types = &self.mir.types;

        match rvalue {
            Rvalue::Use(op) => {
                if let Some(dst) = dest_addr {
                    self.store_operand_into(op, dst, dest_ty)?;
                }
            }
            Rvalue::Ref { place, .. } => {
                if let Some(dst) = dest_addr {
                    let (src_addr, _) = self.place_addr_and_ty(place);
                    let ptr_val = src_addr.unwrap_or_else(|| self.builder.ins().iconst(self.ptr_type, 0));
                    self.builder.ins().store(self.memflags, ptr_val, dst, 0);
                }
            }
            Rvalue::UnaryOp(op, operand) => {
                let (val, op_ty) = self.eval_scalar_operand(operand)?;
                let res = match op {
                    UnaryOp::Neg => {
                        if types.is_float(op_ty) {
                            self.builder.ins().fneg(val)
                        } else {
                            self.builder.ins().ineg(val)
                        }
                    }
                    UnaryOp::Not => {
                        if op_ty == types.bool_ty {
                            self.builder.ins().bxor_imm_u(val, 1)
                        } else {
                            self.builder.ins().bnot(val)
                        }
                    }
                    UnaryOp::Deref => val,
                };
                if let Some(dst) = dest_addr {
                    self.builder.ins().store(self.memflags, res, dst, 0);
                }
            }
            Rvalue::BinaryOp(op, left, right) => {
                let (l, l_ty) = self.eval_scalar_operand(left)?;
                let (r, _) = self.eval_scalar_operand(right)?;
                let res = self.emit_binary_op(*op, l, r, l_ty);
                if let Some(dst) = dest_addr {
                    self.builder.ins().store(self.memflags, res, dst, 0);
                }
            }
            Rvalue::Cast(operand, target_ty) => {
                let (val, src_ty) = self.eval_scalar_operand(operand)?;
                let res = self.emit_cast(val, src_ty, *target_ty);
                if let Some(dst) = dest_addr {
                    self.builder.ins().store(self.memflags, res, dst, 0);
                }
            }
            Rvalue::Aggregate(kind, ops) => {
                let Some(dst) = dest_addr else {
                    return Ok(());
                };
                match *kind {
                    AggregateKind::Struct(sid) => {
                        let sl = struct_layout(types, sid, self.ptr_bytes);
                        let fields = types.structs[sid.0].fields.clone();
                        for (i, (op, fdef)) in ops.iter().zip(fields.iter()).enumerate() {
                            if is_zst(types, fdef.ty, self.ptr_bytes) {
                                continue;
                            }
                            let faddr = if sl.field_offsets[i] > 0 {
                                self.builder.ins().iadd_imm_u(dst, sl.field_offsets[i] as i64)
                            } else {
                                dst
                            };
                            self.store_operand_into(op, faddr, fdef.ty)?;
                        }
                    }
                    AggregateKind::EnumVariant(eid, vidx) => {
                        let el = enum_layout(types, eid, self.ptr_bytes);
                        // Escreve a tag (discriminante u64 no offset 0)
                        let tag_val = self.builder.ins().iconst(cl_types::I64, vidx as i64);
                        self.builder.ins().store(self.memflags, tag_val, dst, 0);

                        let field_tys: Vec<TypeId> = match &types.enums[eid.0].variants[vidx].fields
                        {
                            VariantFieldsDef::Unit => Vec::new(),
                            VariantFieldsDef::Tuple(tys) => tys.clone(),
                            VariantFieldsDef::Struct(flds) => flds.iter().map(|f| f.ty).collect(),
                        };
                        for (i, (op, &fty)) in ops.iter().zip(field_tys.iter()).enumerate() {
                            if is_zst(types, fty, self.ptr_bytes) {
                                continue;
                            }
                            let offset = el.variants[vidx].field_offsets[i];
                            let faddr = self.builder.ins().iadd_imm_u(dst, offset as i64);
                            self.store_operand_into(op, faddr, fty)?;
                        }
                    }
                }
            }
            Rvalue::Discriminant(place) => {
                if let Some(dst) = dest_addr {
                    let (src_addr, _) = self.place_addr_and_ty(place);
                    let tag = match src_addr {
                        Some(addr) => {
                            self.builder
                                .ins()
                                .load(cl_types::I64, self.memflags, addr, 0)
                        }
                        None => self.builder.ins().iconst(cl_types::I64, 0),
                    };
                    self.builder.ins().store(self.memflags, tag, dst, 0);
                }
            }
        }
        Ok(())
    }

    fn store_operand_into(
        &mut self,
        op: &Operand,
        dst_addr: Value,
        expected_ty: TypeId,
    ) -> Result<(), String> {
        let types = &self.mir.types;
        if is_zst(types, expected_ty, self.ptr_bytes) {
            return Ok(());
        }

        match op {
            Operand::Copy(place) | Operand::Move(place) => {
                let (src_addr, src_ty) = self.place_addr_and_ty(place);
                let Some(src) = src_addr else {
                    return Ok(());
                };
                if let Some(cl_ty) = cl_type_of(types, src_ty, self.ptr_type) {
                    let v = self.builder.ins().load(cl_ty, self.memflags, src, 0);
                    self.builder.ins().store(self.memflags, v, dst_addr, 0);
                } else {
                    let size = layout_of(types, src_ty, self.ptr_bytes).size;
                    self.emit_memcpy(dst_addr, src, size);
                }
            }
            Operand::Const(cv) => {
                let resolved = match cv {
                    ConstValue::ConstItem(cid) => &self.mir.consts[cid.0],
                    other => other,
                };
                match resolved {
                    ConstValue::String(s) => {
                        self.emit_string_literal_into(s, dst_addr)?;
                    }
                    _ => {
                        let (val, _) = self.eval_const_scalar(resolved)?;
                        self.builder.ins().store(self.memflags, val, dst_addr, 0);
                    }
                }
            }
        }
        Ok(())
    }

    fn emit_string_literal_into(&mut self, text: &str, dst_addr: Value) -> Result<(), String> {
        let data_name = format!("__ura_str_{}", *self.str_counter);
        *self.str_counter += 1;

        let mut data_desc = DataDescription::new();
        let bytes = if text.is_empty() {
            vec![0u8]
        } else {
            text.as_bytes().to_vec()
        };
        data_desc.define(bytes.into_boxed_slice());

        let data_id = self
            .module
            .declare_data(&data_name, Linkage::Local, false, false)
            .map_err(|e| format!("failed to declare string literal: {e}"))?;
        self.module
            .define_data(data_id, &data_desc)
            .map_err(|e| format!("failed to define string literal: {e}"))?;

        let gv = self.module.declare_data_in_func(data_id, self.builder.func);
        let data_ptr = self.builder.ins().symbol_value(self.ptr_type, gv);
        let len_val = self.builder.ins().iconst(cl_types::I64, text.len() as i64);

        let callee = self
            .module
            .declare_func_in_func(self.rt.str_from_lit, self.builder.func);
        self.builder
            .ins()
            .call(callee, &[dst_addr, data_ptr, len_val]);
        Ok(())
    }

    fn eval_scalar_operand(&mut self, op: &Operand) -> Result<(Value, TypeId), String> {
        let types = &self.mir.types;
        match op {
            Operand::Copy(place) | Operand::Move(place) => {
                let (src_addr, ty) = self.place_addr_and_ty(place);
                let cl_ty = cl_type_of(types, ty, self.ptr_type)
                    .ok_or_else(|| format!("expected scalar operand, got `{}`", types.display(ty)))?;
                let addr = src_addr.expect("scalar has address");
                let val = self.builder.ins().load(cl_ty, self.memflags, addr, 0);
                Ok((val, ty))
            }
            Operand::Const(cv) => {
                let resolved = match cv {
                    ConstValue::ConstItem(cid) => &self.mir.consts[cid.0],
                    other => other,
                };
                self.eval_const_scalar(resolved)
            }
        }
    }

    fn eval_const_scalar(&mut self, cv: &ConstValue) -> Result<(Value, TypeId), String> {
        let types = &self.mir.types;
        match cv {
            ConstValue::Int(v, ty) => {
                let cl_ty = cl_type_of(types, *ty, self.ptr_type).unwrap_or(cl_types::I64);
                Ok((self.builder.ins().iconst(cl_ty, *v as i64), *ty))
            }
            ConstValue::Float(v, ty) => {
                if *ty == types.f32_ty {
                    Ok((self.builder.ins().f32const(*v as f32), *ty))
                } else {
                    Ok((self.builder.ins().f64const(*v), *ty))
                }
            }
            ConstValue::Bool(b) => Ok((
                self.builder.ins().iconst(cl_types::I8, i64::from(*b)),
                types.bool_ty,
            )),
            ConstValue::Char(c) => Ok((
                self.builder.ins().iconst(cl_types::I32, *c as i64),
                types.char_ty,
            )),
            ConstValue::Void => Ok((self.builder.ins().iconst(cl_types::I8, 0), types.void_ty)),
            ConstValue::String(_) | ConstValue::ConstItem(_) => {
                Err("expected scalar constant".to_string())
            }
        }
    }

    fn emit_binary_op(&mut self, op: BinaryOp, l: Value, r: Value, ty: TypeId) -> Value {
        let types = &self.mir.types;
        let is_float = types.is_float(ty);
        let is_signed = types.is_signed_int(ty);

        match op {
            BinaryOp::Add => {
                if is_float {
                    self.builder.ins().fadd(l, r)
                } else {
                    self.builder.ins().iadd(l, r)
                }
            }
            BinaryOp::Sub => {
                if is_float {
                    self.builder.ins().fsub(l, r)
                } else {
                    self.builder.ins().isub(l, r)
                }
            }
            BinaryOp::Mul => {
                if is_float {
                    self.builder.ins().fmul(l, r)
                } else {
                    self.builder.ins().imul(l, r)
                }
            }
            BinaryOp::Div => {
                if is_float {
                    self.builder.ins().fdiv(l, r)
                } else if is_signed {
                    self.builder.ins().sdiv(l, r)
                } else {
                    self.builder.ins().udiv(l, r)
                }
            }
            BinaryOp::Rem => {
                if is_float {
                    let q = self.builder.ins().fdiv(l, r);
                    let t = self.builder.ins().trunc(q);
                    let prod = self.builder.ins().fmul(t, r);
                    self.builder.ins().fsub(l, prod)
                } else if is_signed {
                    self.builder.ins().srem(l, r)
                } else {
                    self.builder.ins().urem(l, r)
                }
            }
            BinaryOp::Eq => {
                if is_float {
                    self.builder.ins().fcmp(FloatCC::Equal, l, r)
                } else {
                    self.builder.ins().icmp(IntCC::Equal, l, r)
                }
            }
            BinaryOp::Ne => {
                if is_float {
                    self.builder.ins().fcmp(FloatCC::NotEqual, l, r)
                } else {
                    self.builder.ins().icmp(IntCC::NotEqual, l, r)
                }
            }
            BinaryOp::Lt => {
                if is_float {
                    self.builder.ins().fcmp(FloatCC::LessThan, l, r)
                } else if is_signed {
                    self.builder.ins().icmp(IntCC::SignedLessThan, l, r)
                } else {
                    self.builder.ins().icmp(IntCC::UnsignedLessThan, l, r)
                }
            }
            BinaryOp::Le => {
                if is_float {
                    self.builder.ins().fcmp(FloatCC::LessThanOrEqual, l, r)
                } else if is_signed {
                    self.builder.ins().icmp(IntCC::SignedLessThanOrEqual, l, r)
                } else {
                    self.builder.ins().icmp(IntCC::UnsignedLessThanOrEqual, l, r)
                }
            }
            BinaryOp::Gt => {
                if is_float {
                    self.builder.ins().fcmp(FloatCC::GreaterThan, l, r)
                } else if is_signed {
                    self.builder.ins().icmp(IntCC::SignedGreaterThan, l, r)
                } else {
                    self.builder.ins().icmp(IntCC::UnsignedGreaterThan, l, r)
                }
            }
            BinaryOp::Ge => {
                if is_float {
                    self.builder.ins().fcmp(FloatCC::GreaterThanOrEqual, l, r)
                } else if is_signed {
                    self.builder
                        .ins()
                        .icmp(IntCC::SignedGreaterThanOrEqual, l, r)
                } else {
                    self.builder
                        .ins()
                        .icmp(IntCC::UnsignedGreaterThanOrEqual, l, r)
                }
            }
            BinaryOp::BitAnd | BinaryOp::And => self.builder.ins().band(l, r),
            BinaryOp::BitOr | BinaryOp::Or => self.builder.ins().bor(l, r),
            BinaryOp::BitXor => self.builder.ins().bxor(l, r),
            BinaryOp::Shl => self.builder.ins().ishl(l, r),
            BinaryOp::Shr => {
                if is_signed {
                    self.builder.ins().sshr(l, r)
                } else {
                    self.builder.ins().ushr(l, r)
                }
            }
        }
    }

    fn emit_cast(&mut self, val: Value, from_ty: TypeId, to_ty: TypeId) -> Value {
        let types = &self.mir.types;
        if from_ty == to_ty {
            return val;
        }
        let from_cl = cl_type_of(types, from_ty, self.ptr_type).unwrap();
        let to_cl = cl_type_of(types, to_ty, self.ptr_type).unwrap();

        match (types.is_float(from_ty), types.is_float(to_ty)) {
            (false, false) => {
                let from_bits = from_cl.bits();
                let to_bits = to_cl.bits();
                if to_bits > from_bits {
                    if types.is_signed_int(from_ty) {
                        self.builder.ins().sextend(to_cl, val)
                    } else {
                        self.builder.ins().uextend(to_cl, val)
                    }
                } else if to_bits < from_bits {
                    self.builder.ins().ireduce(to_cl, val)
                } else {
                    val
                }
            }
            (false, true) => {
                if types.is_signed_int(from_ty) {
                    self.builder.ins().fcvt_from_sint(to_cl, val)
                } else {
                    self.builder.ins().fcvt_from_uint(to_cl, val)
                }
            }
            (true, false) => {
                if types.is_signed_int(to_ty) {
                    self.builder.ins().fcvt_to_sint(to_cl, val)
                } else {
                    self.builder.ins().fcvt_to_uint(to_cl, val)
                }
            }
            (true, true) => {
                if to_cl.bits() > from_cl.bits() {
                    self.builder.ins().fpromote(to_cl, val)
                } else {
                    self.builder.ins().fdemote(to_cl, val)
                }
            }
        }
    }

    fn compile_terminator(&mut self, term: &Terminator) -> Result<(), String> {
        let types = &self.mir.types;
        match &term.kind {
            TerminatorKind::Goto { target } => {
                self.builder.ins().jump(self.cl_blocks[target.0], &[]);
            }
            TerminatorKind::SwitchInt {
                discr,
                targets,
                otherwise,
            } => {
                let (val, _) = self.eval_scalar_operand(discr)?;
                let mut switch = Switch::new();
                for &(entry, bb) in targets {
                    switch.set_entry(entry, self.cl_blocks[bb.0]);
                }
                switch.emit(&mut self.builder, val, self.cl_blocks[otherwise.0]);
            }
            TerminatorKind::Call {
                func,
                args,
                destination,
                target,
            } => {
                let callee_fid = self.func_ids[func];
                let callee_sig = &types.functions[func.0];
                let mut call_args = Vec::new();

                let (dest_addr, dest_ty) = self.place_addr_and_ty(destination);
                let ret_is_sret =
                    !is_scalar(types, callee_sig.ret) && !is_zst(types, callee_sig.ret, self.ptr_bytes);

                if ret_is_sret {
                    call_args.push(dest_addr.expect("sret destination must have stack address"));
                }

                for (arg, param) in args.iter().zip(callee_sig.params.iter()) {
                    if is_zst(types, param.ty, self.ptr_bytes) {
                        continue;
                    }
                    if is_scalar(types, param.ty) {
                        let (val, _) = self.eval_scalar_operand(arg)?;
                        call_args.push(val);
                    } else {
                        let ptr = self.materialize_aggregate_ptr(arg, param.ty)?;
                        call_args.push(ptr);
                    }
                }

                let callee = self
                    .module
                    .declare_func_in_func(callee_fid, self.builder.func);
                let inst = self.builder.ins().call(callee, &call_args);

                if is_scalar(types, dest_ty)
                    && let Some(dst) = dest_addr
                {
                    let ret_val = self.builder.inst_results(inst)[0];
                    self.builder.ins().store(self.memflags, ret_val, dst, 0);
                }

                self.builder.ins().jump(self.cl_blocks[target.0], &[]);
            }
            TerminatorKind::BuiltinCall {
                builtin,
                args,
                target,
                ..
            } => {
                self.compile_builtin(*builtin, args)?;
                self.builder.ins().jump(self.cl_blocks[target.0], &[]);
            }
            TerminatorKind::Drop { place, target } => {
                let (addr, ty) = self.place_addr_and_ty(place);
                if let Some(ptr) = addr {
                    self.emit_drop(ptr, ty);
                }
                self.builder.ins().jump(self.cl_blocks[target.0], &[]);
            }
            TerminatorKind::Return => {
                let ret_ty = self.body.locals[0].ty;
                if let Some(cl_ret) = cl_type_of(types, ret_ty, self.ptr_type) {
                    let addr = self.local_addr(Body::return_local());
                    let val = self.builder.ins().load(cl_ret, self.memflags, addr, 0);
                    self.builder.ins().return_(&[val]);
                } else {
                    self.builder.ins().return_(&[]);
                }
            }
            TerminatorKind::Unreachable => {
                self.builder.ins().trap(TrapCode::unwrap_user(1));
            }
        }
        Ok(())
    }

    fn materialize_aggregate_ptr(&mut self, op: &Operand, ty: TypeId) -> Result<Value, String> {
        let layout = layout_of(&self.mir.types, ty, self.ptr_bytes);
        let align_shift = layout.align.trailing_zeros() as u8;
        let slot = self.builder.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            layout.size,
            align_shift,
        ));
        let tmp_addr = self.builder.ins().stack_addr(self.ptr_type, slot, 0);
        self.store_operand_into(op, tmp_addr, ty)?;
        Ok(tmp_addr)
    }

    fn compile_builtin(&mut self, builtin: BuiltinKind, args: &[Operand]) -> Result<(), String> {
        let types = &self.mir.types;
        match builtin {
            BuiltinKind::Assert => {
                let (cond, _) = self.eval_scalar_operand(&args[0])?;
                let callee = self
                    .module
                    .declare_func_in_func(self.rt.assert_fn, self.builder.func);
                self.builder.ins().call(callee, &[cond]);
            }
            BuiltinKind::Print | BuiltinKind::Println => {
                let newline = matches!(builtin, BuiltinKind::Println);
                let arg = &args[0];
                let arg_ty = self.operand_type(arg);

                match types.get(arg_ty).clone() {
                    Type::Primitive(PrimitiveKind::String) => {
                        let ptr = self.materialize_aggregate_ptr(arg, arg_ty)?;
                        let pf = if newline {
                            self.rt.println_str
                        } else {
                            self.rt.print_str
                        };
                        let callee = self.module.declare_func_in_func(pf, self.builder.func);
                        self.builder.ins().call(callee, &[ptr]);
                        // `println(owned_string)` tomou posse da string: libera o buffer logo após imprimir!
                        let drop_fn = self
                            .module
                            .declare_func_in_func(self.rt.str_drop, self.builder.func);
                        self.builder.ins().call(drop_fn, &[ptr]);
                    }
                    Type::Ref { inner, .. } => match types.get(inner).clone() {
                        Type::Primitive(PrimitiveKind::String) => {
                            let (ptr, _) = self.eval_scalar_operand(arg)?;
                            let pf = if newline {
                                self.rt.println_str
                            } else {
                                self.rt.print_str
                            };
                            let callee = self.module.declare_func_in_func(pf, self.builder.func);
                            self.builder.ins().call(callee, &[ptr]);
                        }
                        Type::Primitive(p) => {
                            let (ptr, _) = self.eval_scalar_operand(arg)?;
                            let cl_ty = cl_type_of(types, inner, self.ptr_type).unwrap();
                            let val = self.builder.ins().load(cl_ty, self.memflags, ptr, 0);
                            self.emit_print_primitive(p, val, newline);
                        }
                        _ => {}
                    },
                    Type::Primitive(p) => {
                        let (val, _) = self.eval_scalar_operand(arg)?;
                        self.emit_print_primitive(p, val, newline);
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    fn emit_print_primitive(&mut self, p: PrimitiveKind, val: Value, newline: bool) {
        let (fid, arg) = match p {
            PrimitiveKind::I8 | PrimitiveKind::I16 | PrimitiveKind::I32 => (
                if newline {
                    self.rt.println_i64
                } else {
                    self.rt.print_i64
                },
                self.builder.ins().sextend(cl_types::I64, val),
            ),
            PrimitiveKind::I64 => (
                if newline {
                    self.rt.println_i64
                } else {
                    self.rt.print_i64
                },
                val,
            ),
            PrimitiveKind::U8 | PrimitiveKind::U16 | PrimitiveKind::U32 => (
                if newline {
                    self.rt.println_u64
                } else {
                    self.rt.print_u64
                },
                self.builder.ins().uextend(cl_types::I64, val),
            ),
            PrimitiveKind::U64 | PrimitiveKind::Usize => (
                if newline {
                    self.rt.println_u64
                } else {
                    self.rt.print_u64
                },
                val,
            ),
            PrimitiveKind::F32 => (
                if newline {
                    self.rt.println_f64
                } else {
                    self.rt.print_f64
                },
                self.builder.ins().fpromote(cl_types::F64, val),
            ),
            PrimitiveKind::F64 => (
                if newline {
                    self.rt.println_f64
                } else {
                    self.rt.print_f64
                },
                val,
            ),
            PrimitiveKind::Bool => (
                if newline {
                    self.rt.println_bool
                } else {
                    self.rt.print_bool
                },
                val,
            ),
            PrimitiveKind::Char => (
                if newline {
                    self.rt.println_char
                } else {
                    self.rt.print_char
                },
                val,
            ),
            PrimitiveKind::String | PrimitiveKind::Void => return,
        };
        let callee = self.module.declare_func_in_func(fid, self.builder.func);
        self.builder.ins().call(callee, &[arg]);
    }

    fn emit_drop(&mut self, addr: Value, ty: TypeId) {
        let types = &self.mir.types;
        if !needs_drop(types, ty) {
            return;
        }
        match types.get(ty).clone() {
            Type::Primitive(PrimitiveKind::String) => {
                let callee = self
                    .module
                    .declare_func_in_func(self.rt.str_drop, self.builder.func);
                self.builder.ins().call(callee, &[addr]);
            }
            Type::Struct(sid) => {
                let sl = struct_layout(types, sid, self.ptr_bytes);
                let fields = types.structs[sid.0].fields.clone();
                for (i, fdef) in fields.iter().enumerate() {
                    if needs_drop(types, fdef.ty) {
                        let faddr = if sl.field_offsets[i] > 0 {
                            self.builder.ins().iadd_imm_u(addr, sl.field_offsets[i] as i64)
                        } else {
                            addr
                        };
                        self.emit_drop(faddr, fdef.ty);
                    }
                }
            }
            Type::Enum(eid) => {
                let el = enum_layout(types, eid, self.ptr_bytes);
                let variants = types.enums[eid.0].variants.clone();
                let tag = self
                    .builder
                    .ins()
                    .load(cl_types::I64, self.memflags, addr, 0);
                let after_bb = self.builder.create_block();
                let mut switch = Switch::new();
                let mut variant_bbs = Vec::new();

                for (vidx, vdef) in variants.iter().enumerate() {
                    let field_tys: Vec<TypeId> = match &vdef.fields {
                        VariantFieldsDef::Unit => Vec::new(),
                        VariantFieldsDef::Tuple(tys) => tys.clone(),
                        VariantFieldsDef::Struct(flds) => flds.iter().map(|f| f.ty).collect(),
                    };
                    if field_tys.iter().any(|&t| needs_drop(types, t)) {
                        let vbb = self.builder.create_block();
                        switch.set_entry(vidx as u128, vbb);
                        variant_bbs.push((vidx, vbb, field_tys));
                    }
                }

                switch.emit(&mut self.builder, tag, after_bb);

                for (vidx, vbb, field_tys) in variant_bbs {
                    self.builder.switch_to_block(vbb);
                    for (i, fty) in field_tys.into_iter().enumerate() {
                        if needs_drop(types, fty) {
                            let offset = el.variants[vidx].field_offsets[i];
                            let faddr = self.builder.ins().iadd_imm_u(addr, offset as i64);
                            self.emit_drop(faddr, fty);
                        }
                    }
                    self.builder.ins().jump(after_bb, &[]);
                }

                self.builder.switch_to_block(after_bb);
            }
            _ => {}
        }
    }

    fn operand_type(&self, op: &Operand) -> TypeId {
        let types = &self.mir.types;
        match op {
            Operand::Copy(place) | Operand::Move(place) => {
                let mut cur_ty = self.body.locals[place.local.0].ty;
                let mut active_variant: Option<usize> = None;
                for elem in &place.projection {
                    match *elem {
                        PlaceElem::Deref => {
                            if let Type::Ref { inner, .. } = *types.get(cur_ty) {
                                cur_ty = inner;
                            }
                            active_variant = None;
                        }
                        PlaceElem::Downcast(v) => active_variant = Some(v),
                        PlaceElem::Field(f) => {
                            if let Some(v) = active_variant.take() {
                                if let Type::Enum(eid) = *types.get(cur_ty) {
                                    cur_ty = match &types.enums[eid.0].variants[v].fields {
                                        VariantFieldsDef::Tuple(tys) => tys[f],
                                        VariantFieldsDef::Struct(flds) => flds[f].ty,
                                        VariantFieldsDef::Unit => types.void_ty,
                                    };
                                }
                            } else if let Type::Struct(sid) = *types.get(cur_ty) {
                                cur_ty = types.structs[sid.0].fields[f].ty;
                            }
                        }
                    }
                }
                cur_ty
            }
            Operand::Const(cv) => match cv {
                ConstValue::Int(_, ty) | ConstValue::Float(_, ty) => *ty,
                ConstValue::Bool(_) => types.bool_ty,
                ConstValue::Char(_) => types.char_ty,
                ConstValue::String(_) => types.string_ty,
                ConstValue::Void => types.void_ty,
                ConstValue::ConstItem(cid) => types.consts[cid.0].ty,
            },
        }
    }
}
