use super::*;

impl FuncEmitter<'_> {
    fn kernel_arg(&mut self, expr: &MirExpr) -> u32 {
        let local = self.alloc_wasm_local(scalar_val_type(&expr.ty));
        self.emit_value_arg(expr);
        emit_local_set(&mut self.code, local);
        local
    }

    fn kernel_index(&mut self, expr: &MirExpr) -> u32 {
        let local = self.alloc_wasm_local(ValType::I64);
        self.emit_integer_as_i64(expr);
        emit_local_set(&mut self.code, local);
        local
    }

    pub(super) fn emit_span(&mut self, expr: &MirExpr, width: u32) {
        self.emit_expr(expr);
        self.normalize_span(&expr.ty, width);
    }

    fn normalize_span(&mut self, ty: &Type, width: u32) {
        if self.runtime.shared_list(ty) {
            emit_i64_const(&mut self.code, i64::from(width));
            self.library_call("list_view");
        }
    }

    fn emit_span_len(&mut self, span: u32) {
        emit_local_get(&mut self.code, span);
        emit_i64_const(&mut self.code, 32);
        self.code.push(0x88);
    }

    fn kernel_address(&mut self, args: &[MirExpr], width: u32, lanes: u32) -> u32 {
        let base = self.kernel_arg(&args[0]);
        let window = if let [_, lo, hi, _] = args {
            Some((self.kernel_index(lo), self.kernel_index(hi)))
        } else {
            None
        };
        let offset = self.kernel_index(args.last().unwrap());
        let span = self.alloc_wasm_local(ValType::I64);
        emit_local_get(&mut self.code, base);
        self.normalize_span(&args[0].ty, width);
        emit_local_set(&mut self.code, span);
        let len = self.alloc_wasm_local(ValType::I64);
        self.emit_span_len(span);
        emit_local_set(&mut self.code, len);
        if let Some((lo, hi)) = window {
            for local in [len, lo, hi] {
                emit_local_get(&mut self.code, local);
            }
            self.library_call("rt_view_check");
            emit_local_get(&mut self.code, hi);
            emit_local_get(&mut self.code, lo);
            self.code.push(0x7d);
            emit_local_set(&mut self.code, len);
        }
        emit_local_get(&mut self.code, len);
        emit_i64_const(&mut self.code, i64::from(lanes));
        self.code.push(0x54);
        emit_trap_if(&mut self.code);
        emit_local_get(&mut self.code, offset);
        emit_local_get(&mut self.code, len);
        emit_i64_const(&mut self.code, i64::from(lanes));
        self.code.extend_from_slice(&[0x7d, 0x56]);
        emit_trap_if(&mut self.code);

        emit_local_get(&mut self.code, span);
        self.code.push(0xa7);
        emit_local_get(&mut self.code, offset);
        if let Some((lo, _)) = window {
            emit_local_get(&mut self.code, lo);
            self.code.push(0x7c);
        }
        self.code.push(0xa7);
        emit_scale_by(&mut self.code, width);
        self.code.push(0x6a);
        let addr = self.alloc_wasm_local(ValType::I32);
        emit_local_set(&mut self.code, addr);
        addr
    }

    pub(super) fn emit_simd(&mut self, name: &str, args: &[MirExpr], ty: &Type) {
        if let Type::Mask(lanes) = args[0].ty {
            self.emit_expr(&args[0]);
            match name {
                "simd_movemask" => self.code.push(0xad),
                "simd_any" => self.code.extend_from_slice(&[0x45, 0x45]),
                "simd_all" => {
                    emit_i32_const(&mut self.code, (((1u64 << lanes) - 1) as u32) as i32);
                    self.code.push(0x46);
                }
                _ => unreachable!(),
            }
            return;
        }
        let (vector_ty, kind) = match (ty, &args[0].ty) {
            (ty @ Type::Simd(kind), _) | (_, ty @ Type::Simd(kind)) => (ty, *kind),
            _ => unreachable!(),
        };
        let lane = kind.lane();
        let lanes = kind.lanes() as u32;
        let width = lane.elem_byte_size() as u32;
        let size = lanes * width;

        match name {
            "simd_load" | "simd_load_window" => {
                let src = self.kernel_address(args, width, lanes);
                let dst = self.frame_pointer(vector_ty);
                emit_memcpy_const(&mut self.code, dst, src, size);
                emit_local_get(&mut self.code, dst);
            }
            "simd_store" | "simd_store_window" => {
                let src = self.kernel_arg(&args[0]);
                let dst = self.kernel_address(&args[1..], width, lanes);
                emit_memcpy_const(&mut self.code, dst, src, size);
            }
            "simd_extract" => {
                let src = self.kernel_arg(&args[0]);
                let index = self.kernel_index(&args[1]);
                emit_local_get(&mut self.code, index);
                emit_i64_const(&mut self.code, i64::from(lanes));
                self.code.push(0x5a);
                emit_trap_if(&mut self.code);
                emit_local_get(&mut self.code, src);
                emit_local_get(&mut self.code, index);
                self.code.push(0xa7);
                emit_scale_by(&mut self.code, width);
                self.code.push(0x6a);
                emit_load_scalar_at(&mut self.code, &lane, 0);
            }
            "simd_splat" => {
                let value = self.kernel_arg(&args[0]);
                let dst = self.frame_pointer(vector_ty);
                for i in 0..lanes {
                    emit_local_get(&mut self.code, dst);
                    emit_local_get(&mut self.code, value);
                    emit_store_scalar_at(&mut self.code, &lane, i * width);
                }
                emit_local_get(&mut self.code, dst);
            }
            _ => {
                let lhs = self.kernel_arg(&args[0]);
                let rhs = self.kernel_arg(&args[1]);
                let third = matches!(name, "simd_fma").then(|| self.kernel_arg(&args[2]));
                let comparison = matches!(name, "simd_eq" | "simd_lt");
                let dst = if comparison {
                    emit_i32_const(&mut self.code, 0);
                    None
                } else {
                    Some(self.frame_pointer(vector_ty))
                };
                let vt = scalar_val_type(&lane);
                let a = self.alloc_wasm_local(vt);
                let b = self.alloc_wasm_local(vt);
                let c = self.alloc_wasm_local(vt);
                let result = self.alloc_wasm_local(vt);
                for i in 0..lanes {
                    if let Some(dst) = dst {
                        emit_local_get(&mut self.code, dst);
                    }
                    for (src, local) in [(lhs, a), (rhs, b)] {
                        emit_local_get(&mut self.code, src);
                        emit_load_scalar_at(&mut self.code, &lane, i * width);
                        emit_local_tee(&mut self.code, local);
                    }
                    if let Some(third) = third {
                        emit_local_get(&mut self.code, third);
                        emit_load_scalar_at(&mut self.code, &lane, i * width);
                        emit_local_tee(&mut self.code, c);
                    }
                    self.emit_lane_op(name, &lane, a, b, c, result);
                    if dst.is_some() {
                        emit_store_scalar_at(&mut self.code, &lane, i * width);
                    } else {
                        emit_i32_const(&mut self.code, i as i32);
                        self.code.extend_from_slice(&[0x74, 0x72]);
                    }
                }
                if let Some(dst) = dst {
                    emit_local_get(&mut self.code, dst);
                }
            }
        }
    }

    fn emit_lane_op(&mut self, name: &str, lane: &Type, a: u32, b: u32, c: u32, result: u32) {
        let vt = scalar_val_type(lane);
        let (eq, lt) = match vt {
            ValType::I32 => (0x46, 0x49),
            ValType::I64 => (0x51, 0x53),
            ValType::F32 => (0x5b, 0x5d),
            ValType::F64 => (0x61, 0x63),
        };
        let float = matches!(vt, ValType::F32 | ValType::F64);
        let minmax = matches!(name, "simd_min" | "simd_max");
        match name {
            "simd_eq" => self.code.push(eq),
            "simd_lt" => self.code.push(lt),
            "simd_fma" => {
                emit_local_set(&mut self.code, c);
                emit_local_set(&mut self.code, b);
                emit_local_set(&mut self.code, a);
                for local in [a, b, c] {
                    emit_local_get(&mut self.code, local);
                    if vt == ValType::F32 {
                        self.code.push(0xbb);
                    }
                }
                self.library_call(if vt == ValType::F32 { "math_fma32" } else { "math_fma64" });
                if vt == ValType::F32 {
                    self.code.push(0xb6);
                }
                emit_local_tee(&mut self.code, result);
                if vt == ValType::F32 {
                    emit_f32_const(&mut self.code, f32::from_bits(0x7fc0_0000));
                } else {
                    emit_f64_const(&mut self.code, f64::from_bits(0x7ff8_0000_0000_0000));
                }
                emit_local_get(&mut self.code, result);
                emit_local_get(&mut self.code, result);
                self.code.extend_from_slice(&[eq, 0x1b]);
            }
            _ if float => {
                let opcode = match name {
                    "simd_add" => 0x92,
                    "simd_sub" => 0x93,
                    "simd_mul" => 0x94,
                    "simd_min" => 0x96,
                    "simd_max" => 0x97,
                    _ => unreachable!(),
                };
                self.code.push(opcode + if vt == ValType::F64 { 14 } else { 0 });
                if minmax {
                    for (test, alt) in [(a, b), (b, a)] {
                        emit_local_get(&mut self.code, alt);
                        emit_local_get(&mut self.code, test);
                        emit_local_get(&mut self.code, test);
                        self.code.extend_from_slice(&[eq, 0x1b]);
                    }
                }
                emit_local_tee(&mut self.code, result);
                if vt == ValType::F32 {
                    emit_f32_const(&mut self.code, f32::from_bits(0x7fc0_0000));
                } else {
                    emit_f64_const(&mut self.code, f64::from_bits(0x7ff8_0000_0000_0000));
                }
                emit_local_get(&mut self.code, result);
                emit_local_get(&mut self.code, result);
                self.code.extend_from_slice(&[eq, 0x1b]);
            }
            _ if minmax => {
                let (left, right) = if name == "simd_min" { (a, b) } else { (b, a) };
                emit_local_get(&mut self.code, left);
                emit_local_get(&mut self.code, right);
                self.code.extend_from_slice(&[lt, 0x1b]);
            }
            _ => {
                let op = match name {
                    "simd_add" => BinOp::Add,
                    "simd_sub" => BinOp::Sub,
                    "simd_mul" => BinOp::Mul,
                    _ => unreachable!(),
                };
                self.emit_integer_op(lane, op, Check::Runtime);
            }
        }
    }

    pub(super) fn emit_arena_object(&mut self, value: &MirExpr) {
        let src = self.kernel_arg(value);
        let (size, align) = type_layout(&value.ty, self.structs, self.enums);
        let dst = self.alloc_wasm_local(ValType::I32);
        emit_i32_const(&mut self.code, size as i32);
        emit_i32_const(&mut self.code, align as i32);
        emit_call(&mut self.code, self.arena_alloc_fn.unwrap());
        emit_local_set(&mut self.code, dst);
        emit_memcpy_const(&mut self.code, dst, src, size);
        emit_local_get(&mut self.code, dst);
    }

    pub(super) fn emit_arena_list(&mut self, ty: &Type, cap: &MirExpr) {
        let Type::List(elem) = ty else { unreachable!() };
        let (width, align) = type_layout(elem, self.structs, self.enums);
        let header = align_up(24, align);
        let cap = self.kernel_index(cap);
        let max_bytes = (i64::from(self.max_pages) * 65536).min(i64::from(i32::MAX));
        emit_local_get(&mut self.code, cap);
        emit_i64_const(&mut self.code, (max_bytes - i64::from(header)) / i64::from(width));
        self.code.push(0x56);
        emit_trap_if(&mut self.code);

        let bytes = self.alloc_wasm_local(ValType::I64);
        emit_local_get(&mut self.code, cap);
        emit_i64_const(&mut self.code, i64::from(width));
        self.code.push(0x7e);
        emit_local_tee(&mut self.code, bytes);
        emit_i64_const(&mut self.code, i64::from(header));
        self.code.extend_from_slice(&[0x7c, 0xa7]);
        emit_i32_const(&mut self.code, align.max(8) as i32);
        emit_call(&mut self.code, self.arena_alloc_fn.unwrap());

        let ptr = self.alloc_wasm_local(ValType::I32);
        emit_local_tee(&mut self.code, ptr);
        emit_i64_const(&mut self.code, 0);
        emit_store_scalar_at(&mut self.code, &Type::I64, 0);
        emit_local_get(&mut self.code, ptr);
        emit_local_get(&mut self.code, ptr);
        self.code.push(0xad);
        emit_i64_const(&mut self.code, i64::from(header));
        self.code.push(0x7c);
        emit_store_scalar_at(&mut self.code, &Type::I64, 8);
        emit_local_get(&mut self.code, ptr);
        emit_i64_const(&mut self.code, -1);
        emit_local_get(&mut self.code, bytes);
        self.code.push(0x7d);
        emit_store_scalar_at(&mut self.code, &Type::I64, 16);
        emit_local_get(&mut self.code, ptr);
        self.code.push(0xad);
    }
}

