use super::*;

pub(super) fn key_kind(key: &Type) -> i64 {
    if *key == Type::Str {
        2
    } else {
        i64::from(is_unsigned_int(key))
    }
}

impl FuncEmitter<'_> {
    pub(super) fn wrap_list(&mut self, elem: &Type, arena: bool) {
        if !self.runtime.growing.contains(elem) {
            return;
        }
        emit_i64_const(&mut self.code, type_layout(elem, self.structs, self.enums).0 as i64);
        emit_i32_const(&mut self.code, 24);
        emit_i32_const(&mut self.code, 8);
        emit_call(&mut self.code, if arena { self.arena_alloc_fn } else { self.pool_alloc_fn }.unwrap());
        self.code.push(0xad);
        self.library_call("list_init");
    }

    pub(super) fn emit_list_write(&mut self, list: &MirExpr, index: Option<&MirExpr>, item: &MirExpr) {
        self.emit_expr(list);
        if let Some(idx) = index {
            self.emit_integer_as_i64(idx);
        }
        let size = type_layout(&item.ty, self.structs, self.enums).0;
        let saved = self.alloc_wasm_local(scalar_val_type(&item.ty));
        self.emit_value_arg(item);
        emit_local_set(&mut self.code, saved);
        emit_i64_const(&mut self.code, size as i64);
        self.library_call(if index.is_some() { "list_at" } else { "list_append" });
        self.code.push(0xa7);
        if is_mem_type(&item.ty, self.enums) {
            let dst = self.alloc_wasm_local(ValType::I32);
            emit_local_set(&mut self.code, dst);
            emit_memcpy_const(&mut self.code, dst, saved, size);
        } else {
            emit_local_get(&mut self.code, saved);
            emit_store_scalar_at(&mut self.code, &item.ty, 0);
        }
    }

    pub(super) fn emit_list_pop(&mut self, list: &MirExpr, ty: &Type) {
        let Type::Option(inner) = ty else { unreachable!() };
        let size = type_layout(inner, self.structs, self.enums).0;
        self.emit_expr(list);
        emit_i64_const(&mut self.code, size as i64);
        self.library_call("list_pop");
        self.code.push(0xa7);
        let src = self.alloc_wasm_local(ValType::I32);
        emit_local_set(&mut self.code, src);
        let result = self.frame_pointer(ty);
        emit_local_get(&mut self.code, result);
        emit_local_get(&mut self.code, src);
        self.code.extend_from_slice(&[0x45, 0x45]);
        emit_store_op(&mut self.code, 0x3a, 0, 0);
        emit_local_get(&mut self.code, src);
        self.code.extend_from_slice(&[0x04, 0x40]);
        let dst = self.alloc_wasm_local(ValType::I32);
        emit_local_get(&mut self.code, result);
        emit_i32_const(&mut self.code, payload_offset(inner, self.structs, self.enums) as i32);
        self.code.push(0x6a);
        emit_local_set(&mut self.code, dst);
        emit_memcpy_const(&mut self.code, dst, src, size);
        self.code.push(0x0b);
        emit_local_get(&mut self.code, result);
    }

    pub(super) fn emit_list_literal(&mut self, ty: &Type, items: &[MirExpr]) {
        let Type::List(elem) = ty else { unreachable!() };
        if items.is_empty() {
            emit_i64_const(&mut self.code, 0);
            self.wrap_list(elem, false);
            return;
        }
        let size = type_layout(elem, self.structs, self.enums).0;
        let base = self.alloc_wasm_local(ValType::I32);
        emit_i64_const(&mut self.code, size as i64 * items.len() as i64);
        self.emit_heap_alloc();
        self.code.push(0xa7);
        emit_local_set(&mut self.code, base);
        for (i, item) in items.iter().enumerate() {
            let offset = size * i as u32;
            emit_local_get(&mut self.code, base);
            if is_mem_type(elem, self.enums) {
                let dst = self.alloc_wasm_local(ValType::I32);
                emit_i32_const(&mut self.code, offset as i32);
                self.code.push(0x6a);
                emit_local_set(&mut self.code, dst);
                self.emit_expr_into_mem(item, dst);
            } else {
                self.emit_expr(item);
                emit_store_scalar_at(&mut self.code, elem, offset);
            }
        }
        emit_local_get(&mut self.code, base);
        self.code.push(0xad);
        emit_i64_const(&mut self.code, (items.len() as i64) << 32);
        self.code.push(0x84);
        self.wrap_list(elem, false);
    }

    pub(super) fn emit_map_literal(&mut self, entries: &[(MirExpr, MirExpr)]) {
        let table = self.alloc_wasm_local(ValType::I64);
        self.library_call("table_new");
        emit_local_set(&mut self.code, table);
        for (k, v) in entries {
            emit_local_get(&mut self.code, table);
            self.emit_entry(k, v, false);
        }
        emit_local_get(&mut self.code, table);
    }

    fn emit_key(&mut self, key: &MirExpr) {
        self.emit_integer_as_i64(key);
        emit_i64_const(&mut self.code, key_kind(&key.ty));
    }

    fn emit_entry(&mut self, key: &MirExpr, value: &MirExpr, add: bool) {
        self.emit_key(key);
        let ty = &value.ty;
        let size = type_layout(ty, self.structs, self.enums).0;
        let saved = self.alloc_wasm_local(scalar_val_type(ty));
        self.emit_expr(value);
        emit_local_set(&mut self.code, saved);
        emit_i64_const(&mut self.code, size as i64);
        self.library_call("table_insert");
        self.code.push(0xa7);
        let dst = self.alloc_wasm_local(ValType::I32);
        emit_local_set(&mut self.code, dst);
        if is_mem_type(ty, self.enums) {
            emit_memcpy_const(&mut self.code, dst, saved, size);
        } else {
            emit_local_get(&mut self.code, dst);
            if add {
                emit_local_get(&mut self.code, dst);
                emit_load_scalar_at(&mut self.code, ty, 0);
            }
            emit_local_get(&mut self.code, saved);
            if add {
                self.emit_integer_op(ty, BinOp::Add, Check::Runtime);
            }
            emit_store_scalar_at(&mut self.code, ty, 0);
        }
    }

    pub(super) fn emit_map_op(&mut self, name: &str, args: &[MirExpr], ty: &Type) {
        if name == "map_new" {
            self.library_call("table_new");
            return;
        }
        self.emit_expr(&args[0]);
        match name {
            "map_set" | "map_add" => self.emit_entry(&args[1], &args[2], name == "map_add"),
            "map_keys" => {
                let Type::List(k) = ty else { unreachable!() };
                emit_i64_const(&mut self.code, key_kind(k));
                emit_i64_const(&mut self.code, type_layout(k, self.structs, self.enums).0 as i64);
                self.library_call("table_keys");
                self.wrap_list(k, false);
            }
            "map_values" => {
                let Type::List(v) = ty else { unreachable!() };
                let Type::Map(k, _) = &args[0].ty else { unreachable!() };
                emit_i64_const(&mut self.code, key_kind(k));
                emit_i64_const(&mut self.code, type_layout(v, self.structs, self.enums).0 as i64);
                self.library_call("table_values");
                self.wrap_list(v, false);
            }
            "map_copy" => {
                let Type::Map(k, v) = &args[0].ty else { unreachable!() };
                emit_i64_const(&mut self.code, key_kind(k));
                emit_i64_const(&mut self.code, type_layout(v, self.structs, self.enums).0 as i64);
                self.library_call("table_copy");
            }
            "map_remove" => {
                self.emit_key(&args[1]);
                self.library_call("table_remove");
            }
            "map_contains" => {
                self.emit_key(&args[1]);
                self.library_call("table_lookup");
                self.code.extend_from_slice(&[0x50, 0x45]);
            }
            "map_get" => {
                let Type::Option(inner) = ty else { unreachable!() };
                self.emit_key(&args[1]);
                self.library_call("table_lookup");
                self.code.push(0xa7);
                let src = self.alloc_wasm_local(ValType::I32);
                emit_local_set(&mut self.code, src);
                let result = self.frame_pointer(ty);
                emit_local_get(&mut self.code, result);
                emit_local_get(&mut self.code, src);
                self.code.extend_from_slice(&[0x45, 0x45]);
                emit_store_op(&mut self.code, 0x3a, 0, 0);
                emit_local_get(&mut self.code, src);
                self.code.extend_from_slice(&[0x04, 0x40]);
                let dst = self.alloc_wasm_local(ValType::I32);
                emit_local_get(&mut self.code, result);
                emit_i32_const(&mut self.code, payload_offset(inner, self.structs, self.enums) as i32);
                self.code.push(0x6a);
                emit_local_set(&mut self.code, dst);
                emit_memcpy_const(&mut self.code, dst, src, type_layout(inner, self.structs, self.enums).0);
                self.code.push(0x0b);
                emit_local_get(&mut self.code, result);
            }
            _ => unreachable!(),
        }
    }

    pub(super) fn emit_set_op(&mut self, name: &str, args: &[MirExpr], ty: &Type) {
        if name == "set_new" {
            self.library_call("set_new");
            return;
        }
        self.emit_expr(&args[0]);
        match name {
            "set_insert" => {
                self.emit_key(&args[1]);
                self.library_call("set_insert");
            }
            "set_contains" => {
                self.emit_key(&args[1]);
                self.library_call("set_contains");
            }
            "set_remove" => {
                self.emit_key(&args[1]);
                self.library_call("set_remove");
            }
            "set_items" => {
                let Type::List(k) = ty else { unreachable!() };
                emit_i64_const(&mut self.code, key_kind(k));
                emit_i64_const(&mut self.code, type_layout(k, self.structs, self.enums).0 as i64);
                self.library_call("set_items");
                self.wrap_list(k, false);
            }
            "set_copy" => {
                self.library_call("set_copy");
            }
            _ => unreachable!(),
        }
    }

    pub(super) fn emit_table_op(&mut self, name: &str, args: &[MirExpr], ty: &Type) {
        match name {
            "table_new" => {
                self.library_call("rt_table_new");
            }
            "table_add" => {
                let elem_ty = &args[1].ty;
                let size = type_layout(elem_ty, self.structs, self.enums).0;
                let t_local = self.alloc_wasm_local(ValType::I64);
                let val_local = self.alloc_wasm_local(scalar_val_type(elem_ty));
                let idx_local = self.alloc_wasm_local(ValType::I32);
                self.emit_expr(&args[0]);
                emit_local_set(&mut self.code, t_local);
                self.emit_value_arg(&args[1]);
                emit_local_set(&mut self.code, val_local);
                emit_local_get(&mut self.code, t_local);
                self.code.push(0xa7);
                emit_load_op(&mut self.code, 0x29, 3, 0);
                emit_i64_const(&mut self.code, size as i64);
                self.code.push(0x80);
                self.code.push(0xa7);
                emit_local_set(&mut self.code, idx_local);
                emit_local_get(&mut self.code, t_local);
                emit_i64_const(&mut self.code, size as i64);
                self.library_call("rt_table_add");
                self.code.push(0xa7);
                if is_mem_type(elem_ty, self.enums) {
                    let dst = self.alloc_wasm_local(ValType::I32);
                    emit_local_set(&mut self.code, dst);
                    emit_memcpy_const(&mut self.code, dst, val_local, size);
                } else {
                    emit_local_get(&mut self.code, val_local);
                    emit_store_scalar_at(&mut self.code, elem_ty, 0);
                }
                emit_local_get(&mut self.code, idx_local);
            }
            "table_copy" => {
                let Type::Table(elem) = ty else { unreachable!() };
                let size = type_layout(elem, self.structs, self.enums).0 as i64;
                self.emit_expr(&args[0]);
                emit_i64_const(&mut self.code, size);
                self.library_call("rt_table_copy");
            }
            _ => unreachable!(),
        }
    }

    pub(super) fn emit_view_check(&mut self, args: &[MirExpr]) {
        self.emit_expr(&args[0]);
        if self.runtime.shared_list(&args[0].ty) {
            let Type::List(elem) = &args[0].ty else { unreachable!() };
            self.code.push(0xa7);
            emit_load_op(&mut self.code, 0x29, 3, 0);
            emit_i64_const(&mut self.code, type_layout(elem, self.structs, self.enums).0 as i64);
            self.code.push(0x80);
        } else {
            emit_i64_const(&mut self.code, 32);
            self.code.push(0x88);
        }
        self.emit_integer_as_i64(&args[1]);
        self.emit_integer_as_i64(&args[2]);
        self.library_call("rt_view_check");
    }
}

