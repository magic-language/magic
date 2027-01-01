use super::*;

impl FuncEmitter<'_> {
    pub(super) fn emit_text_op(&mut self, name: &str, args: &[MirExpr]) {
        if matches!(name, "int_to_str" | "to_str") {
            self.emit_text(args, false);
            return;
        }
        if name == "fmt_f64" {
            self.emit_expr(&args[0]);
            if args[0].ty == Type::F32 {
                self.code.push(0xbb);
            }
            self.emit_integer_as_i64(&args[1]);
            self.library_call("format_fixed");
            return;
        }
        for arg in args {
            self.emit_integer_as_i64(arg);
        }
        self.library_call(match name {
            "str_concat" => "text_join",
            "str_starts_with" => "text_prefix",
            "str_slice" => "text_slice",
            "str_find" => "text_find",
            "str_compare" => "text_compare",
            "str_trim" => "text_trim",
            "str_to_lower" => "text_to_lower",
            "str_to_upper" => "text_to_upper",
            "str_replace" => "text_replace",
            "str_repeat" => "text_repeat",
            "str_byte_at" => "text_byte",
            "str_find_byte" => "text_find_byte",
            "parse_i64" => "text_parse",
            "strbuf_new" => "buffer",
            "strbuf_push" => "append_text",
            "strbuf_push_i64" => "append_signed",
            "strbuf_push_byte" => "append_byte",
            "strbuf_to_str" => "snapshot",
            _ => unreachable!(),
        });
    }

    pub(super) fn emit_json_op(&mut self, name: &str, args: &[MirExpr], ret_ty: &Type) {
        match name {
            "json_valid" => {
                self.emit_expr(&args[0]);
                self.library_call("rt_json_valid");
            }
            "json_escape" => {
                self.emit_expr(&args[0]);
                self.library_call("rt_json_escape");
            }
            "json_parse_str" => {
                let dst = self.frame_pointer(ret_ty);
                self.emit_expr(&args[0]);
                emit_local_get(&mut self.code, dst);
                self.library_call("rt_json_parse_str");
                emit_local_get(&mut self.code, dst);
            }
            "json_encode" => {
                let buf = self.alloc_wasm_local(ValType::I64);
                emit_i64_const(&mut self.code, 64);
                self.library_call("buffer");
                emit_local_set(&mut self.code, buf);
                emit_local_get(&mut self.code, buf);
                self.emit_expr(&args[0]);
                emit_i32_const(&mut self.code, 0);
                emit_call(&mut self.code, self.runtime.request(Helper::JsonEncode(args[0].ty.clone())));
                emit_local_get(&mut self.code, buf);
                self.library_call("snapshot");
            }
            "json_decode" => {
                let Type::Result(ok_ty, _) = ret_ty else { unreachable!() };
                let dst = self.frame_pointer(ret_ty);
                let pos_ptr = self.frame_pointer(&Type::I64);
                let s_local = self.alloc_wasm_local(ValType::I64);
                let err_local = self.alloc_wasm_local(ValType::I64);
                let path_local = self.alloc_wasm_local(ValType::I64);
                self.emit_expr(&args[0]);
                emit_local_set(&mut self.code, s_local);
                emit_local_get(&mut self.code, pos_ptr);
                emit_i64_const(&mut self.code, 0);
                emit_store_op(&mut self.code, 0x37, 3, 0);
                emit_i64_const(&mut self.code, 64);
                self.library_call("buffer");
                emit_local_set(&mut self.code, path_local);
                emit_local_get(&mut self.code, s_local);
                emit_local_get(&mut self.code, pos_ptr);
                emit_local_get(&mut self.code, dst);
                let ok_off = payload_offset(ok_ty, self.structs, self.enums);
                if ok_off != 0 {
                    emit_i32_const(&mut self.code, ok_off as i32);
                    self.code.push(0x6a);
                }
                emit_i32_const(&mut self.code, 0);
                emit_local_get(&mut self.code, path_local);
                emit_call(&mut self.code, self.runtime.request(Helper::JsonDecode((**ok_ty).clone())));
                emit_local_tee(&mut self.code, err_local);
                self.code.extend_from_slice(&[0x50, 0x04, 0x40]);
                emit_local_get(&mut self.code, s_local);
                emit_local_get(&mut self.code, pos_ptr);
                emit_load_op(&mut self.code, 0x29, 3, 0);
                self.library_call("rt_json_check_eof");
                emit_local_set(&mut self.code, err_local);
                self.code.push(0x0b);
                emit_local_get(&mut self.code, err_local);
                self.code.extend_from_slice(&[0x50, 0x04, 0x40]);
                emit_local_get(&mut self.code, dst);
                emit_i32_const(&mut self.code, 1);
                emit_store_op(&mut self.code, 0x3a, 0, 0);
                self.code.push(0x05);
                emit_local_get(&mut self.code, dst);
                emit_i32_const(&mut self.code, 0);
                emit_store_op(&mut self.code, 0x3a, 0, 0);
                emit_local_get(&mut self.code, dst);
                emit_local_get(&mut self.code, err_local);
                emit_store_op(&mut self.code, 0x37, 3, payload_offset(&Type::Str, self.structs, self.enums));
                self.code.push(0x0b);
                emit_local_get(&mut self.code, dst);
            }
            "json_array_items" => {
                let dst = self.frame_pointer(ret_ty);
                self.emit_expr(&args[0]);
                emit_i32_const(&mut self.code, i32::from(self.runtime.growing.contains(&Type::Str)));
                emit_local_get(&mut self.code, dst);
                self.library_call("rt_json_array_items");
                emit_local_get(&mut self.code, dst);
            }
            "json_get_str" | "json_get_i64" | "json_get_bool" | "json_get_raw" => {
                let dst = self.frame_pointer(ret_ty);
                self.emit_expr(&args[0]);
                self.emit_expr(&args[1]);
                emit_local_get(&mut self.code, dst);
                self.library_call(match name {
                    "json_get_str" => "rt_json_get_str",
                    "json_get_i64" => "rt_json_get_i64",
                    "json_get_bool" => "rt_json_get_bool",
                    "json_get_raw" => "rt_json_get_raw",
                    _ => unreachable!(),
                });
                emit_local_get(&mut self.code, dst);
            }
            _ => unreachable!(),
        }
    }

    pub(super) fn emit_crypto_op(&mut self, name: &str, args: &[MirExpr], ret_ty: &Type) {
        let shared_u8 = i32::from(self.runtime.growing.contains(&Type::U8));
        match name {
            "sha256_bytes" => {
                self.emit_expr(&args[0]);
                emit_i32_const(&mut self.code, shared_u8);
                self.library_call("rt_sha256_bytes");
            }
            "sha256_hex" => {
                self.emit_expr(&args[0]);
                self.library_call("rt_sha256_hex");
            }
            "hmac_sha256" => {
                self.emit_expr(&args[0]);
                self.emit_expr(&args[1]);
                emit_i32_const(&mut self.code, shared_u8);
                self.library_call("rt_hmac_sha256");
            }
            "hmac_sha256_hex" => {
                self.emit_expr(&args[0]);
                self.emit_expr(&args[1]);
                self.library_call("rt_hmac_sha256_hex");
            }
            "const_time_eq" => {
                self.emit_expr(&args[0]);
                self.emit_expr(&args[1]);
                self.library_call("rt_const_time_eq");
            }
            "ed25519_public_key" => {
                let dst = self.frame_pointer(ret_ty);
                self.emit_expr(&args[0]);
                emit_i32_const(&mut self.code, shared_u8);
                emit_local_get(&mut self.code, dst);
                self.library_call("rt_ed25519_public_key");
                emit_local_get(&mut self.code, dst);
            }
            "ed25519_sign" => {
                let dst = self.frame_pointer(ret_ty);
                self.emit_expr(&args[0]);
                self.emit_expr(&args[1]);
                emit_i32_const(&mut self.code, shared_u8);
                emit_local_get(&mut self.code, dst);
                self.library_call("rt_ed25519_sign");
                emit_local_get(&mut self.code, dst);
            }
            "ed25519_verify" => {
                self.emit_expr(&args[0]);
                self.emit_expr(&args[1]);
                self.emit_expr(&args[2]);
                emit_i32_const(&mut self.code, shared_u8);
                self.library_call("rt_ed25519_verify");
            }
            "hex_encode" => {
                self.emit_expr(&args[0]);
                emit_i32_const(&mut self.code, shared_u8);
                self.library_call("rt_hex_encode");
            }
            "base64_encode" => {
                self.emit_expr(&args[0]);
                emit_i32_const(&mut self.code, shared_u8);
                self.library_call("rt_base64_encode");
            }
            "base64url_encode" => {
                self.emit_expr(&args[0]);
                emit_i32_const(&mut self.code, shared_u8);
                self.library_call("rt_base64url_encode");
            }
            "hex_decode" | "base64_decode" | "base64url_decode" => {
                let dst = self.frame_pointer(ret_ty);
                self.emit_expr(&args[0]);
                emit_i32_const(&mut self.code, shared_u8);
                emit_local_get(&mut self.code, dst);
                self.library_call(match name {
                    "hex_decode" => "rt_hex_decode",
                    "base64_decode" => "rt_base64_decode",
                    _ => "rt_base64url_decode",
                });
                emit_local_get(&mut self.code, dst);
            }
            "url_encode" => {
                self.emit_expr(&args[0]);
                self.library_call("rt_url_encode");
            }
            "url_decode" => {
                let dst = self.frame_pointer(ret_ty);
                self.emit_expr(&args[0]);
                emit_local_get(&mut self.code, dst);
                self.library_call("rt_url_decode");
                emit_local_get(&mut self.code, dst);
            }
            _ => unreachable!(),
        }
    }

    pub(super) fn emit_text(&mut self, parts: &[MirExpr], spaced: bool) {
        if let [part] = parts {
            if part.ty == Type::Str {
                self.emit_expr(part);
                return;
            }
        }
        let mut values = Vec::new();
        if spaced {
            for part in parts {
                let local = self.alloc_wasm_local(scalar_val_type(&part.ty));
                self.emit_value_arg(part);
                emit_local_set(&mut self.code, local);
                values.push(local);
            }
        }
        let buffer = self.alloc_wasm_local(ValType::I64);
        emit_i64_const(&mut self.code, 32);
        self.library_call("buffer");
        emit_local_set(&mut self.code, buffer);
        for (i, part) in parts.iter().enumerate() {
            if spaced && i != 0 {
                emit_local_get(&mut self.code, buffer);
                emit_i64_const(&mut self.code, 32);
                self.library_call("append_byte");
            }
            emit_local_get(&mut self.code, buffer);
            if spaced {
                emit_local_get(&mut self.code, values[i]);
            } else {
                self.emit_expr(part);
            }
            if part.ty == Type::Str {
                self.library_call("append_text");
            } else {
                emit_i32_const(&mut self.code, 0);
                emit_call(&mut self.code, self.runtime.request(Helper::Display(part.ty.clone())));
            }
        }
        emit_local_get(&mut self.code, buffer);
        self.library_call("snapshot");
    }
}

