use super::*;

const ENC_BUF: u32 = 0;
const ENC_VAL: u32 = 1;
const ENC_DEPTH: u32 = 2;

const DEC_STR: u32 = 0;
const DEC_POS: u32 = 1;
const DEC_OUT: u32 = 2;
const DEC_DEPTH: u32 = 3;
const DEC_PATH: u32 = 4;

fn json_escape_lit(s: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for b in s.bytes() {
        match b {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            0x08 => out.push_str("\\b"),
            0x0C => out.push_str("\\f"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            c if c < 0x20 => {
                out.push_str("\\u00");
                out.push(HEX[(c >> 4) as usize] as char);
                out.push(HEX[(c & 0x0f) as usize] as char);
            }
            c => out.push(c as char),
        }
    }
    out.push('"');
    out
}

struct EncWriter<'a> {
    runtime: &'a mut Runtime,
    enums: &'a HashMap<&'a str, &'a MirEnum>,
    code: Vec<u8>,
}

impl EncWriter<'_> {
    fn text(&mut self, s: &str) {
        emit_local_get(&mut self.code, ENC_BUF);
        self.runtime.literal(&mut self.code, s);
        self.runtime.call(&mut self.code, "append_text");
    }

    fn child(&mut self, ty: &Type) {
        emit_local_get(&mut self.code, ENC_DEPTH);
        emit_i32_const(&mut self.code, 1);
        self.code.push(0x6a);
        emit_call(&mut self.code, self.runtime.request(Helper::JsonEncode(ty.clone())));
    }

    fn field(&mut self, ty: &Type, base: u32, offset: u32) {
        emit_local_get(&mut self.code, ENC_BUF);
        emit_local_get(&mut self.code, base);
        if is_mem_type(ty, self.enums) {
            emit_i32_const(&mut self.code, offset as i32);
            self.code.push(0x6a);
        } else {
            emit_load_scalar_at(&mut self.code, ty, offset);
        }
        self.child(ty);
    }

    fn sequence(&mut self, elem: &Type, size: u32, is_map: bool) {
        let (packed, pos, count, value) = (3, 4, 5, 6);
        self.text(if is_map { "{" } else { "[" });
        emit_local_get(&mut self.code, ENC_VAL);
        if is_map {
            emit_i64_const(&mut self.code, 2);
            emit_i64_const(&mut self.code, 8);
            self.runtime.call(&mut self.code, "table_keys");
        } else if self.runtime.growing.contains(elem) {
            emit_i64_const(&mut self.code, size as i64);
            self.runtime.call(&mut self.code, "list_view");
        }
        emit_local_tee(&mut self.code, packed);
        self.code.push(0xa7);
        emit_local_set(&mut self.code, pos);
        emit_local_get(&mut self.code, packed);
        emit_i64_const(&mut self.code, 32);
        self.code.extend_from_slice(&[0x88, 0xa7]);
        emit_local_set(&mut self.code, count);
        self.code.extend_from_slice(&[0x02, 0x40, 0x03, 0x40]);
        emit_local_get(&mut self.code, count);
        self.code.extend_from_slice(&[0x45, 0x0d, 1]);
        if is_map {
            emit_local_get(&mut self.code, ENC_BUF);
            emit_local_get(&mut self.code, pos);
            emit_load_op(&mut self.code, 0x29, 3, 0);
            self.runtime.call(&mut self.code, "json_append_escaped");
            self.text(":");
            emit_local_get(&mut self.code, ENC_VAL);
            emit_local_get(&mut self.code, pos);
            emit_load_op(&mut self.code, 0x29, 3, 0);
            emit_i64_const(&mut self.code, 2);
            self.runtime.call(&mut self.code, "table_lookup");
            self.code.push(0xa7);
            emit_local_set(&mut self.code, value);
            self.field(elem, value, 0);
        } else {
            self.field(elem, pos, 0);
        }
        emit_local_get(&mut self.code, pos);
        emit_i32_const(&mut self.code, size as i32);
        self.code.push(0x6a);
        emit_local_set(&mut self.code, pos);
        emit_local_get(&mut self.code, count);
        emit_i32_const(&mut self.code, 1);
        self.code.push(0x6b);
        emit_local_tee(&mut self.code, count);
        self.code.extend_from_slice(&[0x04, 0x40]);
        self.text(",");
        self.code.extend_from_slice(&[0x0b, 0x0c, 0, 0x0b, 0x0b]);
        self.text(if is_map { "}" } else { "]" });
    }
}

