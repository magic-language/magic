use super::*;

fn register(ctx: &CEmitCtx, ty: &CType) {
    if !ctx.displayed.borrow_mut().insert(ty.clone()) {
        return;
    }
    match ty {
        CType::Struct(name) => {
            for (_, field) in &ctx.structs[name.as_str()].fields {
                register(ctx, &CType::from_mir(field));
            }
        }
        CType::Enum(name) => {
            for (_, fields) in &ctx.enums[name.as_str()].variants {
                for ft in fields {
                    register(ctx, &CType::from_mir(ft));
                }
            }
        }
        CType::ArenaRef(inner) | CType::Slice(inner) | CType::Array(inner, _) | CType::Set(inner) | CType::Table(inner) | CType::Option(inner) => register(ctx, inner),
        CType::Map(k, v) | CType::Result(k, v) => {
            register(ctx, k);
            register(ctx, v);
        }
        _ => {}
    }
}

pub(super) fn append(ctx: &CEmitCtx, ty: &CType, expr: &str, buf: &str) -> String {
    register(ctx, ty);
    format!("mg_display_{}(&{buf}, ({expr}), 0); ", ty.mangle())
}

fn literal(s: &str) -> String {
    format!("mg_strbuf_push(out, {});", fmt_c_str_lit(s))
}

fn field(ty: &CType, expr: &str) -> String {
    format!("mg_display_{}(out, {expr}, depth + 1);", ty.mangle())
}