const BUFFER: u32 = 0;
const VALUE: u32 = 1;
const DEPTH: u32 = 2;

struct Writer<'a> {
    runtime: &'a mut Runtime,
    enums: &'a HashMap<&'a str, &'a MirEnum>,
    code: Vec<u8>,
}

impl Writer<'_> {
    fn text(&mut self, s: &str) {
        emit_local_get(&mut self.code, BUFFER);
        self.runtime.literal(&mut self.code, s);
        self.runtime.call(&mut self.code, "append_text");
    }

    fn child(&mut self, ty: &Type) {
        emit_local_get(&mut self.code, DEPTH);
        emit_i32_const(&mut self.code, 1);
        self.code.push(0x6a);
        emit_call(&mut self.code, self.runtime.request(Helper::Display(ty.clone())));
    }

    fn field(&mut self, ty: &Type, base: u32, offset: u32) {
        emit_local_get(&mut self.code, BUFFER);
        emit_local_get(&mut self.code, base);
        if is_mem_type(ty, self.enums) {
            emit_i32_const(&mut self.code, offset as i32);
            self.code.push(0x6a);
        } else {
            emit_load_scalar_at(&mut self.code, ty, offset);
        }
        self.child(ty);
    }

    fn pair(&mut self, pool: bool) {
        self.text(if pool { "<pool:" } else { "Id(" });
        for i in 0..2 {
            if i == 1 {
                self.text(if pool { "/" } else { "#" });
            }
            emit_local_get(&mut self.code, BUFFER);
            emit_local_get(&mut self.code, VALUE);
            if pool {
                emit_load_op(&mut self.code, 0x28, 2, 24 + 4 * i);
                self.code.push(0xad);
            } else if i == 0 {
                self.code.extend_from_slice(&[0xa7, 0xad]);
            } else {
                emit_i64_const(&mut self.code, 32);
                self.code.push(0x88);
            }
            self.runtime.call(&mut self.code, "append_unsigned");
        }
        self.text(if pool { ">" } else { ")" });
    }

    fn sequence(&mut self, elem: &Type, size: u32, key: Option<&Type>, is_set: bool, is_table: bool) {
        let (packed, pos, count, value) = (3, 4, 5, 6);
        self.text(if key.is_some() || is_set { "{" } else if is_table { "Table[" } else { "[" });
        emit_local_get(&mut self.code, VALUE);
        if let Some(k) = key {
            emit_i64_const(&mut self.code, collections::key_kind(k));
            emit_i64_const(&mut self.code, 8);
            self.runtime.call(&mut self.code, "table_keys");
        } else if is_set {
            emit_i64_const(&mut self.code, collections::key_kind(elem));
            emit_i64_const(&mut self.code, 8);
            self.runtime.call(&mut self.code, "set_items");
        } else if is_table || self.runtime.growing.contains(elem) {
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
        if let Some(k) = key {
            self.field(k, pos, 0);
            self.text(": ");
            emit_local_get(&mut self.code, VALUE);
            emit_local_get(&mut self.code, pos);
            emit_load_op(&mut self.code, 0x29, 3, 0);
            emit_i64_const(&mut self.code, collections::key_kind(k));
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
        self.text(", ");
        self.code.extend_from_slice(&[0x0b, 0x0c, 0, 0x0b, 0x0b]);
        self.text(if key.is_some() || is_set { "}" } else { "]" });
    }
}

pub(super) fn build(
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
    let mut w = Writer {
        runtime,
        enums,
        code: Vec::new(),
    };
    let mut extra_locals = Vec::new();
    if fuel {
        emit_fuel_tick(&mut w.code);
    }
    emit_local_get(&mut w.code, DEPTH);
    emit_i32_const(&mut w.code, DISPLAY_DEPTH_LIMIT as i32);
    w.code.push(0x4f);
    emit_trap_if(&mut w.code);
    match ty {
        Type::Void => w.text("void"),
        Type::Bool => {
            emit_local_get(&mut w.code, VALUE);
            w.code.extend_from_slice(&[0x04, 0x40]);
            w.text("true");
            w.code.push(0x05);
            w.text("false");
            w.code.push(0x0b);
        }
        Type::Pool(_) | Type::Id(_) => w.pair(matches!(ty, Type::Pool(_))),
        Type::Idx(_) => {
            w.text("Idx(");
            emit_local_get(&mut w.code, BUFFER);
            emit_local_get(&mut w.code, VALUE);
            w.code.push(0xad);
            w.runtime.call(&mut w.code, "append_unsigned");
            w.text(")");
        }
        Type::Simd(kind) => {
            let lane = kind.lane();
            let lane_size = lane.elem_byte_size() as u32;
            w.text("[");
            for i in 0..kind.lanes() as u32 {
                if i > 0 {
                    w.text(", ");
                }
                w.field(&lane, VALUE, i * lane_size);
            }
            w.text("]");
        }
        Type::ArenaRef(inner) => {
            if let Type::Struct(name) = inner.as_ref() {
                w.text("(");
                for (i, (_, field)) in structs[name.as_str()].fields.iter().enumerate() {
                    if i > 0 {
                        w.text(", ");
                    }
                    w.field(field, VALUE, struct_field_offset(name, i, structs, enums));
                }
                w.text(")");
            }
        }
        Type::Struct(name) => {
            w.text("(");
            for (i, (_, field)) in structs[name.as_str()].fields.iter().enumerate() {
                if i > 0 {
                    w.text(", ");
                }
                w.field(field, VALUE, struct_field_offset(name, i, structs, enums));
            }
            w.text(")");
        }
        Type::Enum(name) => {
            let def = enums[name.as_str()];
            let payload = def.has_payload();
            for (i, (variant, fields)) in def.variants.iter().enumerate() {
                emit_local_get(&mut w.code, VALUE);
                if payload {
                    emit_load_op(&mut w.code, 0x28, 2, 0);
                }
                emit_i32_const(&mut w.code, i as i32);
                w.code.extend_from_slice(&[0x46, 0x04, 0x40]);
                w.text(variant);
                if !fields.is_empty() {
                    w.text("(");
                    for (j, ty) in fields.iter().enumerate() {
                        if j > 0 { w.text(", "); }
                        let offset = enum_field_offset(name, i, j, structs, enums);
                        w.field(ty, VALUE, offset);
                    }
                    w.text(")");
                }
                w.code.extend_from_slice(&[0x0f, 0x0b]);
            }
            w.code.push(0x00);
        }
        Type::Option(inner) | Type::Result(inner, _) => {
            emit_local_get(&mut w.code, VALUE);
            emit_load_op(&mut w.code, 0x2d, 0, 0);
            w.code.extend_from_slice(&[0x04, 0x40]);
            w.text(if matches!(ty, Type::Result(..)) { "Ok(" } else { "Some(" });
            w.field(inner, VALUE, payload_offset(inner, structs, enums));
            w.text(")");
            w.code.push(0x05);
            if let Type::Result(_, err) = ty {
                w.text("Err(");
                w.field(err, VALUE, payload_offset(err, structs, enums));
                w.text(")");
            } else {
                w.text("None");
            }
            w.code.push(0x0b);
        }
        Type::List(inner) | Type::Map(_, inner) | Type::Set(inner) | Type::Table(inner) => {
            extra_locals = vec![ValType::I64, ValType::I32, ValType::I32, ValType::I32];
            if let Type::Map(k, _) = ty {
                w.sequence(inner, 8, Some(k), false, false);
            } else if matches!(ty, Type::Set(_)) {
                w.sequence(inner, 8, None, true, false);
            } else if matches!(ty, Type::Table(_)) {
                w.sequence(inner, type_layout(inner, structs, enums).0, None, false, true);
            } else {
                w.sequence(inner, type_layout(inner, structs, enums).0, None, false, false);
            }
        }
        _ => {
            emit_local_get(&mut w.code, BUFFER);
            emit_local_get(&mut w.code, VALUE);
            let append = match ty {
                Type::Str => "append_text",
                Type::StrBuf => {
                    w.runtime.call(&mut w.code, "snapshot");
                    "append_text"
                }
                Type::F32 => "append_f32",
                Type::F64 => "append_f64",
                _ => {
                    let unsigned = is_unsigned_int(ty);
                    if scalar_val_type(ty) == ValType::I32 {
                        w.code.push(if unsigned { 0xad } else { 0xac });
                    }
                    if unsigned { "append_unsigned" } else { "append_signed" }
                }
            };
            w.runtime.call(&mut w.code, append);
        }
    }
    DefinedFunc {
        type_idx,
        extra_locals,
        body: w.code,
    }
}