pub(super) fn build_encode(
    ty: &Type,
    structs: &HashMap<&str, &MirStruct>,
    enums: &HashMap<&str, &MirEnum>,
    runtime: &mut Runtime,
    types: &mut TypeRegistry,
    fuel: bool,
) -> DefinedFunc {
    let type_idx = types.intern(FuncSig {
        params: vec![ValType::I64, scalar_val_type(ty), ValType::I32],
        results: vec![],
    });
    let mut w = EncWriter {
        runtime,
        enums,
        code: Vec::new(),
    };
    let mut extra_locals = Vec::new();
    if fuel {
        emit_fuel_tick(&mut w.code);
    }
    emit_local_get(&mut w.code, ENC_DEPTH);
    emit_i32_const(&mut w.code, 129);
    w.code.push(0x4f);
    emit_trap_if(&mut w.code);
    match ty {
        Type::Bool => {
            emit_local_get(&mut w.code, ENC_VAL);
            w.code.extend_from_slice(&[0x04, 0x40]);
            w.text("true");
            w.code.push(0x05);
            w.text("false");
            w.code.push(0x0b);
        }
        Type::Str => {
            emit_local_get(&mut w.code, ENC_BUF);
            emit_local_get(&mut w.code, ENC_VAL);
            w.runtime.call(&mut w.code, "json_append_escaped");
        }
        Type::Enum(name) => {
            let def = enums[name.as_str()];
            for i in 0..def.variants.len() {
                emit_local_get(&mut w.code, ENC_VAL);
                emit_i32_const(&mut w.code, i as i32);
                w.code.extend_from_slice(&[0x46, 0x04, 0x40]);
                let lit = json_escape_lit(&def.json_variant_name(i));
                w.text(&lit);
                w.code.extend_from_slice(&[0x0f, 0x0b]);
            }
            w.code.push(0x00);
        }
        Type::F32 => {
            emit_local_get(&mut w.code, ENC_BUF);
            emit_local_get(&mut w.code, ENC_VAL);
            w.runtime.call(&mut w.code, "json_append_f32");
        }
        Type::F64 => {
            emit_local_get(&mut w.code, ENC_BUF);
            emit_local_get(&mut w.code, ENC_VAL);
            w.runtime.call(&mut w.code, "json_append_f64");
        }
        Type::Option(inner) => {
            emit_local_get(&mut w.code, ENC_VAL);
            emit_load_op(&mut w.code, 0x2d, 0, 0);
            w.code.extend_from_slice(&[0x04, 0x40]);
            w.field(inner, ENC_VAL, payload_offset(inner, structs, enums));
            w.code.push(0x05);
            w.text("null");
            w.code.push(0x0b);
        }
        Type::List(inner) | Type::Map(_, inner) => {
            extra_locals = vec![ValType::I64, ValType::I32, ValType::I32, ValType::I32];
            if matches!(ty, Type::Map(..)) {
                w.sequence(inner, 8, true);
            } else {
                w.sequence(inner, type_layout(inner, structs, enums).0, false);
            }
        }
        Type::Struct(name) => {
            let sd = structs[name.as_str()];
            w.text("{");
            for (i, (fname, fty)) in sd.fields.iter().enumerate() {
                let wire = sd
                    .field_json
                    .get(i)
                    .map(|fj| fj.wire_name.as_str())
                    .unwrap_or(fname.as_str());
                let prefix = if i == 0 {
                    format!("{}:", json_escape_lit(wire))
                } else {
                    format!(",{}:", json_escape_lit(wire))
                };
                w.text(&prefix);
                w.field(fty, ENC_VAL, struct_field_offset(name, i, structs, enums));
            }
            w.text("}");
        }
        _ => {
            emit_local_get(&mut w.code, ENC_BUF);
            emit_local_get(&mut w.code, ENC_VAL);
            let unsigned = is_unsigned_int(ty);
            if scalar_val_type(ty) == ValType::I32 {
                w.code.push(if unsigned { 0xad } else { 0xac });
            }
            w.runtime.call(&mut w.code, if unsigned { "append_unsigned" } else { "append_signed" });
        }
    }
    DefinedFunc {
        type_idx,
        extra_locals,
        body: w.code,
    }
}

fn emit_fmt_leaf_err(code: &mut Vec<u8>, runtime: &mut Runtime, err_l: u32) {
    emit_local_tee(code, err_l);
    emit_i64_const(code, 0);
    code.extend_from_slice(&[0x52, 0x04, 0x40]);
    emit_local_get(code, DEC_PATH);
    emit_local_get(code, err_l);
    runtime.call(code, "rt_json_fmt_err");
    code.extend_from_slice(&[0x0f, 0x0b]);
}