impl FuncEmitter<'_> {
    pub(super) fn emit_byte_view(&mut self, name: &str, args: &[MirExpr], ty: &Type) {
        match name {
            "view_len" => {
                let span = self.kernel_arg(&args[0]);
                self.emit_span_len(span);
            }
            "view_get" => {
                self.emit_slice_addr(&args[0], &args[1], &Type::U8, Check::Runtime);
                emit_load_scalar_at(&mut self.code, &Type::U8, 0);
            }
            "view_slice" | "text_view_slice" => {
                self.emit_expr(&args[0]);
                self.emit_integer_as_i64(&args[1]);
                self.emit_integer_as_i64(&args[2]);
                emit_i32_const(&mut self.code, i32::from(name == "text_view_slice"));
                self.library_call("rt_byte_view_slice");
            }
            "view_starts_with" | "view_ends_with" | "view_find_byte" => {
                self.emit_expr(&args[0]);
                if name == "view_find_byte" {
                    self.emit_integer_as_i64(&args[1]);
                    self.emit_integer_as_i64(&args[2]);
                    self.library_call("rt_byte_view_find");
                } else {
                    self.emit_expr(&args[1]);
                    self.library_call(if name == "view_starts_with" { "text_prefix" } else { "rt_byte_view_suffix" });
                }
            }
            "view_utf8" | "view_parse_i64" => {
                let dst = self.frame_pointer(ty);
                self.emit_expr(&args[0]);
                emit_local_get(&mut self.code, dst);
                self.library_call(if name == "view_utf8" { "rt_byte_view_utf8" } else { "rt_byte_view_parse" });
                emit_local_get(&mut self.code, dst);
            }
            "view_to_owned" | "text_view_to_owned" => {
                self.emit_expr(&args[0]);
                emit_i32_const(&mut self.code, i32::from(
                    name == "view_to_owned" && self.runtime.growing.contains(&Type::U8)
                ));
                self.library_call("rt_str_to_bytes");
            }
            "view_split_once" | "text_view_split_once" => {
                self.emit_view_split(name == "text_view_split_once", args, ty);
            }
            _ => unreachable!("unknown view operation {name}"),
        }
    }

    fn emit_view_split(&mut self, text: bool, args: &[MirExpr], ty: &Type) {
        let Type::Option(payload) = ty else { unreachable!() };
        let Type::Struct(tuple) = payload.as_ref() else { unreachable!() };
        let payload_start = payload_offset(payload, self.structs, self.enums);
        let second = struct_field_offset(tuple, 1, self.structs, self.enums);
        let view = self.kernel_arg(&args[0]);
        emit_local_get(&mut self.code, view);
        self.emit_integer_as_i64(&args[1]);
        emit_i32_const(&mut self.code, i32::from(text));
        self.library_call("rt_byte_view_split");
        let at = self.alloc_wasm_local(ValType::I64);
        emit_local_set(&mut self.code, at);
        let dst = self.frame_pointer(ty);
        let present = self.alloc_wasm_local(ValType::I32);
        emit_local_get(&mut self.code, dst);
        emit_local_get(&mut self.code, at);
        emit_i64_const(&mut self.code, 0);
        self.code.push(0x59);
        emit_local_tee(&mut self.code, present);
        emit_store_scalar_at(&mut self.code, &Type::Bool, 0);
        emit_local_get(&mut self.code, present);
        self.code.extend_from_slice(&[0x04, 0x40]);
        for (field, right) in [(payload_start, false), (payload_start + second, true)] {
            emit_local_get(&mut self.code, dst);
            emit_local_get(&mut self.code, view);
            if right {
                emit_local_get(&mut self.code, at);
                emit_i64_const(&mut self.code, 1);
                self.code.push(0x7c);
                self.emit_span_len(view);
            } else {
                emit_i64_const(&mut self.code, 0);
                emit_local_get(&mut self.code, at);
            }
            emit_i32_const(&mut self.code, 0);
            self.library_call("rt_byte_view_slice");
            emit_store_scalar_at(&mut self.code, &Type::I64, field);
        }
        self.code.push(0x0b);
        emit_local_get(&mut self.code, dst);
    }
}
