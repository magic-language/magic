use super::*;
use crate::ast;

fn register_encode(ctx: &CEmitCtx, ty: &CType) {
    if !ctx.json_encoded.borrow_mut().insert(ty.clone()) {
        return;
    }
    match ty {
        CType::Struct(name) => {
            for (_, field) in &ctx.structs[name.as_str()].fields {
                register_encode(ctx, &CType::from_mir(field));
            }
        }
        CType::Slice(inner) | CType::Option(inner) => register_encode(ctx, inner),
        CType::Map(_, v) => register_encode(ctx, v),
        _ => {}
    }
}

fn register_decode(ctx: &CEmitCtx, ty: &CType) {
    if !ctx.json_decoded.borrow_mut().insert(ty.clone()) {
        return;
    }
    match ty {
        CType::Struct(name) => {
            for (_, field) in &ctx.structs[name.as_str()].fields {
                register_decode(ctx, &CType::from_mir(field));
            }
        }
        CType::Slice(inner) | CType::Option(inner) => register_decode(ctx, inner),
        CType::Map(_, v) => register_decode(ctx, v),
        _ => {}
    }
}

pub(super) fn encode_call(ctx: &CEmitCtx, ty: &CType, expr: &str, buf: &str) -> String {
    ctx.uses_json.set(true);
    register_encode(ctx, ty);
    format!("mg_json_encode_{}(&{buf}, ({expr}), 0); ", ty.mangle())
}

pub(super) fn decode_call(ctx: &CEmitCtx, ty: &CType, text: &str, out: &str, err_var: &str) -> String {
    ctx.uses_json.set(true);
    register_decode(ctx, ty);
    let m = ty.mangle();
    format!(
        "mg_jdec {err_var}_jd = {{ 0 }}; yyjson_doc *{err_var}_doc = mg_json_read_text({text}); bool {err_var}_ok = false; if ({err_var}_doc) {{ {err_var}_ok = mg_json_decode_{m}(yyjson_doc_get_root({err_var}_doc), {out}, &{err_var}_jd, 0); yyjson_doc_free({err_var}_doc); }} else {{ size_t {err_var}_pos = 0; mg_json_diag_{m}((const uint8_t *)mg_str_ptr(&{text}), (size_t)mg_str_len({text}), &{err_var}_pos, &{err_var}_jd, 0); mg_jdec_set_err(&{err_var}_jd, \"invalid json\"); }} mg_jdec_finish(&{err_var}_jd); "
    )
}

fn literal(s: &str) -> String {
    format!("mg_json_push_bytes(out, {}, {}u);", fmt_c_str_lit_raw(s), s.len())
}