fn emit_wasm_default(
    code: &mut Vec<u8>,
    runtime: &mut Runtime,
    structs: &HashMap<&str, &MirStruct>,
    enums: &HashMap<&str, &MirEnum>,
    extra_locals: &mut Vec<ValType>,
    ty: &Type,
    def: &MirJsonDefault,
    dst_local: u32,
    dst_offset: u32,
) {
    match def {
        MirJsonDefault::Int(n) => {
            emit_local_get(code, dst_local);
            match ty {
                Type::I8 | Type::U8 | Type::I16 | Type::U16 | Type::I32 | Type::U32 => {
                    emit_i32_const(code, *n as i32);
                }
                Type::F32 => emit_f32_const(code, *n as f32),
                Type::F64 => emit_f64_const(code, *n as f64),
                _ => emit_i64_const(code, *n as i64),
            }
            emit_store_scalar_at(code, ty, dst_offset);
        }
        MirJsonDefault::Float(x) => {
            emit_local_get(code, dst_local);
            if *ty == Type::F32 {
                emit_f32_const(code, *x as f32);
            } else {
                emit_f64_const(code, *x);
            }
            emit_store_scalar_at(code, ty, dst_offset);
        }
        MirJsonDefault::Bool(b) => {
            emit_local_get(code, dst_local);
            emit_i32_const(code, i32::from(*b));
            emit_store_op(code, 0x3a, 0, dst_offset);
        }
        MirJsonDefault::Str(s) => {
            emit_local_get(code, dst_local);
            runtime.literal(code, s);
            emit_store_op(code, 0x37, 3, dst_offset);
        }
        MirJsonDefault::Enum(_, vi) => {
            emit_local_get(code, dst_local);
            emit_i32_const(code, *vi as i32);
            emit_store_op(code, 0x36, 2, dst_offset);
        }
        MirJsonDefault::None => {
            emit_local_get(code, dst_local);
            emit_i32_const(code, 0);
            emit_store_op(code, 0x3a, 0, dst_offset);
        }
        MirJsonDefault::Some(inner_def) => {
            let Type::Option(inner) = ty else { return };
            emit_local_get(code, dst_local);
            emit_i32_const(code, 1);
            emit_store_op(code, 0x3a, 0, dst_offset);
            let poff = dst_offset + payload_offset(inner, structs, enums);
            emit_wasm_default(code, runtime, structs, enums, extra_locals, inner, inner_def, dst_local, poff);
        }
        MirJsonDefault::List(items) => {
            let Type::List(inner) = ty else { return };
            let size = type_layout(inner, structs, enums).0 as i64;
            let shared = i32::from(runtime.growing.contains(inner));
            if items.is_empty() {
                emit_local_get(code, dst_local);
                emit_i64_const(code, size);
                emit_i32_const(code, shared);
                runtime.call(code, "rt_json_empty_list");
                emit_store_op(code, 0x37, 3, dst_offset);
                return;
            }
            let buf_l = 5 + extra_locals.len() as u32;
            extra_locals.push(ValType::I64);
            let slot_l = 5 + extra_locals.len() as u32;
            extra_locals.push(ValType::I32);
            emit_i64_const(code, (items.len() as i64 * size).max(16));
            runtime.call(code, "buffer");
            emit_local_set(code, buf_l);
            for item in items {
                emit_local_get(code, buf_l);
                emit_i64_const(code, size);
                runtime.call(code, "list_append");
                code.push(0xa7);
                emit_local_set(code, slot_l);
                emit_wasm_default(code, runtime, structs, enums, extra_locals, inner, item, slot_l, 0);
            }
            emit_local_get(code, dst_local);
            emit_local_get(code, buf_l);
            emit_i64_const(code, size);
            emit_i32_const(code, shared);
            runtime.call(code, "rt_json_finish_list");
            emit_store_op(code, 0x37, 3, dst_offset);
        }
        MirJsonDefault::Map(entries) => {
            let Type::Map(_, val) = ty else { return };
            let vsize = type_layout(val, structs, enums).0 as i64;
            let tbl_l = 5 + extra_locals.len() as u32;
            extra_locals.push(ValType::I64);
            runtime.call(code, "table_new");
            emit_local_set(code, tbl_l);
            if !entries.is_empty() {
                let slot_l = 5 + extra_locals.len() as u32;
                extra_locals.push(ValType::I32);
                for (k, v_def) in entries {
                    emit_local_get(code, tbl_l);
                    runtime.literal(code, k);
                    emit_i64_const(code, 2);
                    emit_i64_const(code, vsize);
                    runtime.call(code, "table_insert");
                    code.push(0xa7);
                    emit_local_set(code, slot_l);
                    emit_wasm_default(code, runtime, structs, enums, extra_locals, val, v_def, slot_l, 0);
                }
            }
            emit_local_get(code, dst_local);
            emit_local_get(code, tbl_l);
            emit_store_op(code, 0x37, 3, dst_offset);
        }
    }
}

