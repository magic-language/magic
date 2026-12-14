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
    format!(
        "mg_jdec {err_var}_jd = {{ 0 }}; size_t {err_var}_n = (size_t)mg_str_len({text}); const uint8_t *{err_var}_s = (const uint8_t *)mg_str_ptr(&{text}); size_t {err_var}_pos = 0; bool {err_var}_ok = mg_json_decode_{}({err_var}_s, {err_var}_n, &{err_var}_pos, {out}, &{err_var}_jd, 0); if ({err_var}_ok) {{ mg_json_skip_ws({err_var}_s, {err_var}_n, &{err_var}_pos); if ({err_var}_pos != {err_var}_n) {{ {} mg_jdec_set_err(&{err_var}_jd, \"invalid json\"); {err_var}_ok = false; }} }} mg_jbuf_free(&{err_var}_jd.path); ",
        ty.mangle(),
        ctx.release_stmt(ty, &format!("(*({out}))")),
    )
}

fn literal(s: &str) -> String {
    format!("mg_strbuf_push(out, {});", fmt_c_str_lit(s))
}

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

fn emit_encode_body(c: &mut String, ctx: &CEmitCtx, ty: &CType) {
    let _ = writeln!(c, "    if (__builtin_expect(depth > MG_JSON_MAX_DEPTH, 0)) mg_panic(\"json depth limit exceeded\");");
    match ty {
        CType::I8 | CType::I16 | CType::I32 | CType::I64 => c.push_str("    mg_strbuf_push_i64(out, (int64_t)v);\n"),
        CType::U8 | CType::U16 | CType::U32 | CType::U64 => c.push_str("    mg_strbuf_push_u64(out, (uint64_t)v);\n"),
        CType::F32 | CType::F64 => {
            let _ = writeln!(
                c,
                "    double mg_d = (double)v; if (!isfinite(mg_d)) {{ {} }} else {{ mg_str mg_fv = mg_float_to_str(mg_d, {}); mg_strbuf_push(out, mg_fv); mg_release_str(mg_fv); }}",
                literal("null"),
                *ty == CType::F32
            );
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
            let _ = writeln!(c, "    if (!v.is_some) {{ {} return; }}", literal("null"));
            let _ = writeln!(c, "    mg_json_encode_{}(out, v.val, depth + 1);", inner.mangle());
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
            let _ = writeln!(c, "        mg_opt_{vm} mg_mv = mg_map_get_{m}(v, {keys}.data[i]);");
            let _ = writeln!(c, "        mg_json_encode_{vm}(out, mg_mv.val, depth + 1);");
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
        CType::Bool => c.push_str("    const char *err = mg_json_dec_bool(s, n, pos, out, depth); if (err) { mg_jdec_set_err(jd, err); return false; } return true;\n"),
        CType::Str => c.push_str("    const char *err = mg_json_dec_str(s, n, pos, out, depth); if (err) { mg_jdec_set_err(jd, err); return false; } return true;\n"),
        CType::F32 => c.push_str("    const char *err = mg_json_dec_f32(s, n, pos, out, depth); if (err) { mg_jdec_set_err(jd, err); return false; } return true;\n"),
        CType::F64 => c.push_str("    const char *err = mg_json_dec_f64(s, n, pos, out, depth); if (err) { mg_jdec_set_err(jd, err); return false; } return true;\n"),
        CType::I8 | CType::I16 | CType::I32 | CType::I64 => {
            let (lo, hi) = match ty {
                CType::I8 => ("INT64_C(-128)", "INT64_C(127)"),
                CType::I16 => ("INT64_C(-32768)", "INT64_C(32767)"),
                CType::I32 => ("INT64_C(-2147483648)", "INT64_C(2147483647)"),
                _ => ("INT64_MIN", "INT64_MAX"),
            };
            let _ = writeln!(
                c,
                "    int64_t tmp = 0; const char *err = mg_json_dec_i64_range(s, n, pos, {lo}, {hi}, &tmp, depth); if (err) {{ mg_jdec_set_err(jd, err); return false; }} *out = ({})tmp; return true;",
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
                "    uint64_t tmp = 0; const char *err = mg_json_dec_u64_range(s, n, pos, {hi}, &tmp, depth); if (err) {{ mg_jdec_set_err(jd, err); return false; }} *out = ({})tmp; return true;",
                ty.c_decl()
            );
        }
        CType::Enum(name) => {
            let ed = ctx.enums[name.as_str()];
            c.push_str("    mg_json_skip_ws(s, n, pos);\n");
            c.push_str("    if (*pos >= n) { mg_jdec_set_err(jd, \"invalid json\"); return false; }\n");
            c.push_str("    if (s[*pos] != '\"') { size_t probe = *pos; mg_jdec_set_err(jd, mg_json_scan_value(s, n, &probe, depth) ? \"expected string\" : \"invalid json\"); return false; }\n");
            c.push_str("    mg_jbuf buf = { 0 };\n");
            c.push_str("    if (!mg_json_scan_string(s, n, pos, &buf)) { mg_jbuf_free(&buf); mg_jdec_set_err(jd, \"invalid json\"); return false; }\n");
            for idx in 0..ed.variants.len() {
                let wire = ed.json_variant_name(idx);
                let wlen = wire.len();
                let kw = if idx == 0 { "if" } else { "else if" };
                let _ = writeln!(
                    c,
                    "    {kw} (buf.len == {wlen}u && ({wlen}u == 0u || memcmp(buf.data, {}, {wlen}u) == 0)) {{ mg_jbuf_free(&buf); *out = UINT32_C({idx}); return true; }}",
                    fmt_c_str_lit_raw(&wire)
                );
            }
            c.push_str("    mg_jdec_set_err_enum(jd, buf.data ? buf.data : \"\", buf.len);\n");
            c.push_str("    mg_jbuf_free(&buf);\n");
            c.push_str("    return false;\n");
        }
        CType::Option(inner) => {
            let _ = writeln!(c, "    if (mg_json_dec_null(s, n, pos)) {{ *out = {}; return true; }}", ty.zero_expr());
            let _ = writeln!(c, "    {} val = {};", inner.c_decl(), inner.zero_expr());
            let _ = writeln!(c, "    if (!mg_json_decode_{}(s, n, pos, &val, jd, depth + 1)) return false;", inner.mangle());
            let _ = writeln!(c, "    *out = (mg_opt_{}){{ true, val }}; return true;", inner.mangle());
        }
        CType::Slice(inner) => {
            let im = inner.mangle();
            let idecl = inner.c_decl();
            let empty = ctx.slice(inner, "NULL", "0", false);
            c.push_str("    mg_json_skip_ws(s, n, pos);\n");
            c.push_str("    if (*pos >= n) { mg_jdec_set_err(jd, \"invalid json\"); return false; }\n");
            c.push_str("    if (s[*pos] != '[') { size_t probe = *pos; mg_jdec_set_err(jd, mg_json_scan_value(s, n, &probe, depth) ? \"expected json array\" : \"invalid json\"); return false; }\n");
            c.push_str("    (*pos)++;\n");
            c.push_str("    mg_json_skip_ws(s, n, pos);\n");
            let _ = writeln!(c, "    if (*pos < n && s[*pos] == ']') {{ (*pos)++; *out = {empty}; return true; }}");
            let _ = writeln!(c, "    {idecl} *buf = NULL; size_t len = 0, cap = 0; bool ok = true;");
            c.push_str("    for (;;) {\n");
            let _ = writeln!(c, "        {idecl} elem = {};", inner.zero_expr());
            c.push_str("        size_t mark = mg_jdec_push_index(jd, len);\n");
            let _ = writeln!(c, "        ok = mg_json_decode_{im}(s, n, pos, &elem, jd, depth + 1);");
            c.push_str("        mg_jdec_pop(jd, mark);\n");
            c.push_str("        if (!ok) break;\n");
            c.push_str("        if (len == cap) {\n");
            c.push_str("            size_t ncap = cap ? cap * 2u : 8u;\n");
            let _ = writeln!(c, "            {idecl} *nb = ({idecl} *)realloc(buf, ncap * sizeof({idecl}));");
            c.push_str("            if (!nb) { ");
            c.push_str(&ctx.release_stmt(inner, "elem"));
            c.push_str("mg_jdec_set_err(jd, \"out of memory\"); ok = false; break; }\n");
            c.push_str("            buf = nb; cap = ncap;\n");
            c.push_str("        }\n");
            c.push_str("        buf[len++] = elem;\n");
            c.push_str("        mg_json_skip_ws(s, n, pos);\n");
            c.push_str("        if (*pos >= n) { mg_jdec_set_err(jd, \"invalid json\"); ok = false; break; }\n");
            c.push_str("        if (s[*pos] == ',') { (*pos)++; continue; }\n");
            c.push_str("        if (s[*pos] == ']') { (*pos)++; break; }\n");
            c.push_str("        mg_jdec_set_err(jd, \"invalid json\"); ok = false; break;\n");
            c.push_str("    }\n");
            c.push_str("    if (!ok) {\n");
            if ctx.needs_rc(inner) {
                let _ = writeln!(c, "        for (size_t i = 0; i < len; ++i) {{ {} }}", ctx.release_stmt(inner, "buf[i]"));
            }
            c.push_str("        free(buf); return false;\n    }\n");
            if ctx.growing.contains(inner) {
                let _ = writeln!(c, "    *out = mg_list_{im}_new(buf, (int64_t)len, false, \"<json>\", INT64_C(0));");
            } else {
                let _ = writeln!(c, "    mg_slhdr_{im} *hdr = mg_slhdr_{im}_alloc((int64_t)len);");
                let _ = writeln!(c, "    memcpy(hdr->data, buf, len * sizeof({idecl})); free(buf);");
                let _ = writeln!(c, "    *out = (mg_slice_{im}){{ hdr->data, (int64_t)len, hdr }};");
            }
            c.push_str("    return true;\n");
        }
        CType::Map(_, v) => {
            let vm = v.mangle();
            let vdecl = v.c_decl();
            c.push_str("    mg_json_skip_ws(s, n, pos);\n");
            c.push_str("    if (*pos >= n) { mg_jdec_set_err(jd, \"invalid json\"); return false; }\n");
            c.push_str("    if (s[*pos] != '{') { size_t probe = *pos; mg_jdec_set_err(jd, mg_json_scan_value(s, n, &probe, depth) ? \"expected json object\" : \"invalid json\"); return false; }\n");
            c.push_str("    (*pos)++;\n");
            c.push_str("    mg_json_skip_ws(s, n, pos);\n");
            let _ = writeln!(c, "    mg_map_str_{vm} *m = mg_map_new_str_{vm}();");
            c.push_str("    if (*pos < n && s[*pos] == '}') { (*pos)++; *out = m; return true; }\n");
            c.push_str("    mg_jbuf kbuf = { 0 }; bool ok = true;\n");
            c.push_str("    for (;;) {\n");
            c.push_str("        mg_json_skip_ws(s, n, pos);\n");
            c.push_str("        kbuf.len = 0;\n");
            c.push_str("        if (!mg_json_scan_string(s, n, pos, &kbuf)) { mg_jdec_set_err(jd, \"invalid json\"); ok = false; break; }\n");
            c.push_str("        mg_json_skip_ws(s, n, pos);\n");
            c.push_str("        if (*pos >= n || s[*pos] != ':') { mg_jdec_set_err(jd, \"invalid json\"); ok = false; break; }\n");
            c.push_str("        (*pos)++;\n");
            let _ = writeln!(c, "        {vdecl} val = {};", v.zero_expr());
            c.push_str("        size_t mark = mg_jdec_push_field(jd, kbuf.data ? kbuf.data : \"\", kbuf.len);\n");
            let _ = writeln!(c, "        ok = mg_json_decode_{vm}(s, n, pos, &val, jd, depth + 1);");
            c.push_str("        mg_jdec_pop(jd, mark);\n");
            c.push_str("        if (!ok) break;\n");
            c.push_str("        mg_str ks = mg_str_from_bytes(kbuf.data ? kbuf.data : \"\", (int64_t)kbuf.len);\n");
            let _ = writeln!(c, "        mg_map_set_str_{vm}(m, ks, val);");
            c.push_str("        mg_release_str(ks);\n");
            if ctx.needs_rc(v) {
                let _ = writeln!(c, "        {}", ctx.release_stmt(v, "val"));
            }
            c.push_str("        mg_json_skip_ws(s, n, pos);\n");
            c.push_str("        if (*pos >= n) { mg_jdec_set_err(jd, \"invalid json\"); ok = false; break; }\n");
            c.push_str("        if (s[*pos] == ',') { (*pos)++; continue; }\n");
            c.push_str("        if (s[*pos] == '}') { (*pos)++; break; }\n");
            c.push_str("        mg_jdec_set_err(jd, \"invalid json\"); ok = false; break;\n");
            c.push_str("    }\n");
            c.push_str("    mg_jbuf_free(&kbuf);\n");
            let _ = writeln!(c, "    if (!ok) {{ mg_release_map_str_{vm}(m); return false; }}");
            c.push_str("    *out = m; return true;\n");
        }
        CType::Struct(name) => {
            let sd = ctx.structs[name.as_str()];
            let fields = &sd.fields;
            let nfields = fields.len();
            c.push_str("    mg_json_skip_ws(s, n, pos);\n");
            c.push_str("    if (*pos >= n) { mg_jdec_set_err(jd, \"invalid json\"); return false; }\n");
            c.push_str("    if (s[*pos] != '{') { size_t probe = *pos; mg_jdec_set_err(jd, mg_json_scan_value(s, n, &probe, depth) ? \"expected json object\" : \"invalid json\"); return false; }\n");
            c.push_str("    (*pos)++;\n");
            c.push_str("    mg_json_skip_ws(s, n, pos);\n");
            let _ = writeln!(c, "    {} res = {{ 0 }};", ty.c_decl());
            if nfields > 0 {
                let _ = writeln!(c, "    bool seen[{nfields}] = {{ false }};");
            }
            c.push_str("    bool ok = true;\n");
            c.push_str("    if (*pos < n && s[*pos] == '}') {\n");
            c.push_str("        (*pos)++;\n");
            c.push_str("    } else {\n");
            c.push_str("        mg_jbuf kbuf = { 0 };\n");
            c.push_str("        for (;;) {\n");
            c.push_str("            mg_json_skip_ws(s, n, pos);\n");
            c.push_str("            kbuf.len = 0;\n");
            c.push_str("            if (!mg_json_scan_string(s, n, pos, &kbuf)) { mg_jdec_set_err(jd, \"invalid json\"); ok = false; break; }\n");
            c.push_str("            mg_json_skip_ws(s, n, pos);\n");
            c.push_str("            if (*pos >= n || s[*pos] != ':') { mg_jdec_set_err(jd, \"invalid json\"); ok = false; break; }\n");
            c.push_str("            (*pos)++;\n");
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
                    "            {kw} (kbuf.len == {wlen}u && ({wlen}u == 0u || memcmp(kbuf.data, {wlit}, {wlen}u) == 0)) {{"
                );
                let _ = writeln!(c, "                {} fv = {};", cft.c_decl(), cft.zero_expr());
                let _ = writeln!(c, "                size_t mark = mg_jdec_push_field(jd, {wlit}, {wlen}u);");
                let _ = writeln!(c, "                ok = mg_json_decode_{}(s, n, pos, &fv, jd, depth + 1);", cft.mangle());
                c.push_str("                mg_jdec_pop(jd, mark);\n");
                c.push_str("                if (!ok) break;\n");
                if ctx.needs_rc(&cft) {
                    let _ = writeln!(c, "                if (seen[{i}]) {{ {} }}", ctx.release_stmt(&cft, &format!("res.mg_f_{fname}")));
                }
                let _ = writeln!(c, "                res.mg_f_{fname} = fv; seen[{i}] = true;");
                c.push_str("            }\n");
            }
            if nfields > 0 {
                c.push_str("            else {\n");
                c.push_str("                if (!mg_json_scan_value(s, n, pos, depth + 1)) { mg_jdec_set_err(jd, \"invalid json\"); ok = false; break; }\n");
                c.push_str("            }\n");
            } else {
                c.push_str("            if (!mg_json_scan_value(s, n, pos, depth + 1)) { mg_jdec_set_err(jd, \"invalid json\"); ok = false; break; }\n");
            }
            c.push_str("            mg_json_skip_ws(s, n, pos);\n");
            c.push_str("            if (*pos >= n) { mg_jdec_set_err(jd, \"invalid json\"); ok = false; break; }\n");
            c.push_str("            if (s[*pos] == ',') { (*pos)++; continue; }\n");
            c.push_str("            if (s[*pos] == '}') { (*pos)++; break; }\n");
            c.push_str("            mg_jdec_set_err(jd, \"invalid json\"); ok = false; break;\n");
            c.push_str("        }\n");
            c.push_str("        mg_jbuf_free(&kbuf);\n");
            c.push_str("    }\n");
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
                        "        if (ok && !seen[{i}]) {{ size_t mark = mg_jdec_push_field(jd, {wlit}, {wlen}u); mg_jdec_set_err(jd, \"missing required field\"); mg_jdec_pop(jd, mark); ok = false; }}"
                    );
                }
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
            c.push_str("    (void)s; (void)n; (void)pos; (void)out; (void)depth; mg_jdec_set_err(jd, \"unsupported json_decode type\"); return false;\n");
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
            "{qual}bool mg_json_decode_{}(const uint8_t *s, size_t n, size_t *pos, {} *out, mg_jdec *jd, int depth);",
            ty.mangle(),
            ty.c_decl()
        );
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
            "{qual}bool mg_json_decode_{}(const uint8_t *s, size_t n, size_t *pos, {} *out, mg_jdec *jd, int depth) {{",
            ty.mangle(),
            ty.c_decl()
        );
        emit_decode_body(c, ctx, ty);
        c.push_str("}\n");
    }
}

pub(super) fn emit_helpers(ctx: &CEmitCtx, c: &mut String) {
    emit_prototypes(ctx, c, false);
    emit_definitions(ctx, c, false);
}