fn json_escape_lit(s: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for b in s.chars() {
        match b {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < '\u{20}' => {
                let c = c as usize;
                out.push_str("\\u00");
                out.push(HEX[c >> 4] as char);
                out.push(HEX[c & 0x0f] as char);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn emit_encode_body(c: &mut String, ctx: &CEmitCtx, ty: &CType) {
    let _ = writeln!(c, "    if (__builtin_expect(depth > MG_JSON_MAX_DEPTH, 0)) mg_panic(\"json depth limit exceeded\");");
    match ty {
        CType::I8 | CType::I16 | CType::I32 | CType::I64 => c.push_str("    mg_strbuf_push_i64(out, (int64_t)v);\n"),
        CType::U8 | CType::U16 | CType::U32 | CType::U64 => c.push_str("    mg_strbuf_push_u64(out, (uint64_t)v);\n"),
        CType::F32 | CType::F64 => {
            let _ = writeln!(c, "    mg_json_buf_push_float(out, (double)v, {});", *ty == CType::F32);
        }
        CType::Bool => {
            let _ = writeln!(c, "    if (v) {} else {}", literal("true"), literal("false"));
        }
        CType::Str => c.push_str("    mg_json_buf_push_escaped(out, v);\n"),
        CType::Enum(name) => {
            let ed = ctx.enums[name.as_str()];
            c.push_str("    switch (v) {\n");
            for idx in 0..ed.variants.len() {
                let wire = json_escape_lit(&ed.json_variant_name(idx));
                let _ = writeln!(c, "        case {idx}u: {} return;", literal(&wire));
            }
            c.push_str("        default: mg_panic(\"invalid enum tag\");\n    }\n");
        }
        CType::Option(inner) => {
            if matches!(**inner, CType::ArenaRef(_)) {
                let _ = writeln!(c, "    if (!v) {{ {} return; }}", literal("null"));
                let _ = writeln!(c, "    mg_json_encode_{}(out, v, depth + 1);", inner.mangle());
            } else {
                let _ = writeln!(c, "    if (!v.is_some) {{ {} return; }}", literal("null"));
                let _ = writeln!(c, "    mg_json_encode_{}(out, v.val, depth + 1);", inner.mangle());
            }
        }
        CType::Slice(inner) => {
            let _ = writeln!(c, "    {}", literal("["));
            let view = ctx.view(inner, "v");
            let _ = writeln!(c, "    for (int64_t i = 0; i < {view}.len; ++i) {{");
            let _ = writeln!(c, "        if (i) {}", literal(","));
            let _ = writeln!(c, "        mg_json_encode_{}(out, {view}.data[i], depth + 1);", inner.mangle());
            c.push_str("    }\n");
            let _ = writeln!(c, "    {}", literal("]"));
        }
        CType::Map(k, v) => {
            let km = k.mangle();
            let vm = v.mangle();
            let m = format!("{km}_{vm}");
            let _ = writeln!(c, "    mg_slice_{km} keys = mg_map_keys_{m}(v);");
            let keys = ctx.view(k, "keys");
            let _ = writeln!(c, "    if ({keys}.len > 1) qsort({keys}.data, (size_t){keys}.len, sizeof(mg_str), mg_json_str_cmp);");
            let _ = writeln!(c, "    {}", literal("{"));
            let _ = writeln!(c, "    for (int64_t i = 0; i < {keys}.len; ++i) {{");
            let _ = writeln!(c, "        if (i) {}", literal(","));
            let _ = writeln!(c, "        mg_json_buf_push_escaped(out, {keys}.data[i]);");
            let _ = writeln!(c, "        {}", literal(":"));
            let opt_ty = CType::Option(v.clone());
            let opt_decl = opt_ty.c_decl();
            let _ = writeln!(c, "        {opt_decl} mg_mv = mg_map_get_{m}(v, {keys}.data[i]);");
            let val_expr = if matches!(**v, CType::ArenaRef(_)) { "mg_mv" } else { "mg_mv.val" };
            let _ = writeln!(c, "        mg_json_encode_{vm}(out, {val_expr}, depth + 1);");
            if ctx.needs_rc(v) {
                let _ = writeln!(c, "        mg_release_opt_{vm}(mg_mv);");
            }
            let _ = writeln!(c, "    }}\n    mg_release_sl_{km}(keys);");
            let _ = writeln!(c, "    {}", literal("}"));
        }
        CType::Struct(name) => {
            let sd = ctx.structs[name.as_str()];
            let _ = writeln!(c, "    {}", literal("{"));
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
                let _ = writeln!(c, "    {}", literal(&prefix));
                let cft = CType::from_mir(fty);
                let _ = writeln!(c, "    mg_json_encode_{}(out, v.mg_f_{fname}, depth + 1);", cft.mangle());
            }
            let _ = writeln!(c, "    {}", literal("}"));
        }
        _ => {
            let _ = writeln!(c, "    (void)out; (void)v; (void)depth; mg_panic(\"unsupported json_encode type\");");
        }
    }
}

fn emit_c_default(
    c: &mut String,
    ctx: &CEmitCtx,
    ty: &CType,
    def: &MirJsonDefault,
    target: &str,
    uid: &mut usize,
) {
    match def {
        MirJsonDefault::Int(n) => {
            let expr = match ty {
                CType::I8 | CType::I16 | CType::I32 | CType::I64 => {
                    if *n == i64::MIN as i128 {
                        format!("({})INT64_MIN", ty.c_decl())
                    } else {
                        format!("({})INT64_C({})", ty.c_decl(), *n as i64)
                    }
                }
                CType::U8 | CType::U16 | CType::U32 | CType::U64 => {
                    format!("({})UINT64_C({})", ty.c_decl(), *n as u64)
                }
                CType::F32 => format!("(float){}", ast::fmt_float(*n as f64)),
                CType::F64 => ast::fmt_float(*n as f64),
                _ => format!("INT64_C({})", *n as i64),
            };
            let _ = writeln!(c, "        {target} = {expr};");
        }
        MirJsonDefault::Float(x) => {
            let expr = if *ty == CType::F32 {
                format!("(float){}", ast::fmt_float(*x))
            } else {
                ast::fmt_float(*x)
            };
            let _ = writeln!(c, "        {target} = {expr};");
        }
        MirJsonDefault::Bool(b) => {
            let _ = writeln!(c, "        {target} = {};", if *b { "true" } else { "false" });
        }
        MirJsonDefault::Str(s) => {
            let _ = writeln!(
                c,
                "        {target} = mg_str_from_bytes({}, INT64_C({}));",
                fmt_c_str_lit_raw(s),
                s.len()
            );
        }
        MirJsonDefault::Enum(_, vi) => {
            let _ = writeln!(c, "        {target} = UINT32_C({vi});");
        }
        MirJsonDefault::None => {
            let _ = writeln!(c, "        {target} = {};", ty.zero_expr());
        }
        MirJsonDefault::Some(inner_def) => {
            let CType::Option(inner) = ty else { return };
            let id = *uid;
            *uid += 1;
            if matches!(&**inner, CType::ArenaRef(_)) {
                let _ = writeln!(c, "        {} mg_dv_{id} = NULL;", inner.c_decl());
                emit_c_default(c, ctx, inner, inner_def, &format!("mg_dv_{id}"), uid);
                let _ = writeln!(c, "        {target} = mg_dv_{id};");
                return;
            }
            let _ = writeln!(c, "        {} mg_dv_{id} = {};", inner.c_decl(), inner.zero_expr());
            emit_c_default(c, ctx, inner, inner_def, &format!("mg_dv_{id}"), uid);
            let _ = writeln!(c, "        {target} = (mg_opt_{}){{ true, mg_dv_{id} }};", inner.mangle());
        }
        MirJsonDefault::List(items) => {
            let CType::Slice(inner) = ty else { return };
            if items.is_empty() {
                let _ = writeln!(c, "        {target} = {};", ctx.slice(inner, "NULL", "0", false));
                return;
            }
            let id = *uid;
            *uid += 1;
            let im = inner.mangle();
            let idecl = inner.c_decl();
            let n = items.len();
            if ctx.growing.contains(inner) {
                let _ = writeln!(
                    c,
                    "        {idecl} *mg_dl_{id} = ({idecl} *)malloc((size_t){n} * sizeof({idecl})); if (__builtin_expect(!mg_dl_{id}, 0)) mg_panic(\"out of memory\");"
                );
                for (j, item) in items.iter().enumerate() {
                    emit_c_default(c, ctx, inner, item, &format!("mg_dl_{id}[{j}]"), uid);
                }
                let _ = writeln!(
                    c,
                    "        {target} = mg_list_{im}_new(mg_dl_{id}, INT64_C({n}), false, \"<json>\", INT64_C(0));"
                );
            } else {
                let _ = writeln!(c, "        mg_slhdr_{im} *mg_dh_{id} = mg_slhdr_{im}_alloc(INT64_C({n}));");
                for (j, item) in items.iter().enumerate() {
                    emit_c_default(c, ctx, inner, item, &format!("mg_dh_{id}->data[{j}]"), uid);
                }
                let _ = writeln!(
                    c,
                    "        {target} = (mg_slice_{im}){{ mg_dh_{id}->data, INT64_C({n}), mg_dh_{id} }};"
                );
            }
        }
        MirJsonDefault::Map(entries) => {
            let CType::Map(_, v) = ty else { return };
            let vm = v.mangle();
            let id = *uid;
            *uid += 1;
            let _ = writeln!(c, "        mg_map_str_{vm} *mg_dm_{id} = mg_map_new_str_{vm}();");
            for (k, v_def) in entries {
                let eid = *uid;
                *uid += 1;
                let _ = writeln!(
                    c,
                    "        mg_str mg_dk_{eid} = mg_str_from_bytes({}, INT64_C({}));",
                    fmt_c_str_lit_raw(k),
                    k.len()
                );
                let _ = writeln!(c, "        {} mg_dv_{eid} = {};", v.c_decl(), v.zero_expr());
                emit_c_default(c, ctx, v, v_def, &format!("mg_dv_{eid}"), uid);
                let _ = writeln!(c, "        mg_map_set_str_{vm}(mg_dm_{id}, mg_dk_{eid}, mg_dv_{eid});");
                let _ = writeln!(c, "        mg_release_str(mg_dk_{eid});");
                if ctx.needs_rc(v) {
                    let _ = writeln!(c, "        {}", ctx.release_stmt(v, &format!("mg_dv_{eid}")));
                }
            }
            let _ = writeln!(c, "        {target} = mg_dm_{id};");
        }
    }
}

fn emit_decode_body(c: &mut String, ctx: &CEmitCtx, ty: &CType) {
    c.push_str("    if (depth > MG_JSON_MAX_DEPTH) { mg_jdec_set_err(jd, \"json depth limit exceeded\"); return false; }\n");
    match ty {
        CType::Bool => c.push_str("    const char *err = mg_json_val_bool(node, out); if (err) { mg_jdec_set_err(jd, err); return false; } return true;\n"),
        CType::Str => c.push_str("    const char *err = mg_json_val_str(node, out); if (err) { mg_jdec_set_err(jd, err); return false; } return true;\n"),
        CType::F32 => c.push_str("    const char *err = mg_json_val_f32(node, out); if (err) { mg_jdec_set_err(jd, err); return false; } return true;\n"),
        CType::F64 => c.push_str("    const char *err = mg_json_val_f64(node, out); if (err) { mg_jdec_set_err(jd, err); return false; } return true;\n"),
        CType::I8 | CType::I16 | CType::I32 | CType::I64 => {
            let (lo, hi) = match ty {
                CType::I8 => ("INT64_C(-128)", "INT64_C(127)"),
                CType::I16 => ("INT64_C(-32768)", "INT64_C(32767)"),
                CType::I32 => ("INT64_C(-2147483648)", "INT64_C(2147483647)"),
                _ => ("INT64_MIN", "INT64_MAX"),
            };
            let _ = writeln!(
                c,
                "    int64_t tmp = 0; const char *err = mg_json_val_i64_range(node, {lo}, {hi}, &tmp); if (err) {{ mg_jdec_set_err(jd, err); return false; }} *out = ({})tmp; return true;",
                ty.c_decl()
            );
        }
        CType::U8 | CType::U16 | CType::U32 | CType::U64 => {
            let hi = match ty {
                CType::U8 => "UINT64_C(255)",
                CType::U16 => "UINT64_C(65535)",
                CType::U32 => "UINT64_C(4294967295)",
                _ => "UINT64_MAX",
            };
            let _ = writeln!(
                c,
                "    uint64_t tmp = 0; const char *err = mg_json_val_u64_range(node, {hi}, &tmp); if (err) {{ mg_jdec_set_err(jd, err); return false; }} *out = ({})tmp; return true;",
                ty.c_decl()
            );
        }
        CType::Enum(name) => {
            let ed = ctx.enums[name.as_str()];
            c.push_str("    if (!yyjson_is_str(node)) { mg_jdec_set_err(jd, \"expected string\"); return false; }\n");
            for idx in 0..ed.variants.len() {
                let wire = ed.json_variant_name(idx);
                let wlen = wire.len();
                let kw = if idx == 0 { "if" } else { "else if" };
                let _ = writeln!(
                    c,
                    "    {kw} (yyjson_equals_strn(node, {}, {wlen}u)) {{ *out = UINT32_C({idx}); return true; }}",
                    fmt_c_str_lit_raw(&wire)
                );
            }
            c.push_str("    mg_jdec_set_err_enum(jd, yyjson_get_str(node), yyjson_get_len(node));\n");
            c.push_str("    return false;\n");
        }
        CType::Option(inner) => {
            if matches!(**inner, CType::ArenaRef(_)) {
                let _ = writeln!(c, "    if (yyjson_is_null(node)) {{ *out = NULL; return true; }}");
                let _ = writeln!(c, "    {} val = {};", inner.c_decl(), inner.zero_expr());
                let _ = writeln!(c, "    if (!mg_json_decode_{}(node, &val, jd, depth + 1)) return false;", inner.mangle());
                let _ = writeln!(c, "    *out = val; return true;");
            } else {
                let _ = writeln!(c, "    if (yyjson_is_null(node)) {{ *out = {}; return true; }}", ty.zero_expr());
                let _ = writeln!(c, "    {} val = {};", inner.c_decl(), inner.zero_expr());
                let _ = writeln!(c, "    if (!mg_json_decode_{}(node, &val, jd, depth + 1)) return false;", inner.mangle());
                let _ = writeln!(c, "    *out = (mg_opt_{}){{ true, val }}; return true;", inner.mangle());
            }
        }
        CType::Slice(inner) => {
            let im = inner.mangle();
            let idecl = inner.c_decl();
            let empty = ctx.slice(inner, "NULL", "0", false);
            c.push_str("    if (!yyjson_is_arr(node)) { mg_jdec_set_err(jd, \"expected json array\"); return false; }\n");
            c.push_str("    size_t len = yyjson_arr_size(node);\n");
            let _ = writeln!(c, "    if (!len) {{ *out = {empty}; return true; }}");
            if ctx.growing.contains(inner) {
                let _ = writeln!(c, "    {idecl} *buf = ({idecl} *)malloc(len * sizeof({idecl})); if (!buf) mg_panic(\"out of memory\");");
            } else {
                let _ = writeln!(c, "    mg_slhdr_{im} *hdr = mg_slhdr_{im}_alloc((int64_t)len); {idecl} *buf = hdr->data;");
            }
            c.push_str("    yyjson_arr_iter iter = yyjson_arr_iter_with(node);\n");
            c.push_str("    for (size_t i = 0; i < len; ++i) {\n");
            let _ = writeln!(c, "        if (!mg_json_decode_{im}(yyjson_arr_iter_next(&iter), &buf[i], jd, depth + 1)) {{");
            if ctx.needs_rc(inner) {
                let _ = writeln!(c, "            for (size_t j = 0; j < i; ++j) {{ {} }}", ctx.release_stmt(inner, "buf[j]"));
            }
            if ctx.growing.contains(inner) {
                c.push_str("            free(buf);\n");
            } else {
                let _ = writeln!(c, "            mg_slhdr_{im}_free(hdr);");
            }
            c.push_str("            mg_jdec_prepend_index(jd, i); return false;\n        }\n    }\n");
            if ctx.growing.contains(inner) {
                let _ = writeln!(c, "    *out = mg_list_{im}_new(buf, (int64_t)len, false, \"<json>\", INT64_C(0));");
            } else {
                let _ = writeln!(c, "    *out = (mg_slice_{im}){{ buf, (int64_t)len, hdr }};");
            }
            c.push_str("    return true;\n");
        }
        CType::Map(_, v) => {
            let vm = v.mangle();
            let vdecl = v.c_decl();
            c.push_str("    if (!yyjson_is_obj(node)) { mg_jdec_set_err(jd, \"expected json object\"); return false; }\n");
            let _ = writeln!(c, "    mg_map_str_{vm} *m = mg_map_new_str_{vm}();");
            c.push_str("    yyjson_obj_iter iter = yyjson_obj_iter_with(node); yyjson_val *key;\n");
            c.push_str("    while ((key = yyjson_obj_iter_next(&iter))) {\n");
            let _ = writeln!(c, "        {vdecl} val = {};", v.zero_expr());
            c.push_str("        const char *name = yyjson_get_str(key); size_t len = yyjson_get_len(key);\n");
            let _ = writeln!(c, "        bool ok = mg_json_decode_{vm}(yyjson_obj_iter_get_val(key), &val, jd, depth + 1);");
            let _ = writeln!(c, "        if (!ok) {{ mg_jdec_prepend_field(jd, name, len); mg_release_map_str_{vm}(m); return false; }}");
            c.push_str("        mg_str ks = mg_str_from_bytes(name, (int64_t)len);\n");
            let _ = writeln!(c, "        mg_map_set_str_{vm}(m, ks, val);");
            c.push_str("        mg_release_str(ks);\n");
            if ctx.needs_rc(v) {
                let _ = writeln!(c, "        {}", ctx.release_stmt(v, "val"));
            }
            c.push_str("    }\n    *out = m; return true;\n");
        }
        CType::Struct(name) => {
            let sd = ctx.structs[name.as_str()];
            let fields = &sd.fields;
            let nfields = fields.len();
            c.push_str("    if (!yyjson_is_obj(node)) { mg_jdec_set_err(jd, \"expected json object\"); return false; }\n");
            let _ = writeln!(c, "    {} res = {{ 0 }};", ty.c_decl());
            c.push_str("    bool ok = true;\n");
            if nfields > 0 {
                let _ = writeln!(c, "    bool seen[{nfields}] = {{ false }};");
                c.push_str("    yyjson_obj_iter iter = yyjson_obj_iter_with(node); yyjson_val *key;\n");
                c.push_str("    while ((key = yyjson_obj_iter_next(&iter))) {\n");
            }
            for (i, (fname, fty)) in fields.iter().enumerate() {
                let cft = CType::from_mir(fty);
                let wire = sd
                    .field_json
                    .get(i)
                    .map(|fj| fj.wire_name.as_str())
                    .unwrap_or(fname.as_str());
                let kw = if i == 0 { "if" } else { "else if" };
                let wlen = wire.len();
                let wlit = fmt_c_str_lit_raw(wire);
                let _ = writeln!(
                    c,
                    "            {kw} (yyjson_equals_strn(key, {wlit}, {wlen}u)) {{"
                );
                let _ = writeln!(c, "                {} fv = {};", cft.c_decl(), cft.zero_expr());
                let _ = writeln!(c, "                ok = mg_json_decode_{}(yyjson_obj_iter_get_val(key), &fv, jd, depth + 1);", cft.mangle());
                let _ = writeln!(c, "                if (!ok) {{ mg_jdec_prepend_field(jd, {wlit}, {wlen}u); break; }}");
                if ctx.needs_rc(&cft) {
                    let _ = writeln!(c, "                if (seen[{i}]) {{ {} }}", ctx.release_stmt(&cft, &format!("res.mg_f_{fname}")));
                }
                let _ = writeln!(c, "                res.mg_f_{fname} = fv; seen[{i}] = true;");
                c.push_str("            }\n");
            }
            if nfields > 0 {
                c.push_str("    }\n");
            }
            c.push_str("    if (ok) {\n");
            let mut uid = 0usize;
            for (i, (fname, fty)) in fields.iter().enumerate() {
                let cft = CType::from_mir(fty);
                let fj = sd.field_json.get(i);
                let wire = fj.map(|f| f.wire_name.as_str()).unwrap_or(fname.as_str());
                let def_opt = fj.and_then(|f| f.default.as_ref());
                if let Some(def_val) = def_opt {
                    let _ = writeln!(c, "        if (ok && !seen[{i}]) {{");
                    emit_c_default(c, ctx, &cft, def_val, &format!("res.mg_f_{fname}"), &mut uid);
                    let _ = writeln!(c, "            seen[{i}] = true;");
                    c.push_str("        }\n");
                } else if matches!(cft, CType::Option(_)) {
                    let _ = writeln!(c, "        if (ok && !seen[{i}]) {{ res.mg_f_{fname} = {}; seen[{i}] = true; }}", cft.zero_expr());
                } else {
                    let wlen = wire.len();
                    let wlit = fmt_c_str_lit_raw(wire);
                    let _ = writeln!(
                        c,
                        "        if (ok && !seen[{i}]) {{ mg_jdec_set_err(jd, \"missing required field\"); mg_jdec_prepend_field(jd, {wlit}, {wlen}u); ok = false; }}"
                    );
                }
            }
            if let Some(ref inv_fn) = sd.json_inv_fn {
                let inv_f = ctx.funcs[inv_fn.as_str()];
                let arg = if ctx.borrows_struct(inv_f, inv_f.params[0].local) {
                    "&res"
                } else {
                    "res"
                };
                let msg = fmt_c_str_lit_raw(&format!("invariant violated for {name}"));
                let _ = writeln!(
                    c,
                    "        if (ok && !mg_fn_{inv_fn}({arg})) {{ mg_jdec_set_err(jd, {msg}); ok = false; }}"
                );
            }
            c.push_str("    }\n");
            c.push_str("    if (!ok) {\n");
            for (i, (fname, fty)) in fields.iter().enumerate() {
                let cft = CType::from_mir(fty);
                if ctx.needs_rc(&cft) {
                    let _ = writeln!(c, "        if (seen[{i}]) {{ {} }}", ctx.release_stmt(&cft, &format!("res.mg_f_{fname}")));
                }
            }
            c.push_str("        return false;\n    }\n");
            c.push_str("    *out = res; return true;\n");
        }
        _ => {
            c.push_str("    (void)node; (void)out; (void)depth; mg_jdec_set_err(jd, \"unsupported json_decode type\"); return false;\n");
        }
    }
}

fn emit_diag_body(c: &mut String, ctx: &CEmitCtx, ty: &CType) {
    c.push_str("    if (depth > MG_JSON_MAX_DEPTH) { mg_jdec_set_err(jd, \"json depth limit exceeded\"); return false; }\n");
    match ty {
        CType::Option(inner) => {
            c.push_str("    if (mg_json_diag_null(s, n, pos)) return true;\n");
            let _ = writeln!(c, "    return mg_json_diag_{}(s, n, pos, jd, depth + 1);", inner.mangle());
        }
        CType::Slice(inner) => {
            c.push_str("    if (!mg_json_diag_open(s, n, pos, '[', \"expected json array\", jd, depth)) return false;\n");
            c.push_str("    if (mg_json_diag_empty(s, n, pos, ']')) return true;\n");
            c.push_str("    for (size_t i = 0;; ++i) {\n");
            let _ = writeln!(c, "        if (!mg_json_diag_{}(s, n, pos, jd, depth + 1)) {{ mg_jdec_prepend_index(jd, i); return false; }}", inner.mangle());
            c.push_str("        if (!mg_json_diag_more(s, n, pos, ']', jd)) return !jd->has_err;\n    }\n");
        }
        CType::Map(_, _) | CType::Struct(_) => {
            c.push_str("    if (!mg_json_diag_open(s, n, pos, '{', \"expected json object\", jd, depth)) return false;\n");
            let structure = match ty {
                CType::Struct(name) => Some(ctx.structs[name.as_str()]),
                _ => None,
            };
            if let Some(sd) = structure {
                if !sd.fields.is_empty() {
                    let _ = writeln!(c, "    bool seen[{}] = {{ false }};", sd.fields.len());
                }
            }
            c.push_str("    if (!mg_json_diag_empty(s, n, pos, '}')) do {\n");
            c.push_str("        yyjson_doc *key_doc = mg_json_diag_key(s, n, pos, jd);\n        if (!key_doc) return false;\n");
            c.push_str("        yyjson_val *key = yyjson_doc_get_root(key_doc);\n        bool ok;\n");
            if let CType::Map(_, inner) = ty {
                let _ = writeln!(c, "        ok = mg_json_diag_{}(s, n, pos, jd, depth + 1);", inner.mangle());
                c.push_str("        if (!ok) mg_jdec_prepend_field(jd, yyjson_get_str(key), yyjson_get_len(key));\n");
            }
            if let Some(sd) = structure {
                for (i, (field, fty)) in sd.fields.iter().enumerate() {
                    let wire = sd.field_json.get(i).map(|f| f.wire_name.as_str()).unwrap_or(field);
                    let name = fmt_c_str_lit_raw(wire);
                    let len = wire.len();
                    let m = CType::from_mir(fty).mangle();
                    let keyword = if i == 0 { "if" } else { "else if" };
                    let _ = writeln!(c, "        {keyword} (yyjson_equals_strn(key, {name}, {len}u)) {{");
                    let _ = writeln!(c, "            seen[{i}] = true; ok = mg_json_diag_{m}(s, n, pos, jd, depth + 1);");
                    let _ = writeln!(c, "            if (!ok) mg_jdec_prepend_field(jd, {name}, {len}u);\n        }}");
                }
                if sd.fields.is_empty() {
                    c.push_str("        (void)key;\n");
                } else {
                    c.push_str("        else\n");
                }
                c.push_str("        { ok = mg_json_diag_skip(s, n, pos, depth + 1); if (!ok) mg_jdec_set_err(jd, \"invalid json\"); }\n");
            }
            c.push_str("        yyjson_doc_free(key_doc);\n        if (!ok) return false;\n    } while (mg_json_diag_more(s, n, pos, '}', jd));\n    if (jd->has_err) return false;\n");
            if let Some(sd) = structure {
                for (i, (field, fty)) in sd.fields.iter().enumerate() {
                    let fj = sd.field_json.get(i);
                    if matches!(CType::from_mir(fty), CType::Option(_))
                        || fj.is_some_and(|f| f.default.is_some())
                    {
                        continue;
                    }
                    let wire = fj.map(|f| f.wire_name.as_str()).unwrap_or(field);
                    let name = fmt_c_str_lit_raw(wire);
                    let len = wire.len();
                    let _ = writeln!(c, "    if (!seen[{i}]) {{ mg_jdec_set_err(jd, \"missing required field\"); mg_jdec_prepend_field(jd, {name}, {len}u); return false; }}");
                }
                if !sd.fields.is_empty() {
                    c.push_str("    (void)seen;\n");
                }
            }
            c.push_str("    return true;\n");
        }
        _ => {
            let m = ty.mangle();
            let decl = ty.c_decl();
            let zero = ty.zero_expr();
            c.push_str("    yyjson_doc *doc = mg_json_diag_value(s, n, pos, depth);\n");
            c.push_str("    if (!doc) { mg_jdec_set_err(jd, \"invalid json\"); return false; }\n");
            let _ = writeln!(c, "    {decl} value = {zero}; bool ok = mg_json_decode_{m}(yyjson_doc_get_root(doc), &value, jd, depth);");
            c.push_str("    yyjson_doc_free(doc);\n");
            if ctx.needs_rc(ty) {
                let release = ctx.release_stmt(ty, "value");
                let _ = writeln!(c, "    if (ok) {{ {release} }}");
            }
            c.push_str("    return ok;\n");
        }
    }
}

fn fmt_c_str_lit_raw(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for b in s.bytes() {
        match b {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            c if (0x20..0x7f).contains(&c) => out.push(c as char),
            c => {
                let _ = write!(out, "\\{:03o}", c);
            }
        }
    }
    out.push('"');
    out
}

pub(super) fn emit_prototypes(ctx: &CEmitCtx, c: &mut String, external: bool) {
    let qual = if external { "extern " } else { "static " };
    let enc_types = ctx.json_encoded.borrow();
    for ty in enc_types.iter() {
        let _ = writeln!(
            c,
            "{qual}void mg_json_encode_{}(mg_strbuf *out, {} v, int depth);",
            ty.mangle(),
            ty.c_decl()
        );
    }
    let dec_types = ctx.json_decoded.borrow();
    for ty in dec_types.iter() {
        let _ = writeln!(
            c,
            "{qual}bool mg_json_decode_{}(yyjson_val *node, {} *out, mg_jdec *jd, int depth);",
            ty.mangle(),
            ty.c_decl()
        );
        let _ = writeln!(c, "{qual}bool mg_json_diag_{}(const uint8_t *s, size_t n, size_t *pos, mg_jdec *jd, int depth);", ty.mangle());
    }
}

pub(super) fn emit_definitions(ctx: &CEmitCtx, c: &mut String, external: bool) {
    let qual = if external { "" } else { "static " };
    let enc_types = ctx.json_encoded.borrow();
    for ty in enc_types.iter() {
        let _ = writeln!(
            c,
            "{qual}void mg_json_encode_{}(mg_strbuf *out, {} v, int depth) {{",
            ty.mangle(),
            ty.c_decl()
        );
        emit_encode_body(c, ctx, ty);
        c.push_str("}\n");
    }
    let dec_types = ctx.json_decoded.borrow();
    for ty in dec_types.iter() {
        let _ = writeln!(
            c,
            "{qual}bool mg_json_decode_{}(yyjson_val *node, {} *out, mg_jdec *jd, int depth) {{",
            ty.mangle(),
            ty.c_decl()
        );
        emit_decode_body(c, ctx, ty);
        c.push_str("}\n");
        let _ = writeln!(c, "{qual}bool mg_json_diag_{}(const uint8_t *s, size_t n, size_t *pos, mg_jdec *jd, int depth) {{", ty.mangle());
        emit_diag_body(c, ctx, ty);
        c.push_str("}\n");
    }
}

pub(super) fn emit_helpers(ctx: &CEmitCtx, c: &mut String) {
    emit_prototypes(ctx, c, false);
    emit_definitions(ctx, c, false);
}