pub(super) fn build_decode(
    ty: &Type,
    structs: &HashMap<&str, &MirStruct>,
    enums: &HashMap<&str, &MirEnum>,
    func_indices: &HashMap<String, u32>,
    runtime: &mut Runtime,
    types: &mut TypeRegistry,
    fuel: bool,
) -> DefinedFunc {
    let type_idx = types.intern(FuncSig {
        params: vec![ValType::I64, ValType::I32, ValType::I32, ValType::I32, ValType::I64],
        results: vec![ValType::I64],
    });
    let mut code = Vec::new();
    let mut extra_locals = Vec::new();
    if fuel {
        emit_fuel_tick(&mut code);
    }
    emit_local_get(&mut code, DEC_DEPTH);
    emit_i32_const(&mut code, 129);
    code.extend_from_slice(&[0x4f, 0x04, 0x40]);
    emit_local_get(&mut code, DEC_PATH);
    runtime.literal(&mut code, "json depth limit exceeded");
    runtime.call(&mut code, "rt_json_fmt_err");
    code.extend_from_slice(&[0x0f, 0x0b]);

    match ty {
        Type::Str | Type::Bool | Type::F32 | Type::F64 => {
            let err_l = 5;
            extra_locals.push(ValType::I64);
            emit_local_get(&mut code, DEC_STR);
            emit_local_get(&mut code, DEC_POS);
            code.push(0xad);
            emit_local_get(&mut code, DEC_OUT);
            code.push(0xad);
            emit_local_get(&mut code, DEC_DEPTH);
            code.push(0xac);
            runtime.call(
                &mut code,
                match ty {
                    Type::Str => "rt_json_dec_str",
                    Type::Bool => "rt_json_dec_bool",
                    Type::F32 => "rt_json_dec_f32",
                    _ => "rt_json_dec_f64",
                },
            );
            emit_fmt_leaf_err(&mut code, runtime, err_l);
            emit_i64_const(&mut code, 0);
        }
        Type::I8 | Type::I16 | Type::I32 | Type::I64 => {
            let err_l = 5;
            extra_locals.push(ValType::I64);
            let (lo, hi, width): (i64, i64, i64) = match ty {
                Type::I8 => (-128, 127, 1),
                Type::I16 => (-32768, 32767, 2),
                Type::I32 => (-2147483648, 2147483647, 4),
                _ => (i64::MIN, i64::MAX, 8),
            };
            emit_local_get(&mut code, DEC_STR);
            emit_local_get(&mut code, DEC_POS);
            code.push(0xad);
            emit_local_get(&mut code, DEC_OUT);
            code.push(0xad);
            emit_i64_const(&mut code, lo);
            emit_i64_const(&mut code, hi);
            emit_i64_const(&mut code, width);
            emit_local_get(&mut code, DEC_DEPTH);
            code.push(0xac);
            runtime.call(&mut code, "rt_json_dec_i64");
            emit_fmt_leaf_err(&mut code, runtime, err_l);
            emit_i64_const(&mut code, 0);
        }
        Type::U8 | Type::U16 | Type::U32 | Type::U64 => {
            let err_l = 5;
            extra_locals.push(ValType::I64);
            let (hi, width): (i64, i64) = match ty {
                Type::U8 => (255, 1),
                Type::U16 => (65535, 2),
                Type::U32 => (4294967295, 4),
                _ => (-1, 8),
            };
            emit_local_get(&mut code, DEC_STR);
            emit_local_get(&mut code, DEC_POS);
            code.push(0xad);
            emit_local_get(&mut code, DEC_OUT);
            code.push(0xad);
            emit_i64_const(&mut code, hi);
            emit_i64_const(&mut code, width);
            emit_local_get(&mut code, DEC_DEPTH);
            code.push(0xac);
            runtime.call(&mut code, "rt_json_dec_u64");
            emit_fmt_leaf_err(&mut code, runtime, err_l);
            emit_i64_const(&mut code, 0);
        }
        Type::Enum(name) => {
            let (err_l, slot_l, str_l) = (5, 6, 7);
            extra_locals.extend_from_slice(&[ValType::I64, ValType::I64, ValType::I64]);
            let ed = enums[name.as_str()];
            emit_i64_const(&mut code, 8);
            runtime.call(&mut code, "rt_json_alloc_zero");
            emit_local_set(&mut code, slot_l);
            emit_local_get(&mut code, DEC_STR);
            emit_local_get(&mut code, DEC_POS);
            code.push(0xad);
            emit_local_get(&mut code, slot_l);
            emit_local_get(&mut code, DEC_DEPTH);
            code.push(0xac);
            runtime.call(&mut code, "rt_json_dec_str");
            emit_fmt_leaf_err(&mut code, runtime, err_l);
            emit_local_get(&mut code, slot_l);
            code.push(0xa7);
            emit_load_op(&mut code, 0x29, 3, 0);
            emit_local_set(&mut code, str_l);
            for i in 0..ed.variants.len() {
                let wire = ed.json_variant_name(i);
                emit_local_get(&mut code, str_l);
                runtime.literal(&mut code, &wire);
                runtime.call(&mut code, "text_equal");
                code.extend_from_slice(&[0x04, 0x40]);
                emit_local_get(&mut code, DEC_OUT);
                emit_i32_const(&mut code, i as i32);
                emit_store_op(&mut code, 0x36, 2, 0);
                emit_i64_const(&mut code, 0);
                code.extend_from_slice(&[0x0f, 0x0b]);
            }
            emit_local_get(&mut code, DEC_PATH);
            emit_local_get(&mut code, str_l);
            runtime.call(&mut code, "rt_json_err_enum");
        }
        Type::Option(inner) => {
            let err_l = 5;
            extra_locals.push(ValType::I64);
            emit_local_get(&mut code, DEC_STR);
            emit_local_get(&mut code, DEC_POS);
            code.push(0xad);
            runtime.call(&mut code, "rt_json_dec_null");
            code.extend_from_slice(&[0x04, 0x40]);
            emit_local_get(&mut code, DEC_OUT);
            emit_i32_const(&mut code, 0);
            emit_store_op(&mut code, 0x3a, 0, 0);
            emit_i64_const(&mut code, 0);
            code.extend_from_slice(&[0x0f, 0x0b]);

            emit_local_get(&mut code, DEC_STR);
            emit_local_get(&mut code, DEC_POS);
            emit_local_get(&mut code, DEC_OUT);
            emit_i32_const(&mut code, payload_offset(inner, structs, enums) as i32);
            code.push(0x6a);
            emit_local_get(&mut code, DEC_DEPTH);
            emit_i32_const(&mut code, 1);
            code.push(0x6a);
            emit_local_get(&mut code, DEC_PATH);
            emit_call(&mut code, runtime.request(Helper::JsonDecode((**inner).clone())));
            emit_local_tee(&mut code, err_l);
            emit_i64_const(&mut code, 0);
            code.extend_from_slice(&[0x52, 0x04, 0x40]);
            emit_local_get(&mut code, err_l);
            code.extend_from_slice(&[0x0f, 0x0b]);
            emit_local_get(&mut code, DEC_OUT);
            emit_i32_const(&mut code, 1);
            emit_store_op(&mut code, 0x3a, 0, 0);
            emit_i64_const(&mut code, 0);
        }
        Type::List(inner) => {
            let (buf_l, st_l, slot_l, idx_l, mark_l) = (5, 6, 7, 8, 9);
            extra_locals.extend_from_slice(&[ValType::I64, ValType::I64, ValType::I32, ValType::I64, ValType::I64]);
            let size = type_layout(inner, structs, enums).0 as i64;
            emit_i64_const(&mut code, 64);
            runtime.call(&mut code, "buffer");
            emit_local_set(&mut code, buf_l);
            emit_local_get(&mut code, DEC_STR);
            emit_local_get(&mut code, DEC_POS);
            code.push(0xad);
            emit_local_get(&mut code, DEC_DEPTH);
            code.push(0xac);
            runtime.call(&mut code, "rt_json_arr_open");
            emit_local_tee(&mut code, st_l);
            emit_i64_const(&mut code, 1);
            code.extend_from_slice(&[0x56, 0x04, 0x40]);
            emit_local_get(&mut code, DEC_PATH);
            emit_local_get(&mut code, st_l);
            runtime.call(&mut code, "rt_json_fmt_err");
            code.extend_from_slice(&[0x0f, 0x0b]);
            emit_local_get(&mut code, st_l);
            emit_i64_const(&mut code, 1);
            code.extend_from_slice(&[0x51, 0x04, 0x40, 0x02, 0x40, 0x03, 0x40]);
            emit_local_get(&mut code, buf_l);
            emit_i64_const(&mut code, size);
            runtime.call(&mut code, "list_append");
            code.push(0xa7);
            emit_local_set(&mut code, slot_l);
            emit_local_get(&mut code, DEC_PATH);
            emit_local_get(&mut code, idx_l);
            runtime.call(&mut code, "rt_json_path_push_index");
            emit_local_set(&mut code, mark_l);
            emit_local_get(&mut code, idx_l);
            emit_i64_const(&mut code, 1);
            code.push(0x7c);
            emit_local_set(&mut code, idx_l);
            emit_local_get(&mut code, DEC_STR);
            emit_local_get(&mut code, DEC_POS);
            emit_local_get(&mut code, slot_l);
            emit_local_get(&mut code, DEC_DEPTH);
            emit_i32_const(&mut code, 1);
            code.push(0x6a);
            emit_local_get(&mut code, DEC_PATH);
            emit_call(&mut code, runtime.request(Helper::JsonDecode((**inner).clone())));
            emit_local_set(&mut code, st_l);
            emit_local_get(&mut code, DEC_PATH);
            emit_local_get(&mut code, mark_l);
            runtime.call(&mut code, "rt_json_path_pop");
            emit_local_get(&mut code, st_l);
            emit_i64_const(&mut code, 0);
            code.extend_from_slice(&[0x52, 0x04, 0x40]);
            emit_local_get(&mut code, st_l);
            code.extend_from_slice(&[0x0f, 0x0b]);
            emit_local_get(&mut code, DEC_STR);
            emit_local_get(&mut code, DEC_POS);
            code.push(0xad);
            runtime.call(&mut code, "rt_json_arr_sep");
            emit_local_tee(&mut code, st_l);
            emit_i64_const(&mut code, 1);
            code.extend_from_slice(&[0x51, 0x0d, 0]);
            emit_local_get(&mut code, st_l);
            code.extend_from_slice(&[0x50, 0x0d, 1]);
            emit_local_get(&mut code, DEC_PATH);
            emit_local_get(&mut code, st_l);
            runtime.call(&mut code, "rt_json_fmt_err");
            code.extend_from_slice(&[0x0f, 0x0b, 0x0b, 0x0b]);
            emit_local_get(&mut code, DEC_OUT);
            emit_local_get(&mut code, buf_l);
            emit_i64_const(&mut code, size);
            emit_i32_const(&mut code, i32::from(runtime.growing.contains(inner)));
            runtime.call(&mut code, "rt_json_finish_list");
            emit_store_op(&mut code, 0x37, 3, 0);
            emit_i64_const(&mut code, 0);
        }
        Type::Map(_, val) => {
            let (tbl_l, st_l, kptr_l, slot_l, key_l, mark_l) = (5, 6, 7, 8, 9, 10);
            extra_locals.extend_from_slice(&[
                ValType::I64,
                ValType::I64,
                ValType::I64,
                ValType::I32,
                ValType::I64,
                ValType::I64,
            ]);
            let vsize = type_layout(val, structs, enums).0 as i64;
            runtime.call(&mut code, "table_new");
            emit_local_set(&mut code, tbl_l);
            emit_i64_const(&mut code, 8);
            runtime.call(&mut code, "rt_json_alloc_zero");
            emit_local_set(&mut code, kptr_l);
            emit_local_get(&mut code, DEC_STR);
            emit_local_get(&mut code, DEC_POS);
            code.push(0xad);
            emit_local_get(&mut code, DEC_DEPTH);
            code.push(0xac);
            runtime.call(&mut code, "rt_json_obj_open");
            emit_local_tee(&mut code, st_l);
            emit_i64_const(&mut code, 1);
            code.extend_from_slice(&[0x56, 0x04, 0x40]);
            emit_local_get(&mut code, DEC_PATH);
            emit_local_get(&mut code, st_l);
            runtime.call(&mut code, "rt_json_fmt_err");
            code.extend_from_slice(&[0x0f, 0x0b]);
            emit_local_get(&mut code, st_l);
            emit_i64_const(&mut code, 1);
            code.extend_from_slice(&[0x51, 0x04, 0x40, 0x02, 0x40, 0x03, 0x40]);
            emit_local_get(&mut code, DEC_STR);
            emit_local_get(&mut code, DEC_POS);
            code.push(0xad);
            emit_local_get(&mut code, kptr_l);
            runtime.call(&mut code, "rt_json_obj_key");
            emit_fmt_leaf_err(&mut code, runtime, st_l);
            emit_local_get(&mut code, kptr_l);
            code.push(0xa7);
            emit_load_op(&mut code, 0x29, 3, 0);
            emit_local_set(&mut code, key_l);
            emit_local_get(&mut code, tbl_l);
            emit_local_get(&mut code, key_l);
            emit_i64_const(&mut code, 2);
            emit_i64_const(&mut code, vsize);
            runtime.call(&mut code, "table_insert");
            code.push(0xa7);
            emit_local_set(&mut code, slot_l);
            emit_local_get(&mut code, DEC_PATH);
            emit_local_get(&mut code, key_l);
            runtime.call(&mut code, "rt_json_path_push_field");
            emit_local_set(&mut code, mark_l);
            emit_local_get(&mut code, DEC_STR);
            emit_local_get(&mut code, DEC_POS);
            emit_local_get(&mut code, slot_l);
            emit_local_get(&mut code, DEC_DEPTH);
            emit_i32_const(&mut code, 1);
            code.push(0x6a);
            emit_local_get(&mut code, DEC_PATH);
            emit_call(&mut code, runtime.request(Helper::JsonDecode((**val).clone())));
            emit_local_set(&mut code, st_l);
            emit_local_get(&mut code, DEC_PATH);
            emit_local_get(&mut code, mark_l);
            runtime.call(&mut code, "rt_json_path_pop");
            emit_local_get(&mut code, st_l);
            emit_i64_const(&mut code, 0);
            code.extend_from_slice(&[0x52, 0x04, 0x40]);
            emit_local_get(&mut code, st_l);
            code.extend_from_slice(&[0x0f, 0x0b]);
            emit_local_get(&mut code, DEC_STR);
            emit_local_get(&mut code, DEC_POS);
            code.push(0xad);
            runtime.call(&mut code, "rt_json_obj_sep");
            emit_local_tee(&mut code, st_l);
            emit_i64_const(&mut code, 1);
            code.extend_from_slice(&[0x51, 0x0d, 0]);
            emit_local_get(&mut code, st_l);
            code.extend_from_slice(&[0x50, 0x0d, 1]);
            emit_local_get(&mut code, DEC_PATH);
            emit_local_get(&mut code, st_l);
            runtime.call(&mut code, "rt_json_fmt_err");
            code.extend_from_slice(&[0x0f, 0x0b, 0x0b, 0x0b]);
            emit_local_get(&mut code, DEC_OUT);
            emit_local_get(&mut code, tbl_l);
            emit_store_op(&mut code, 0x37, 3, 0);
            emit_i64_const(&mut code, 0);
        }
        Type::Struct(name) => {
            let (seen_l, st_l, kptr_l, key_l, mark_l) = (5, 6, 7, 8, 9);
            extra_locals.extend_from_slice(&[
                ValType::I32,
                ValType::I64,
                ValType::I64,
                ValType::I64,
                ValType::I64,
            ]);
            let sd = structs[name.as_str()];
            let fields = &sd.fields;
            let seen_bytes = align_up(fields.len() as u32, 8);
            emit_i64_const(&mut code, (seen_bytes + 8) as i64);
            runtime.call(&mut code, "rt_json_alloc_zero");
            emit_local_tee(&mut code, kptr_l);
            code.push(0xa7);
            emit_local_set(&mut code, seen_l);
            emit_local_get(&mut code, kptr_l);
            emit_i64_const(&mut code, seen_bytes as i64);
            code.push(0x7c);
            emit_local_set(&mut code, kptr_l);

            emit_local_get(&mut code, DEC_STR);
            emit_local_get(&mut code, DEC_POS);
            code.push(0xad);
            emit_local_get(&mut code, DEC_DEPTH);
            code.push(0xac);
            runtime.call(&mut code, "rt_json_obj_open");
            emit_local_tee(&mut code, st_l);
            emit_i64_const(&mut code, 1);
            code.extend_from_slice(&[0x56, 0x04, 0x40]);
            emit_local_get(&mut code, DEC_PATH);
            emit_local_get(&mut code, st_l);
            runtime.call(&mut code, "rt_json_fmt_err");
            code.extend_from_slice(&[0x0f, 0x0b]);

            emit_local_get(&mut code, st_l);
            emit_i64_const(&mut code, 1);
            code.extend_from_slice(&[0x51, 0x04, 0x40, 0x02, 0x40, 0x03, 0x40]);
            emit_local_get(&mut code, DEC_STR);
            emit_local_get(&mut code, DEC_POS);
            code.push(0xad);
            emit_local_get(&mut code, kptr_l);
            runtime.call(&mut code, "rt_json_obj_key");
            emit_fmt_leaf_err(&mut code, runtime, st_l);
            emit_local_get(&mut code, kptr_l);
            code.push(0xa7);
            emit_load_op(&mut code, 0x29, 3, 0);
            emit_local_set(&mut code, key_l);

            code.extend_from_slice(&[0x02, 0x40]);
            for (i, (fname, fty)) in fields.iter().enumerate() {
                let wire = sd
                    .field_json
                    .get(i)
                    .map(|fj| fj.wire_name.as_str())
                    .unwrap_or(fname.as_str());
                emit_local_get(&mut code, key_l);
                runtime.literal(&mut code, wire);
                runtime.call(&mut code, "text_equal");
                code.extend_from_slice(&[0x04, 0x40]);
                emit_local_get(&mut code, DEC_PATH);
                runtime.literal(&mut code, wire);
                runtime.call(&mut code, "rt_json_path_push_field");
                emit_local_set(&mut code, mark_l);
                emit_local_get(&mut code, DEC_STR);
                emit_local_get(&mut code, DEC_POS);
                emit_local_get(&mut code, DEC_OUT);
                let foff = struct_field_offset(name, i, structs, enums);
                if foff != 0 {
                    emit_i32_const(&mut code, foff as i32);
                    code.push(0x6a);
                }
                emit_local_get(&mut code, DEC_DEPTH);
                emit_i32_const(&mut code, 1);
                code.push(0x6a);
                emit_local_get(&mut code, DEC_PATH);
                emit_call(&mut code, runtime.request(Helper::JsonDecode(fty.clone())));
                emit_local_set(&mut code, st_l);
                emit_local_get(&mut code, DEC_PATH);
                emit_local_get(&mut code, mark_l);
                runtime.call(&mut code, "rt_json_path_pop");
                emit_local_get(&mut code, st_l);
                emit_i64_const(&mut code, 0);
                code.extend_from_slice(&[0x52, 0x04, 0x40]);
                emit_local_get(&mut code, st_l);
                code.extend_from_slice(&[0x0f, 0x0b]);
                emit_local_get(&mut code, seen_l);
                emit_i32_const(&mut code, 1);
                emit_store_op(&mut code, 0x3a, 0, i as u32);
                code.extend_from_slice(&[0x0c, 1, 0x0b]);
            }
            emit_local_get(&mut code, DEC_STR);
            emit_local_get(&mut code, DEC_POS);
            code.push(0xad);
            emit_local_get(&mut code, DEC_DEPTH);
            emit_i32_const(&mut code, 1);
            code.push(0x6a);
            code.push(0xac);
            runtime.call(&mut code, "rt_json_skip_val");
            emit_fmt_leaf_err(&mut code, runtime, st_l);
            code.push(0x0b);

            emit_local_get(&mut code, DEC_STR);
            emit_local_get(&mut code, DEC_POS);
            code.push(0xad);
            runtime.call(&mut code, "rt_json_obj_sep");
            emit_local_tee(&mut code, st_l);
            emit_i64_const(&mut code, 1);
            code.extend_from_slice(&[0x51, 0x0d, 0]);
            emit_local_get(&mut code, st_l);
            code.extend_from_slice(&[0x50, 0x0d, 1]);
            emit_local_get(&mut code, DEC_PATH);
            emit_local_get(&mut code, st_l);
            runtime.call(&mut code, "rt_json_fmt_err");
            code.extend_from_slice(&[0x0f, 0x0b, 0x0b, 0x0b]);

            for (i, (fname, fty)) in fields.iter().enumerate() {
                let fj = sd.field_json.get(i);
                let wire = fj.map(|f| f.wire_name.as_str()).unwrap_or(fname.as_str());
                let def_opt = fj.and_then(|f| f.default.as_ref());
                let foff = struct_field_offset(name, i, structs, enums);
                emit_local_get(&mut code, seen_l);
                emit_load_op(&mut code, 0x2d, 0, i as u32);
                code.extend_from_slice(&[0x45, 0x04, 0x40]);
                if let Some(def_val) = def_opt {
                    emit_wasm_default(
                        &mut code,
                        runtime,
                        structs,
                        enums,
                        &mut extra_locals,
                        fty,
                        def_val,
                        DEC_OUT,
                        foff,
                    );
                } else if matches!(fty, Type::Option(_)) {
                    emit_local_get(&mut code, DEC_OUT);
                    emit_i32_const(&mut code, 0);
                    emit_store_op(&mut code, 0x3a, 0, foff);
                } else {
                    emit_local_get(&mut code, DEC_PATH);
                    runtime.literal(&mut code, wire);
                    runtime.call(&mut code, "rt_json_path_push_field");
                    emit_local_set(&mut code, mark_l);
                    emit_local_get(&mut code, DEC_PATH);
                    runtime.literal(&mut code, "missing required field");
                    runtime.call(&mut code, "rt_json_fmt_err");
                    emit_local_set(&mut code, st_l);
                    emit_local_get(&mut code, DEC_PATH);
                    emit_local_get(&mut code, mark_l);
                    runtime.call(&mut code, "rt_json_path_pop");
                    emit_local_get(&mut code, st_l);
                    code.push(0x0f);
                }
                code.push(0x0b);
            }
            if let Some(ref inv_fn) = sd.json_inv_fn {
                emit_local_get(&mut code, DEC_OUT);
                emit_call(&mut code, func_indices[inv_fn]);
                code.extend_from_slice(&[0x45, 0x04, 0x40]);
                emit_local_get(&mut code, DEC_PATH);
                runtime.literal(&mut code, &format!("invariant violated for {name}"));
                runtime.call(&mut code, "rt_json_fmt_err");
                code.extend_from_slice(&[0x0f, 0x0b]);
            }
            emit_i64_const(&mut code, 0);
        }
        _ => {
            emit_local_get(&mut code, DEC_PATH);
            runtime.literal(&mut code, "unsupported json_decode type");
            runtime.call(&mut code, "rt_json_fmt_err");
        }
    }

    DefinedFunc {
        type_idx,
        extra_locals,
        body: code,
    }
}