struct TableEqBuilder<'a> {
    structs: &'a HashMap<&'a str, &'a MirStruct>,
    enums: &'a HashMap<&'a str, &'a MirEnum>,
    runtime: &'a mut Runtime,
    extra_locals: Vec<ValType>,
    code: Vec<u8>,
}

impl TableEqBuilder<'_> {
    fn alloc_local(&mut self, vt: ValType) -> u32 {
        let idx = 2 + self.extra_locals.len() as u32;
        self.extra_locals.push(vt);
        idx
    }

    fn field_ptr(&mut self, base: u32, offset: u32) -> u32 {
        if offset == 0 {
            return base;
        }
        let ptr = self.alloc_local(ValType::I32);
        emit_local_get(&mut self.code, base);
        emit_i32_const(&mut self.code, offset as i32);
        self.code.push(0x6a);
        emit_local_set(&mut self.code, ptr);
        ptr
    }

    fn emit_scalar_eq(&mut self, ty: &Type) {
        if let Type::Set(k) = ty {
            emit_i64_const(&mut self.code, key_kind(k));
            self.runtime.call(&mut self.code, "set_equal");
            return;
        }
        if let Type::Table(inner) = ty {
            emit_call(&mut self.code, self.runtime.request(Helper::TableEq((**inner).clone())));
            return;
        }
        if *ty == Type::Str || self.runtime.shared_list(ty) {
            self.runtime.call(&mut self.code, if *ty == Type::Str { "text_equal" } else { "list_equal" });
            return;
        }
        let op = match scalar_val_type(ty) {
            ValType::I32 => 0x46,
            ValType::I64 => 0x51,
            ValType::F32 => 0x5b,
            ValType::F64 => 0x61,
        };
        self.code.push(op);
    }

    fn emit_field_eq(&mut self, ty: &Type, a: u32, b: u32, offset: u32) {
        if is_mem_type(ty, self.enums) {
            let first = self.field_ptr(a, offset);
            let second = self.field_ptr(b, offset);
            self.emit_mem_eq(ty, first, second);
        } else {
            emit_local_get(&mut self.code, a);
            emit_load_scalar_at(&mut self.code, ty, offset);
            emit_local_get(&mut self.code, b);
            emit_load_scalar_at(&mut self.code, ty, offset);
            self.emit_scalar_eq(ty);
        }
    }

    fn emit_mem_eq(&mut self, ty: &Type, a: u32, b: u32) {
        match ty {
            Type::Struct(name) => {
                let fields = &self.structs[name.as_str()].fields;
                if fields.is_empty() {
                    emit_i32_const(&mut self.code, 1);
                }
                for (i, (_, field)) in fields.iter().enumerate() {
                    self.emit_field_eq(field, a, b, struct_field_offset(name, i, self.structs, self.enums));
                    if i > 0 {
                        self.code.push(0x71);
                    }
                }
            }
            Type::Enum(name) => {
                let ed = self.enums[name.as_str()];
                let tag = self.alloc_local(ValType::I32);
                emit_local_get(&mut self.code, a);
                emit_load_op(&mut self.code, 0x28, 2, 0);
                emit_local_tee(&mut self.code, tag);
                emit_local_get(&mut self.code, b);
                emit_load_op(&mut self.code, 0x28, 2, 0);
                self.code.extend_from_slice(&[0x46, 0x04, ValType::I32.byte()]);
                self.code.extend_from_slice(&[0x02, ValType::I32.byte()]);
                for (vi, (_, fields)) in ed.variants.iter().enumerate() {
                    emit_local_get(&mut self.code, tag);
                    emit_i32_const(&mut self.code, vi as i32);
                    self.code.extend_from_slice(&[0x46, 0x04, 0x40]);
                    if fields.is_empty() {
                        emit_i32_const(&mut self.code, 1);
                    } else {
                        for (fi, fty) in fields.iter().enumerate() {
                            let foff = enum_field_offset(name, vi, fi, self.structs, self.enums);
                            self.emit_field_eq(fty, a, b, foff);
                            if fi > 0 {
                                self.code.push(0x71);
                            }
                        }
                    }
                    self.code.extend_from_slice(&[0x0c, 1, 0x0b]);
                }
                emit_i32_const(&mut self.code, 0);
                self.code.extend_from_slice(&[0x0b, 0x05]);
                emit_i32_const(&mut self.code, 0);
                self.code.push(0x0b);
            }
            Type::Option(ok) | Type::Result(ok, _) => {
                let tag = self.alloc_local(ValType::I32);
                emit_local_get(&mut self.code, a);
                emit_load_op(&mut self.code, 0x2d, 0, 0);
                emit_local_tee(&mut self.code, tag);
                emit_local_get(&mut self.code, b);
                emit_load_op(&mut self.code, 0x2d, 0, 0);
                self.code.extend_from_slice(&[0x46, 0x04, ValType::I32.byte()]);
                emit_local_get(&mut self.code, tag);
                self.code.extend_from_slice(&[0x04, ValType::I32.byte()]);
                self.emit_field_eq(ok, a, b, payload_offset(ok, self.structs, self.enums));
                self.code.push(0x05);
                if let Type::Result(_, err) = ty {
                    self.emit_field_eq(err, a, b, payload_offset(err, self.structs, self.enums));
                } else {
                    emit_i32_const(&mut self.code, 1);
                }
                self.code.extend_from_slice(&[0x0b, 0x05]);
                emit_i32_const(&mut self.code, 0);
                self.code.push(0x0b);
            }
            _ => unreachable!(),
        }
    }
}