fn emit_body(c: &mut String, ctx: &CEmitCtx, ty: &CType) {
    let _ = writeln!(c, "    if (__builtin_expect(depth >= {DISPLAY_DEPTH_LIMIT}, 0)) mg_panic(\"display depth limit exceeded\");");
    match ty {
        CType::I8 | CType::I16 | CType::I32 | CType::I64 => c.push_str("    mg_strbuf_push_i64(out, v);\n"),
        CType::U8 | CType::U16 | CType::U32 | CType::U64 => c.push_str("    mg_strbuf_push_u64(out, v);\n"),
        CType::F32 | CType::F64 => {
            let _ = writeln!(
                c,
                "    mg_str mg_fv = mg_float_to_str((double)v, {}); mg_strbuf_push(out, mg_fv); mg_release_str(mg_fv);",
                *ty == CType::F32
            );
        }
        CType::Bool => {
            let _ = writeln!(c, "    if (v) {} else {}", literal("true"), literal("false"));
        }
        CType::Str => c.push_str("    mg_strbuf_push(out, v);\n"),
        CType::StrBuf => c.push_str("    mg_strbuf_push_strbuf(out, v);\n"),
        CType::File => c.push_str(&literal("<file>")),
        CType::Context => c.push_str(&literal("<context>")),
        CType::Chan(_) => c.push_str(&literal("<chan>")),
        CType::Mutex(_) => c.push_str(&literal("<mutex>")),
        CType::Id => {
            c.push_str(&literal("Id("));
            c.push_str("    mg_strbuf_push_u64(out, (uint32_t)v);\n");
            c.push_str(&literal("#"));
            c.push_str("    mg_strbuf_push_u64(out, v >> 32);\n");
            c.push_str(&literal(")"));
        }
        CType::Idx => {
            c.push_str(&literal("Idx("));
            c.push_str("    mg_strbuf_push_u64(out, v);\n");
            c.push_str(&literal(")"));
        }
        CType::Struct(name) => {
            c.push_str(&literal("("));
            for (i, (name, field_ty)) in ctx.structs[name.as_str()].fields.iter().enumerate() {
                if i != 0 {
                    c.push_str(&literal(", "));
                }
                c.push_str(&field(&CType::from_mir(field_ty), &format!("v.mg_f_{name}")));
            }
            c.push_str(&literal(")"));
        }
        CType::Enum(name) => {
            let def = ctx.enums[name.as_str()];
            if def.has_payload() {
                c.push_str("    switch (v.tag) {\n");
                for (index, (vname, fields)) in def.variants.iter().enumerate() {
                    let _ = writeln!(c, "        case UINT32_C({index}): {}", literal(vname));
                    if !fields.is_empty() {
                        c.push_str(&literal("("));
                        for (i, ty) in fields.iter().enumerate() {
                            if i > 0 { c.push_str(&literal(", ")); }
                            c.push_str(&field(&CType::from_mir(ty), &format!("v.u.v{index}.f{i}")));
                        }
                        c.push_str(&literal(")"));
                    }
                    c.push_str(" return;\n");
                }
                c.push_str("        default: mg_panic(\"invalid enum tag\");\n    }\n");
            } else {
                c.push_str("    switch (v) {\n");
                for (index, (vname, _)) in def.variants.iter().enumerate() {
                    let _ = writeln!(c, "        case UINT32_C({index}): {} return;", literal(vname));
                }
                c.push_str("        default: mg_panic(\"invalid enum tag\");\n    }\n");
            }
        }
        CType::Result(ok, err) => {
            let _ = writeln!(c, "    if (v.is_ok) {{ {} {} }} else {{ {} {} }}",
                literal("Ok("), field(ok, "v.val"), literal("Err("), field(err, "v.err"));
            c.push_str(&literal(")"));
        }
        CType::Option(inner) if matches!(**inner, CType::ArenaRef(_)) => {
            let _ = writeln!(c, "    if (!v) {{ {} return; }}", literal("None"));
            c.push_str(&literal("Some("));
            c.push_str(&field(inner, "v"));
            c.push_str(&literal(")"));
        }
        CType::Option(inner) => {
            let _ = writeln!(c, "    if (!v.is_some) {{ {} return; }}", literal("None"));
            c.push_str(&literal("Some("));
            c.push_str(&field(inner, "v.val"));
            c.push_str(&literal(")"));
        }
        CType::Array(inner, n) => {
            c.push_str(&literal("["));
            let _ = writeln!(c, "    for (size_t i = 0; i < {n}; i++) {{ if (i) {} {} }}",
                literal(", "), field(inner, "v.data[i]"));
            c.push_str(&literal("]"));
        }
        CType::View => {
            c.push_str(&literal("<view of "));
            c.push_str("    mg_strbuf_push_i64(out, v.len);\n");
            c.push_str(&literal(" bytes>"));
        }
        CType::Slice(inner) => {
            c.push_str(&literal("["));
            let view = ctx.view(inner, "v");
            let _ = writeln!(c, "    for (int64_t i = 0; i < {view}.len; ++i) {{");
            let _ = writeln!(c, "        if (i) {}", literal(", "));
            c.push_str(&field(inner, &format!("{view}.data[i]")));
            c.push_str("    }\n");
            c.push_str(&literal("]"));
        }
        CType::Pool(_) => {
            c.push_str(&literal("<pool:"));
            c.push_str("    mg_strbuf_push_u64(out, v->len);\n");
            c.push_str(&literal("/"));
            c.push_str("    mg_strbuf_push_u64(out, v->cap);\n");
            c.push_str(&literal(">"));
        }
        CType::Table(inner) => {
            c.push_str(&literal("Table["));
            let _ = writeln!(c, "    for (int64_t i = 0; i < v->len; ++i) {{");
            let _ = writeln!(c, "        if (i) {}", literal(", "));
            c.push_str(&field(inner, "v->data[i]"));
            c.push_str("    }\n");
            c.push_str(&literal("]"));
        }
        CType::Map(k, v) => {
            let km = k.mangle();
            let vm = v.mangle();
            let m = format!("{km}_{vm}");
            let _ = writeln!(c, "    mg_slice_{km} keys = mg_map_keys_{m}(v);");
            c.push_str(&literal("{"));
            let keys = ctx.view(k, "keys");
            let _ = writeln!(c, "    for (int64_t i = 0; i < {keys}.len; ++i) {{");
            let _ = writeln!(c, "        if (i) {}", literal(", "));
            c.push_str(&field(k, &format!("{keys}.data[i]")));
            c.push_str(&literal(": "));
            let opt_ty = CType::Option(v.clone());
            let opt_decl = opt_ty.c_decl();
            let _ = writeln!(c, "        {opt_decl} mg_mv = mg_map_get_{m}(v, {keys}.data[i]);");
            let val_expr = if matches!(**v, CType::ArenaRef(_)) { "mg_mv" } else { "mg_mv.val" };
            c.push_str(&field(v, val_expr));
            if ctx.needs_rc(v) {
                let _ = writeln!(c, "        mg_release_opt_{vm}(mg_mv);");
            }
            let _ = writeln!(c, "    }}\n    mg_release_sl_{km}(keys);");
            c.push_str(&literal("}"));
        }
        CType::Set(k) => {
            let km = k.mangle();
            let _ = writeln!(c, "    mg_slice_{km} items = mg_set_items_{km}(v);");
            c.push_str(&literal("{"));
            let items = ctx.view(k, "items");
            let _ = writeln!(c, "    for (int64_t i = 0; i < {items}.len; ++i) {{");
            let _ = writeln!(c, "        if (i) {}", literal(", "));
            c.push_str(&field(k, &format!("{items}.data[i]")));
            let _ = writeln!(c, "    }}\n    mg_release_sl_{km}(items);");
            c.push_str(&literal("}"));
        }
        CType::ArenaRef(inner) => c.push_str(&field(inner, "*v")),
        CType::Void => c.push_str(&literal("void")),
    }
}

pub(super) fn emit_prototypes(ctx: &CEmitCtx, c: &mut String, external: bool) {
    let qual = if external { "extern " } else { "static " };
    let types = ctx.displayed.borrow();
    for ty in types.iter() {
        let _ = writeln!(
            c,
            "{qual}void mg_display_{}(mg_strbuf *out, {} v, unsigned depth);",
            ty.mangle(),
            ty.c_decl()
        );
    }
}

pub(super) fn emit_definitions(ctx: &CEmitCtx, c: &mut String, external: bool) {
    let qual = if external { "" } else { "static " };
    let types = ctx.displayed.borrow();
    for ty in types.iter() {
        let _ = writeln!(
            c,
            "{qual}void mg_display_{}(mg_strbuf *out, {} v, unsigned depth) {{",
            ty.mangle(),
            ty.c_decl()
        );
        emit_body(c, ctx, ty);
        c.push_str("\n}\n");
    }
}

pub(super) fn emit_helpers(ctx: &CEmitCtx, c: &mut String) {
    emit_prototypes(ctx, c, false);
    emit_definitions(ctx, c, false);
}