pub(super) fn build_table_eq(
    elem: &Type,
    structs: &HashMap<&str, &MirStruct>,
    enums: &HashMap<&str, &MirEnum>,
    runtime: &mut Runtime,
    types: &mut TypeRegistry,
    fuel: bool,
) -> DefinedFunc {
    let type_idx = types.intern(FuncSig {
        params: vec![ValType::I64, ValType::I64],
        results: vec![ValType::I32],
    });
    let mut b = TableEqBuilder {
        structs,
        enums,
        runtime,
        extra_locals: vec![ValType::I32, ValType::I32, ValType::I32, ValType::I32],
        code: Vec::new(),
    };
    let (used, pa, pb, end) = (2u32, 3u32, 4u32, 5u32);
    let size = type_layout(elem, structs, enums).0;
    if fuel {
        emit_fuel_tick(&mut b.code);
    }
    emit_local_get(&mut b.code, 0);
    emit_local_get(&mut b.code, 1);
    b.code.extend_from_slice(&[0x51, 0x04, 0x40]);
    emit_i32_const(&mut b.code, 1);
    b.code.extend_from_slice(&[0x0f, 0x0b]);
    emit_local_get(&mut b.code, 0);
    b.code.push(0xa7);
    emit_load_op(&mut b.code, 0x29, 3, 0);
    emit_local_get(&mut b.code, 1);
    b.code.push(0xa7);
    emit_load_op(&mut b.code, 0x29, 3, 0);
    b.code.extend_from_slice(&[0x52, 0x04, 0x40]);
    emit_i32_const(&mut b.code, 0);
    b.code.extend_from_slice(&[0x0f, 0x0b]);
    emit_local_get(&mut b.code, 0);
    b.code.push(0xa7);
    emit_load_op(&mut b.code, 0x29, 3, 0);
    b.code.push(0xa7);
    emit_local_set(&mut b.code, used);
    emit_local_get(&mut b.code, 0);
    b.code.push(0xa7);
    emit_load_op(&mut b.code, 0x29, 3, 8);
    b.code.push(0xa7);
    emit_local_tee(&mut b.code, pa);
    emit_local_get(&mut b.code, used);
    b.code.push(0x6a);
    emit_local_set(&mut b.code, end);
    emit_local_get(&mut b.code, 1);
    b.code.push(0xa7);
    emit_load_op(&mut b.code, 0x29, 3, 8);
    b.code.push(0xa7);
    emit_local_set(&mut b.code, pb);
    b.code.extend_from_slice(&[0x02, 0x40, 0x03, 0x40]);
    emit_local_get(&mut b.code, pa);
    emit_local_get(&mut b.code, end);
    b.code.extend_from_slice(&[0x4f, 0x0d, 1]);
    if fuel {
        emit_fuel_tick(&mut b.code);
    }
    b.emit_field_eq(elem, pa, pb, 0);
    b.code.extend_from_slice(&[0x45, 0x04, 0x40]);
    emit_i32_const(&mut b.code, 0);
    b.code.extend_from_slice(&[0x0f, 0x0b]);
    emit_local_get(&mut b.code, pa);
    emit_i32_const(&mut b.code, size as i32);
    b.code.push(0x6a);
    emit_local_set(&mut b.code, pa);
    emit_local_get(&mut b.code, pb);
    emit_i32_const(&mut b.code, size as i32);
    b.code.push(0x6a);
    emit_local_set(&mut b.code, pb);
    b.code.extend_from_slice(&[0x0c, 0, 0x0b, 0x0b]);
    emit_i32_const(&mut b.code, 1);
    DefinedFunc {
        type_idx,
        extra_locals: b.extra_locals,
        body: b.code,
    }
}
