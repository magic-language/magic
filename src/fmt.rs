use std::fmt::Write as _;

use crate::ast::*;
use crate::lexer::{self, LineComment, TokKind};
use crate::parser::Parser;

struct FmtCtx {
    comments: Vec<LineComment>,
    cpos: usize,
    spans: Vec<(usize, usize)>,
    spos: usize,
}

impl FmtCtx {
    fn emit_before(&mut self, line: usize, indent: usize, out: &mut String) {
        let pad = " ".repeat(indent);
        while self.cpos < self.comments.len() && self.comments[self.cpos].line < line {
            let _ = writeln!(out, "{pad}{}", self.comments[self.cpos].text);
            self.cpos += 1;
        }
    }

    fn emit_trailing(&mut self, line: usize, out: &mut String) {
        if self.cpos < self.comments.len()
            && self.comments[self.cpos].line == line
            && self.comments[self.cpos].trailing
        {
            let _ = write!(out, " {}", self.comments[self.cpos].text);
            self.cpos += 1;
        }
    }

    fn emit_remaining(&mut self, indent: usize, out: &mut String) {
        let pad = " ".repeat(indent);
        while self.cpos < self.comments.len() {
            let _ = writeln!(out, "{pad}{}", self.comments[self.cpos].text);
            self.cpos += 1;
        }
    }

    fn has_before(&self, line: usize) -> bool {
        self.cpos < self.comments.len() && self.comments[self.cpos].line < line
    }

    fn take_span(&mut self, min_open_line: usize) -> Option<(usize, usize)> {
        while self.spos < self.spans.len() && self.spans[self.spos].0 < min_open_line {
            self.spos += 1;
        }
        if self.spos < self.spans.len() {
            let sp = self.spans[self.spos];
            self.spos += 1;
            Some(sp)
        } else {
            None
        }
    }

    fn write_open(&mut self, header: &str, open_line: usize, close_line: usize, out: &mut String) {
        out.push_str(header);
        if close_line > open_line {
            self.emit_trailing(open_line, out);
        }
        out.push('\n');
    }

    fn write_close(&mut self, pad: &str, indent: usize, close_line: usize, emit_trail: bool, out: &mut String) {
        self.emit_before(close_line, indent + 4, out);
        out.push_str(pad);
        out.push('}');
        if emit_trail {
            self.emit_trailing(close_line, out);
        }
        out.push('\n');
    }

    fn write_line(&mut self, text: &str, line: usize, allow_trailing: bool, out: &mut String) {
        out.push_str(text);
        if allow_trailing {
            self.emit_trailing(line, out);
        }
        out.push('\n');
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemBucket {
    Import,
    Decl,
    TestOrFuzz,
}

#[derive(Debug, Clone)]
pub enum RenderedPayload {
    Leaf,
    Impl {
        header: String,
        methods: Vec<RenderedItem>,
        footer: String,
        close: String,
    },
    Module {
        header: String,
        items: Vec<RenderedItem>,
        footer: String,
        close: String,
    },
}

#[derive(Debug, Clone)]
pub struct RenderedItem {
    pub key: String,
    pub bucket: ItemBucket,
    pub is_extern: bool,
    pub text: String,
    pub payload: RenderedPayload,
}

#[derive(Debug, Clone)]
pub struct RenderedProgram {
    pub items: Vec<RenderedItem>,
    pub trailing: String,
}

pub fn render_program_items(src: &str) -> Result<RenderedProgram, String> {
    let norm = format_source(src)?;
    let (tokens, comments) = lexer::lex_with_comments(&norm)?;
    let mut parser = Parser::new(tokens);
    let prog = parser.parse_program()?;
    let mut ctx = FmtCtx {
        comments,
        cpos: 0,
        spans: parser.into_block_spans(),
        spos: 0,
    };
    let mut items = Vec::with_capacity(prog.items.len());
    for item in &prog.items {
        items.push(render_top_item(item, 0, usize::MAX, &mut ctx));
    }
    let mut trailing = String::new();
    ctx.emit_remaining(0, &mut trailing);
    Ok(RenderedProgram { items, trailing })
}

fn render_top_item(item: &TopItem, indent: usize, outer_close: usize, ctx: &mut FmtCtx) -> RenderedItem {
    match item {
        TopItem::Impl(imp) => {
            let pad = " ".repeat(indent);
            let mut header = String::new();
            ctx.emit_before(imp.line, indent, &mut header);
            let (open_line, close_line) = ctx.take_span(imp.line).unwrap_or((imp.line, imp.line));
            let for_part = match &imp.trait_name {
                Some(tr) => format!("{tr} for "),
                None => String::new(),
            };
            let open_hdr = if imp.type_params.is_empty() {
                format!("{pad}impl {for_part}{} {{", imp.struct_name)
            } else {
                let tp = imp.type_params.join(", ");
                format!("{pad}impl<{tp}> {for_part}{}<{tp}> {{", imp.struct_name)
            };
            ctx.write_open(&open_hdr, open_line, close_line, &mut header);
            let mut methods = Vec::with_capacity(imp.methods.len());
            for m in &imp.methods {
                let mut mtext = String::new();
                fmt_func(m, indent + 4, Some(&imp.struct_name), close_line, ctx, &mut mtext);
                methods.push(RenderedItem {
                    key: format!("method:{}", m.name),
                    bucket: ItemBucket::Decl,
                    is_extern: m.extern_c.is_some(),
                    text: mtext,
                    payload: RenderedPayload::Leaf,
                });
            }
            let mut footer = String::new();
            ctx.emit_before(close_line, indent + 4, &mut footer);
            let mut close = String::new();
            close.push_str(&pad);
            close.push('}');
            if close_line < outer_close {
                ctx.emit_trailing(close_line, &mut close);
            }
            close.push('\n');
            let mut text = header.clone();
            for (idx, m) in methods.iter().enumerate() {
                if idx > 0 {
                    text.push('\n');
                }
                text.push_str(&m.text);
            }
            text.push_str(&footer);
            text.push_str(&close);
            RenderedItem {
                key: format!(
                    "impl:{}:{}",
                    imp.trait_name.as_deref().unwrap_or(""),
                    imp.struct_name
                ),
                bucket: ItemBucket::Decl,
                is_extern: false,
                text,
                payload: RenderedPayload::Impl {
                    header,
                    methods,
                    footer,
                    close,
                },
            }
        }
        TopItem::Module(name, children, line) => {
            let pad = " ".repeat(indent);
            let mut header = String::new();
            ctx.emit_before(*line, indent, &mut header);
            let (open_line, close_line) = ctx.take_span(*line).unwrap_or((*line, *line));
            ctx.write_open(&format!("{pad}module {name} {{"), open_line, close_line, &mut header);
            let mut items = Vec::with_capacity(children.len());
            for child in children {
                items.push(render_top_item(child, indent + 4, close_line, ctx));
            }
            let mut footer = String::new();
            ctx.emit_before(close_line, indent + 4, &mut footer);
            let mut close = String::new();
            close.push_str(&pad);
            close.push('}');
            if close_line < outer_close {
                ctx.emit_trailing(close_line, &mut close);
            }
            close.push('\n');
            let mut text = header.clone();
            for (idx, ch) in items.iter().enumerate() {
                if idx > 0 {
                    text.push('\n');
                }
                text.push_str(&ch.text);
            }
            text.push_str(&footer);
            text.push_str(&close);
            RenderedItem {
                key: format!("module:{name}"),
                bucket: ItemBucket::Decl,
                is_extern: false,
                text,
                payload: RenderedPayload::Module {
                    header,
                    items,
                    footer,
                    close,
                },
            }
        }
        _ => {
            let (key, bucket, is_extern) = match item {
                TopItem::Import(imp) => (
                    format!("import:{}:{}", imp.path, imp.alias.as_deref().unwrap_or("")),
                    ItemBucket::Import,
                    false,
                ),
                TopItem::Struct(s) => (format!("struct:{}", s.name), ItemBucket::Decl, false),
                TopItem::Enum(e) => (format!("enum:{}", e.name), ItemBucket::Decl, false),
                TopItem::Trait(tr) => (format!("trait:{}", tr.name), ItemBucket::Decl, false),
                TopItem::Func(f) => (
                    f.drop_target.as_ref().map_or_else(|| format!("fn:{}", f.name), |ty| format!("drop:{}", ty.display())),
                    ItemBucket::Decl,
                    f.extern_c.is_some(),
                ),
                TopItem::Test(t) => (format!("test:{}", t.name), ItemBucket::TestOrFuzz, false),
                TopItem::Fuzz(fz) => (format!("fuzz:{}", fz.name), ItemBucket::TestOrFuzz, false),
                TopItem::Impl(_) | TopItem::Module(_, _, _) => unreachable!(),
            };
            let mut text = String::new();
            fmt_top_item(item, indent, outer_close, ctx, &mut text);
            RenderedItem {
                key,
                bucket,
                is_extern,
                text,
                payload: RenderedPayload::Leaf,
            }
        }
    }
}

pub fn format_source(src: &str) -> Result<String, String> {
    let (tokens, comments) = lexer::lex_with_comments(src)?;
    let mut parser = Parser::new(tokens);
    let prog = parser.parse_program()?;
    let mut ctx = FmtCtx {
        comments,
        cpos: 0,
        spans: parser.into_block_spans(),
        spos: 0,
    };
    let formatted = format_program(&prog, &mut ctx);
    if formatted != src {
        Parser::new(lexer::lex(&formatted)?).parse_program()?;
    }
    Ok(formatted)
}

fn format_program(prog: &Program, ctx: &mut FmtCtx) -> String {
    let mut out = String::new();
    let mut prev_was_import = false;
    let mut prev_was_extern = false;
    for (idx, item) in prog.items.iter().enumerate() {
        let is_import = matches!(item, TopItem::Import(_));
        let is_extern = matches!(item, TopItem::Func(f) if f.extern_c.is_some());
        if idx > 0 && !(prev_was_import && is_import) && !(prev_was_extern && is_extern) {
            out.push('\n');
        }
        fmt_top_item(item, 0, usize::MAX, ctx, &mut out);
        prev_was_import = is_import;
        prev_was_extern = is_extern;
    }
    ctx.emit_remaining(0, &mut out);
    out
}

fn fmt_type_params(type_params: &[String], type_bounds: &[(String, Vec<String>)]) -> String {
    if type_params.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = type_params
        .iter()
        .map(|tp| {
            if let Some((_, bounds)) = type_bounds.iter().find(|(k, _)| k == tp) {
                format!("{tp}: {}", bounds.join(" + "))
            } else {
                tp.clone()
            }
        })
        .collect();
    format!("<{}>", parts.join(", "))
}

fn fmt_func_header(f: &FuncDef, impl_target: Option<&str>) -> String {
    let params: Vec<String> = f
        .params
        .iter()
        .map(|p| {
            let mut prefix = String::new();
            if p.is_move {
                prefix.push_str("move ");
            }
            if p.is_mut && p.access != ParamAccess::NoaliasMut {
                prefix.push_str("mut ");
            }
            match p.access {
                ParamAccess::Legacy => {}
                ParamAccess::Readonly => prefix.push_str("readonly "),
                ParamAccess::NoaliasReadonly => prefix.push_str("noalias readonly "),
                ParamAccess::NoaliasMut => prefix.push_str("noalias mut "),
            }
            if p.name == "self" && impl_target.is_some() {
                format!("{prefix}self")
            } else {
                format!("{prefix}{}: {}", p.name, p.ty.display())
            }
        })
        .collect();
    let tp_part = fmt_type_params(&f.type_params, &f.type_bounds);
    let ret_part = if f.ret == Type::Void {
        String::new()
    } else {
        format!(" -> {}", f.ret.display())
    };
    let needs_part = if f.needs.is_empty() {
        String::new()
    } else {
        format!(" needs {{ {} }}", f.needs.join(", "))
    };
    if let Some(target) = &f.drop_target {
        let params = f.params.iter().map(|p| {
            let mode = if p.is_move { "move " } else if p.is_mut { "mut " } else { "" };
            if p.ty == *target { format!("{mode}{}", p.name) } else { format!("{mode}{}: {}", p.name, p.ty.display()) }
        }).collect::<Vec<_>>();
        return format!("drop {}({}){ret_part}{needs_part}", target.display(), params.join(", "));
    }
    let vis_part = if f.is_priv { "priv " } else { "" };
    format!("{vis_part}fn {}{tp_part}({}){ret_part}{needs_part}", f.name, params.join(", "))
}

fn fmt_func(f: &FuncDef, indent: usize, impl_target: Option<&str>, outer_close: usize, ctx: &mut FmtCtx, out: &mut String) {
    let pad = " ".repeat(indent);
    ctx.emit_before(f.line, indent, out);
    if f.extern_c.is_some() {
        let vis_part = if f.is_priv { "priv " } else { "" };
        let params: Vec<String> = f
            .params
            .iter()
            .map(|p| format!("{}: {}", p.name, p.ty.display()))
            .collect();
        let ret_part = if f.ret == Type::Void {
            String::new()
        } else {
            format!(" -> {}", f.ret.display())
        };
        let text = format!("{pad}{vis_part}extern \"C\" fn {}({}){ret_part}", f.name, params.join(", "));
        ctx.write_line(&text, f.line, f.line < outer_close, out);
        return;
    }
    let (open_line, close_line) = ctx.take_span(f.line).unwrap_or((f.line, f.line));
    ctx.write_open(&format!("{pad}{} {{", fmt_func_header(f, impl_target)), open_line, close_line, out);
    let bpad = " ".repeat(indent + 4);
    for req in &f.requires {
        ctx.emit_before(req.line, indent + 4, out);
        ctx.write_line(&format!("{bpad}requires {}", fmt_expr(req, 0, false)), req.line, req.line < close_line, out);
    }
    for ens in &f.ensures {
        ctx.emit_before(ens.line, indent + 4, out);
        ctx.write_line(&format!("{bpad}ensures {}", fmt_expr(ens, 0, false)), ens.line, ens.line < close_line, out);
    }
    fmt_stmts(&f.body, indent + 4, close_line, ctx, out);
    ctx.write_close(&pad, indent, close_line, close_line < outer_close, out);
}

fn fmt_top_item(item: &TopItem, indent: usize, outer_close: usize, ctx: &mut FmtCtx, out: &mut String) {
    let pad = " ".repeat(indent);
    match item {
        TopItem::Import(imp) => {
            ctx.emit_before(imp.line, indent, out);
            let bare = !imp.path.is_empty()
                && !imp.path.contains(char::is_whitespace)
                && !imp.path.contains("//")
                && !imp.path.contains("/*")
                && !imp.path.contains(';')
                && lexer::lex(&imp.path).is_ok_and(|ts| ts.iter().all(|t| {
                    matches!(t.kind, TokKind::Ident(_) | TokKind::Dot | TokKind::DotDot | TokKind::Minus
                        | TokKind::Slash | TokKind::Newline | TokKind::Eof)
                }));
            let alias_part = match &imp.alias {
                Some(a) => format!(" as {a}"),
                None => String::new(),
            };
            let text = if bare {
                format!("{pad}import {}{alias_part}", imp.path)
            } else {
                format!("{pad}import \"{}\"{alias_part}", escape_str_text(&imp.path))
            };
            ctx.write_line(&text, imp.line, imp.line < outer_close, out);
        }
        TopItem::Module(name, items, line) => {
            ctx.emit_before(*line, indent, out);
            let (open_line, close_line) = ctx.take_span(*line).unwrap_or((*line, *line));
            ctx.write_open(&format!("{pad}module {name} {{"), open_line, close_line, out);
            for (idx, child) in items.iter().enumerate() {
                if idx > 0 {
                    out.push('\n');
                }
                fmt_top_item(child, indent + 4, close_line, ctx, out);
            }
            ctx.write_close(&pad, indent, close_line, close_line < outer_close, out);
        }
        TopItem::Struct(s) => {
            ctx.emit_before(s.line, indent, out);
            let (open_line, close_line) = ctx.take_span(s.line).unwrap_or((s.line, s.line));
            let tp = if s.type_params.is_empty() {
                String::new()
            } else {
                format!("<{}>", s.type_params.join(", "))
            };
            let header = if s.linear {
                format!("{pad}linear struct {}{tp} {{", s.name)
            } else if s.value {
                format!("{pad}value struct {}{tp} {{", s.name)
            } else {
                format!("{pad}struct {}{tp} {{", s.name)
            };
            ctx.write_open(&header, open_line, close_line, out);
            let fpad = " ".repeat(indent + 4);
            for (idx, f) in s.fields.iter().enumerate() {
                if let Some(ref ja) = f.json {
                    ctx.emit_before(ja.line, indent + 4, out);
                    let mut parts = Vec::new();
                    if let Some(ref rename) = ja.rename {
                        parts.push(format!("\"{}\"", escape_str_text(rename)));
                    }
                    if let Some(ref def_expr) = ja.default {
                        parts.push(format!("default: {}", fmt_expr(def_expr, 0, false)));
                    }
                    ctx.write_line(
                        &format!("{fpad}@json({})", parts.join(", ")),
                        ja.line,
                        ja.line < f.line && ja.line < close_line,
                        out,
                    );
                }
                ctx.emit_before(f.line, indent + 4, out);
                let same_next = s.fields.get(idx + 1).is_some_and(|n| n.line == f.line);
                ctx.write_line(
                    &format!("{fpad}{}: {}", f.name, f.ty.display()),
                    f.line,
                    !same_next && f.line < close_line,
                    out,
                );
            }
            for (idx, inv) in s.invariants.iter().enumerate() {
                ctx.emit_before(inv.line, indent + 4, out);
                let same_next = s.invariants.get(idx + 1).is_some_and(|n| n.line == inv.line);
                ctx.write_line(
                    &format!("{fpad}invariant {}", fmt_expr(inv, 0, false)),
                    inv.line,
                    !same_next && inv.line < close_line,
                    out,
                );
            }
            ctx.write_close(&pad, indent, close_line, close_line < outer_close, out);
        }
        TopItem::Enum(e) => {
            if let Some(case) = e.json_case {
                if let Some(mode) = case.attr_name() {
                    let attr_line = e.json_attr_line.unwrap_or(e.line);
                    ctx.emit_before(attr_line, indent, out);
                    ctx.write_line(
                        &format!("{pad}@json({mode})"),
                        attr_line,
                        attr_line < e.line && attr_line < outer_close,
                        out,
                    );
                }
            }
            ctx.emit_before(e.line, indent, out);
            let (open_line, close_line) = ctx.take_span(e.line).unwrap_or((e.line, e.line));
            ctx.write_open(&format!("{pad}enum {} {{", e.name), open_line, close_line, out);
            let vpad = " ".repeat(indent + 4);
            for (idx, v) in e.variants.iter().enumerate() {
                ctx.emit_before(v.line, indent + 4, out);
                let same_next = e.variants.get(idx + 1).is_some_and(|n| n.line == v.line);
                let text = if v.fields.is_empty() {
                    format!("{vpad}{}", v.name)
                } else {
                    let ts: Vec<String> = v.fields.iter().map(Type::display).collect();
                    format!("{vpad}{}({})", v.name, ts.join(", "))
                };
                ctx.write_line(&text, v.line, !same_next && v.line < close_line, out);
            }
            ctx.write_close(&pad, indent, close_line, close_line < outer_close, out);
        }
        TopItem::Trait(tr) => {
            ctx.emit_before(tr.line, indent, out);
            let (open_line, close_line) = ctx.take_span(tr.line).unwrap_or((tr.line, tr.line));
            let keyword = if tr.is_effect { "effect" } else { "trait" };
            ctx.write_open(&format!("{pad}{keyword} {} {{", tr.name), open_line, close_line, out);
            let mpad = " ".repeat(indent + 4);
            for (idx, m) in tr.methods.iter().enumerate() {
                ctx.emit_before(m.line, indent + 4, out);
                let same_next = tr.methods.get(idx + 1).is_some_and(|n| n.line == m.line);
                ctx.write_line(
                    &format!("{mpad}{}", fmt_func_header(m, Some("Self"))),
                    m.line,
                    !same_next && m.line < close_line,
                    out,
                );
            }
            ctx.write_close(&pad, indent, close_line, close_line < outer_close, out);
        }
        TopItem::Impl(imp) => {
            ctx.emit_before(imp.line, indent, out);
            let (open_line, close_line) = ctx.take_span(imp.line).unwrap_or((imp.line, imp.line));
            let for_part = match &imp.trait_name {
                Some(tr) => format!("{tr} for "),
                None => String::new(),
            };
            let header = if imp.type_params.is_empty() {
                format!("{pad}impl {for_part}{} {{", imp.struct_name)
            } else {
                let tp = imp.type_params.join(", ");
                format!("{pad}impl<{tp}> {for_part}{}<{tp}> {{", imp.struct_name)
            };
            ctx.write_open(&header, open_line, close_line, out);
            for (idx, m) in imp.methods.iter().enumerate() {
                if idx > 0 {
                    out.push('\n');
                }
                fmt_func(m, indent + 4, Some(&imp.struct_name), close_line, ctx, out);
            }
            ctx.write_close(&pad, indent, close_line, close_line < outer_close, out);
        }
        TopItem::Func(f) => {
            fmt_func(f, indent, None, outer_close, ctx, out);
        }
        TopItem::Test(t) => {
            ctx.emit_before(t.line, indent, out);
            let (open_line, close_line) = ctx.take_span(t.line).unwrap_or((t.line, t.line));
            let prov_part = if t.providers.is_empty() {
                String::new()
            } else {
                let ps: Vec<String> = t
                    .providers
                    .iter()
                    .map(|p| {
                        if p.args.is_empty() {
                            p.name.clone()
                        } else {
                            let args: Vec<String> = p.args.iter().map(|a| fmt_expr(a, 0, false)).collect();
                            format!("{}({})", p.name, args.join(", "))
                        }
                    })
                    .collect();
                format!(" with {}", ps.join(", "))
            };
            ctx.write_open(&format!("{pad}test \"{}\"{prov_part} {{", escape_str_text(&t.name)), open_line, close_line, out);
            fmt_stmts(&t.body, indent + 4, close_line, ctx, out);
            ctx.write_close(&pad, indent, close_line, close_line < outer_close, out);
        }
        TopItem::Fuzz(fz) => {
            ctx.emit_before(fz.line, indent, out);
            let (open_line, close_line) = ctx.take_span(fz.line).unwrap_or((fz.line, fz.line));
            let params: Vec<String> = fz
                .params
                .iter()
                .map(|p| match p.range {
                    Some((lo, hi)) => format!("{}: {} in {lo}..{hi}", p.name, p.ty.display()),
                    None => format!("{}: {}", p.name, p.ty.display()),
                })
                .collect();
            ctx.write_open(&format!("{pad}fuzz \"{}\"({}) {{", escape_str_text(&fz.name), params.join(", ")), open_line, close_line, out);
            fmt_stmts(&fz.body, indent + 4, close_line, ctx, out);
            ctx.write_close(&pad, indent, close_line, close_line < outer_close, out);
        }
    }
}

fn fmt_stmts(stmts: &[Stmt], indent: usize, outer_close: usize, ctx: &mut FmtCtx, out: &mut String) {
    let pad = " ".repeat(indent);
    for (idx, s) in stmts.iter().enumerate() {
        let same_next = stmts.get(idx + 1).is_some_and(|n| n.line == s.line);
        let allow_trail = !same_next && s.line < outer_close;
        ctx.emit_before(s.line, indent, out);
        match &s.kind {
            StmtKind::Handle(effect, provider, body) => {
                let (open, close) = ctx.take_span(s.line).unwrap_or((s.line, s.line));
                ctx.write_open(&format!("{pad}handle {effect} with {} {{", fmt_expr(provider, 0, false)), open, close, out);
                fmt_stmts(body, indent + 4, close, ctx, out);
                ctx.write_close(&pad, indent, close, close < outer_close, out);
            }
            StmtKind::Block(_) => unreachable!("internal block in source formatter"),
            StmtKind::Let(name, is_mut, ty_ann, e) | StmtKind::ScopedLet(name, is_mut, ty_ann, e) => {
                let qualifier = if matches!(s.kind, StmtKind::ScopedLet(..)) { "scoped " } else { "" };
                let mut_s = if *is_mut { "mut " } else { "" };
                let ty_s = match ty_ann {
                    Some(t) => format!(": {}", t.display()),
                    None => String::new(),
                };
                ctx.write_line(&format!("{pad}{qualifier}let {mut_s}{name}{ty_s} = {}", fmt_expr(e, 0, false)), s.line, allow_trail, out);
            }
            StmtKind::LetTuple(binds, ty_ann, e) => {
                let parts: Vec<String> = binds
                    .iter()
                    .map(|b| if b.is_mut { format!("mut {}", b.name) } else { b.name.clone() })
                    .collect();
                let ty_s = match ty_ann {
                    Some(t) => format!(": {}", t.display()),
                    None => String::new(),
                };
                ctx.write_line(&format!("{pad}let ({}){ty_s} = {}", parts.join(", "), fmt_expr(e, 0, false)), s.line, allow_trail, out);
            }
            StmtKind::Assign(name, e) => {
                ctx.write_line(&format!("{pad}{name} = {}", fmt_expr(e, 0, false)), s.line, allow_trail, out);
            }
            StmtKind::FieldAssign(base, field, e) => {
                ctx.write_line(&format!("{pad}{}.{field} = {}", fmt_expr(base, 13, false), fmt_expr(e, 0, false)), s.line, allow_trail, out);
            }
            StmtKind::IndexAssign(base, idx, e) => {
                ctx.write_line(
                    &format!(
                        "{pad}{}[{}] = {}",
                        fmt_expr(base, 13, false),
                        fmt_expr(idx, 0, false),
                        fmt_expr(e, 0, false)
                    ),
                    s.line,
                    allow_trail,
                    out,
                );
            }
            StmtKind::CompoundAssign(target, op, e) => {
                let sym = match op {
                    BinOp::Add => "+=",
                    BinOp::Sub => "-=",
                    BinOp::Mul => "*=",
                    BinOp::Div => "/=",
                    _ => unreachable!(),
                };
                let text = match target {
                    CompoundTarget::Var(name) => format!("{pad}{name} {sym} {}", fmt_expr(e, 0, false)),
                    CompoundTarget::Field(base, field) => {
                        format!("{pad}{}.{field} {sym} {}", fmt_expr(base, 13, false), fmt_expr(e, 0, false))
                    }
                    CompoundTarget::Index(base, idx) => format!(
                        "{pad}{}[{}] {sym} {}",
                        fmt_expr(base, 13, false),
                        fmt_expr(idx, 0, false),
                        fmt_expr(e, 0, false)
                    ),
                };
                ctx.write_line(&text, s.line, allow_trail, out);
            }
            StmtKind::If(cond, then_b, else_b) => {
                let (open_line, close_line) = ctx.take_span(s.line).unwrap_or((s.line, s.line));
                ctx.write_open(&format!("{pad}if {} {{", fmt_expr(cond, 0, false)), open_line, close_line, out);
                fmt_stmts(then_b, indent + 4, close_line, ctx, out);
                fmt_else(else_b, indent, close_line, outer_close, same_next, ctx, out);
            }
            StmtKind::While(cond, invs, body) => {
                let (open_line, close_line) = ctx.take_span(s.line).unwrap_or((s.line, s.line));
                ctx.write_open(&format!("{pad}while {} {{", fmt_expr(cond, 0, false)), open_line, close_line, out);
                let ip = " ".repeat(indent + 4);
                for inv in invs {
                    ctx.emit_before(inv.line, indent + 4, out);
                    ctx.write_line(&format!("{ip}invariant {}", fmt_expr(inv, 0, false)), inv.line, inv.line < close_line, out);
                }
                fmt_stmts(body, indent + 4, close_line, ctx, out);
                ctx.write_close(&pad, indent, close_line, !same_next && close_line < outer_close, out);
            }
            StmtKind::WhileLet { pat, expr, body } => {
                let (open_line, close_line) = ctx.take_span(s.line).unwrap_or((s.line, s.line));
                ctx.write_open(
                    &format!("{pad}while let {} = {} {{", fmt_pattern(pat), fmt_expr(expr, 0, false)),
                    open_line,
                    close_line,
                    out,
                );
                fmt_stmts(body, indent + 4, close_line, ctx, out);
                ctx.write_close(&pad, indent, close_line, !same_next && close_line < outer_close, out);
            }
            StmtKind::For(var, iter, invs, body) => {
                let (open_line, close_line) = ctx.take_span(s.line).unwrap_or((s.line, s.line));
                ctx.write_open(&format!("{pad}for {var} in {} {{", fmt_expr(iter, 0, false)), open_line, close_line, out);
                let ip = " ".repeat(indent + 4);
                for inv in invs {
                    ctx.emit_before(inv.line, indent + 4, out);
                    ctx.write_line(&format!("{ip}invariant {}", fmt_expr(inv, 0, false)), inv.line, inv.line < close_line, out);
                }
                fmt_stmts(body, indent + 4, close_line, ctx, out);
                ctx.write_close(&pad, indent, close_line, !same_next && close_line < outer_close, out);
            }
            StmtKind::ForRange(var, start, end, inclusive, invs, body) => {
                let (open_line, close_line) = ctx.take_span(s.line).unwrap_or((s.line, s.line));
                let op = if *inclusive { "..=" } else { ".." };
                ctx.write_open(
                    &format!(
                        "{pad}for {var} in {}{op}{} {{",
                        fmt_expr(start, 0, false),
                        fmt_expr(end, 0, false)
                    ),
                    open_line,
                    close_line,
                    out,
                );
                let ip = " ".repeat(indent + 4);
                for inv in invs {
                    ctx.emit_before(inv.line, indent + 4, out);
                    ctx.write_line(&format!("{ip}invariant {}", fmt_expr(inv, 0, false)), inv.line, inv.line < close_line, out);
                }
                fmt_stmts(body, indent + 4, close_line, ctx, out);
                ctx.write_close(&pad, indent, close_line, !same_next && close_line < outer_close, out);
            }
            StmtKind::Break => {
                ctx.write_line(&format!("{pad}break"), s.line, allow_trail, out);
            }
            StmtKind::Continue => {
                ctx.write_line(&format!("{pad}continue"), s.line, allow_trail, out);
            }
            StmtKind::Match(scrut, arms) => {
                let (open_line, close_line) = ctx.take_span(s.line).unwrap_or((s.line, s.line));
                ctx.write_open(&format!("{pad}match {} {{", fmt_expr(scrut, 0, false)), open_line, close_line, out);
                let apad = " ".repeat(indent + 4);
                for (aidx, arm) in arms.iter().enumerate() {
                    ctx.emit_before(arm.line, indent + 4, out);
                    let arm_close = arms.get(aidx + 1).map(|a| a.line).unwrap_or(close_line);
                    let arm_header_trail = arm.body.first().is_none_or(|b| b.line > arm.line);
                    ctx.write_open(
                        &format!("{apad}{} {{", fmt_pattern(&arm.pattern)),
                        arm.line,
                        if arm_header_trail { arm_close } else { arm.line },
                        out,
                    );
                    fmt_stmts(&arm.body, indent + 8, arm_close, ctx, out);
                    let _ = writeln!(out, "{apad}}}");
                }
                ctx.write_close(&pad, indent, close_line, !same_next && close_line < outer_close, out);
            }
            StmtKind::Arena(body) => {
                let (open_line, close_line) = ctx.take_span(s.line).unwrap_or((s.line, s.line));
                ctx.write_open(&format!("{pad}arena {{"), open_line, close_line, out);
                fmt_stmts(body, indent + 4, close_line, ctx, out);
                ctx.write_close(&pad, indent, close_line, !same_next && close_line < outer_close, out);
            }
            StmtKind::Scope(body) => {
                let (open_line, close_line) = ctx.take_span(s.line).unwrap_or((s.line, s.line));
                ctx.write_open(&format!("{pad}scope {{"), open_line, close_line, out);
                fmt_stmts(body, indent + 4, close_line, ctx, out);
                ctx.write_close(&pad, indent, close_line, !same_next && close_line < outer_close, out);
            }
            StmtKind::Lock { mutex, binding, is_mut, body } => {
                let (open_line, close_line) = ctx.take_span(s.line).unwrap_or((s.line, s.line));
                let m = if *is_mut { "mut " } else { "" };
                ctx.write_open(&format!("{pad}lock {} as {m}{binding} {{", fmt_expr(mutex, 0, false)), open_line, close_line, out);
                fmt_stmts(body, indent + 4, close_line, ctx, out);
                ctx.write_close(&pad, indent, close_line, !same_next && close_line < outer_close, out);
            }
            StmtKind::Spawn(fname, args) => {
                ctx.write_line(&format!("{pad}spawn {fname}({})", fmt_call_args(args)), s.line, allow_trail, out);
            }
            StmtKind::Defer(body) => {
                let single_simple = body.len() == 1
                    && !ctx.has_before(body[0].line)
                    && matches!(
                        body[0].kind,
                        StmtKind::Let(..)
                            | StmtKind::ScopedLet(..)
                            | StmtKind::LetTuple(..)
                            | StmtKind::Assign(..)
                            | StmtKind::FieldAssign(..)
                            | StmtKind::IndexAssign(..)
                            | StmtKind::CompoundAssign(..)
                            | StmtKind::Spawn(..)
                            | StmtKind::Assert(..)
                            | StmtKind::Expr(_)
                    );
                if single_simple {
                    let mut inner = String::new();
                    fmt_stmts(body, 0, outer_close, ctx, &mut inner);
                    let _ = write!(out, "{pad}defer {inner}");
                } else {
                    ctx.write_open(&format!("{pad}defer {{"), s.line, outer_close, out);
                    fmt_stmts(body, indent + 4, outer_close, ctx, out);
                    let _ = writeln!(out, "{pad}}}");
                }
            }
            StmtKind::Assert(e) => {
                ctx.write_line(&format!("{pad}assert {}", fmt_expr(e, 0, false)), s.line, allow_trail, out);
            }
            StmtKind::Return(None) => {
                ctx.write_line(&format!("{pad}return"), s.line, allow_trail, out);
            }
            StmtKind::Return(Some(e)) => {
                ctx.write_line(&format!("{pad}return {}", fmt_expr(e, 0, false)), s.line, allow_trail, out);
            }
            StmtKind::Expr(e) => {
                ctx.write_line(&format!("{pad}{}", fmt_expr(e, 0, false)), s.line, allow_trail, out);
            }
        }
    }
}

fn fmt_else(
    else_b: &[Stmt],
    indent: usize,
    then_close: usize,
    outer_close: usize,
    same_next: bool,
    ctx: &mut FmtCtx,
    out: &mut String,
) {
    let pad = " ".repeat(indent);
    if else_b.is_empty() {
        ctx.write_close(&pad, indent, then_close, !same_next && then_close < outer_close, out);
        return;
    }
    ctx.emit_before(then_close, indent + 4, out);
    if else_b.len() == 1 {
        if let StmtKind::If(cond, then_b, nested_else) = &else_b[0].kind {
            let (open_line, close_line) = ctx.take_span(else_b[0].line).unwrap_or((else_b[0].line, else_b[0].line));
            ctx.write_open(&format!("{pad}}} else if {} {{", fmt_expr(cond, 0, false)), open_line, close_line, out);
            fmt_stmts(then_b, indent + 4, close_line, ctx, out);
            fmt_else(nested_else, indent, close_line, outer_close, same_next, ctx, out);
            return;
        }
    }
    let (open_line, close_line) = ctx.take_span(then_close).unwrap_or((then_close, then_close));
    ctx.write_open(&format!("{pad}}} else {{"), open_line, close_line, out);
    fmt_stmts(else_b, indent + 4, close_line, ctx, out);
    ctx.write_close(&pad, indent, close_line, !same_next && close_line < outer_close, out);
}

fn fmt_pattern(pat: &Pattern) -> String {
    match pat {
        Pattern::Wildcard => "_".into(),
        Pattern::Int(n) => n.to_string(),
        Pattern::Bool(b) => b.to_string(),
        Pattern::Variant(opt_e, vname, binds) => {
            let head = match opt_e {
                Some(e) => format!("{e}.{vname}"),
                None => vname.clone(),
            };
            if binds.is_empty() {
                head
            } else {
                format!("{head}({})", binds.join(", "))
            }
        }
    }
}

fn fmt_call_args(args: &[CallArg]) -> String {
    let parts: Vec<String> = args
        .iter()
        .map(|a| {
            let mut prefix = String::new();
            if a.is_move {
                prefix.push_str("move ");
            }
            if a.is_mut {
                prefix.push_str("mut ");
            }
            format!("{prefix}{}", fmt_expr(&a.expr, 0, false))
        })
        .collect();
    parts.join(", ")
}

fn bin_prec(op: BinOp) -> u8 {
    match op {
        BinOp::Implies => 1,
        BinOp::Or => 2,
        BinOp::And => 3,
        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => 4,
        BinOp::BitOr => 6,
        BinOp::BitXor => 7,
        BinOp::BitAnd => 8,
        BinOp::Shl | BinOp::Shr => 9,
        BinOp::Add | BinOp::Sub => 10,
        BinOp::Mul | BinOp::Div | BinOp::Mod => 11,
    }
}

fn bin_sym(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "+",
        BinOp::Sub => "-",
        BinOp::Mul => "*",
        BinOp::Div => "/",
        BinOp::Mod => "%",
        BinOp::BitAnd => "&",
        BinOp::BitOr => "|",
        BinOp::BitXor => "^",
        BinOp::Shl => "<<",
        BinOp::Shr => ">>",
        BinOp::Eq => "==",
        BinOp::Ne => "!=",
        BinOp::Lt => "<",
        BinOp::Le => "<=",
        BinOp::Gt => ">",
        BinOp::Ge => ">=",
        BinOp::And => "and",
        BinOp::Or => "or",
        BinOp::Implies => "=>",
    }
}

fn fmt_expr(e: &Expr, parent_prec: u8, is_right: bool) -> String {
    match &e.kind {
        ExprKind::Int(n) => n.to_string(),
        ExprKind::Float(x) => fmt_float(*x),
        ExprKind::Bool(b) => b.to_string(),
        ExprKind::Str(s) => format!("\"{}\"", escape_str_text(s)),
        ExprKind::RawStr(s, hashes) => {
            let h = "#".repeat(*hashes);
            format!("r{h}\"{s}\"{h}")
        }
        ExprKind::Interp(parts) => {
            let mut out = String::from("f\"");
            for p in parts {
                match p {
                    InterpPart::Text(t) => out.push_str(&escape_fstr_text(t)),
                    InterpPart::Expr(inner) => {
                        out.push('{');
                        let expr = fmt_expr(inner, 0, false);
                        if expr.starts_with('{') {
                            let _ = write!(out, "({expr})");
                        } else {
                            out.push_str(&expr);
                        }
                        out.push('}');
                    }
                }
            }
            out.push('"');
            out
        }
        ExprKind::Var(v) => v.clone(),
        ExprKind::Field(base, f) => format!("{}.{f}", fmt_expr(base, 13, false)),
        ExprKind::Index(base, idx) => format!("{}[{}]", fmt_expr(base, 13, false), fmt_expr(idx, 0, false)),
        ExprKind::Slice(base, start, end) => {
            let s = start.as_ref().map(|e| fmt_expr(e, 0, false)).unwrap_or_default();
            let e = end.as_ref().map(|e| fmt_expr(e, 0, false)).unwrap_or_default();
            format!("{}[{s}..{e}]", fmt_expr(base, 13, false))
        }
        ExprKind::MethodCall(base, m, args) => {
            format!("{}.{m}({})", fmt_expr(base, 13, false), fmt_call_args(args))
        }
        ExprKind::ListLit(items, Some(count)) => format!("[{}; {count}]", fmt_expr(&items[0], 0, false)),
        ExprKind::ListLit(items, None) => {
            let parts: Vec<String> = items.iter().map(|it| fmt_expr(it, 0, false)).collect();
            format!("[{}]", parts.join(", "))
        }
        ExprKind::TupleLit(items) => {
            let parts: Vec<String> = items.iter().map(|it| fmt_expr(it, 0, false)).collect();
            format!("({})", parts.join(", "))
        }
        ExprKind::MapLit(entries) => {
            let parts: Vec<String> = entries
                .iter()
                .map(|(k, v)| format!("{}: {}", fmt_expr(k, 0, false), fmt_expr(v, 0, false)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        ExprKind::Lambda(params, body) => {
            format!("|{}| {}", params.join(", "), fmt_expr(body, 0, false))
        }
        ExprKind::StructLit(name, targs, fields) => {
            let ts = if targs.is_empty() {
                String::new()
            } else {
                let ps: Vec<String> = targs.iter().map(Type::display).collect();
                format!("<{}>", ps.join(", "))
            };
            let parts: Vec<String> = fields
                .iter()
                .map(|(k, v)| format!("{k}: {}", fmt_expr(v, 0, false)))
                .collect();
            format!("{name}{ts}({})", parts.join(", "))
        }
        ExprKind::Call(name, targs, args) => {
            let ts = if targs.is_empty() {
                String::new()
            } else {
                let ps: Vec<String> = targs.iter().map(Type::display).collect();
                format!("<{}>", ps.join(", "))
            };
            format!("{name}{ts}({})", fmt_call_args(args))
        }
        ExprKind::TypeRef(name, targs) => {
            if targs.is_empty() {
                name.clone()
            } else {
                let ps: Vec<String> = targs.iter().map(Type::display).collect();
                format!("{name}<{}>", ps.join(", "))
            }
        }
        ExprKind::Try(inner) => format!("{}?", fmt_expr(inner, 13, false)),
        ExprKind::Old(inner) => format!("old({})", fmt_expr(inner, 0, false)),
        ExprKind::Quantifier { is_forall, var, start, end, inclusive, body } => {
            let kw = if *is_forall { "forall" } else { "exists" };
            let op = if *inclusive { "..=" } else { ".." };
            let s = format!(
                "{kw} {var} in {}{op}{} {{ {} }}",
                fmt_expr(start, 0, false),
                fmt_expr(end, 0, false),
                fmt_expr(body, 0, false)
            );
            if parent_prec > 0 { format!("({s})") } else { s }
        }
        ExprKind::If(cond, then_e, else_e) => {
            let mut s = format!("if {} {{ {} }}", fmt_expr(cond, 0, false), fmt_expr(then_e, 0, false));
            if let Some(el) = else_e {
                if matches!(el.kind, ExprKind::If(..)) {
                    let _ = write!(s, " else {}", fmt_expr(el, 0, false));
                } else {
                    let _ = write!(s, " else {{ {} }}", fmt_expr(el, 0, false));
                }
            }
            if parent_prec > 0 { format!("({s})") } else { s }
        }
        ExprKind::Lock { mutex, binding, is_mut, stmts, value } => {
            let m = if *is_mut { "mut " } else { "" };
            let s = if stmts.is_empty() {
                if let Some(v) = value {
                    format!("lock {} as {m}{binding} {{ {} }}", fmt_expr(mutex, 0, false), fmt_expr(v, 0, false))
                } else {
                    format!("lock {} as {m}{binding} {{}}", fmt_expr(mutex, 0, false))
                }
            } else {
                let mut buf = format!("lock {} as {m}{binding} {{\n", fmt_expr(mutex, 0, false));
                let mut sub_ctx = FmtCtx {
                    comments: Vec::new(),
                    cpos: 0,
                    spans: Vec::new(),
                    spos: 0,
                };
                fmt_stmts(stmts, 4, usize::MAX, &mut sub_ctx, &mut buf);
                if let Some(v) = value {
                    let _ = writeln!(buf, "    {}", fmt_expr(v, 0, false));
                }
                buf.push('}');
                buf
            };
            if parent_prec > 0 { format!("({s})") } else { s }
        }
        ExprKind::Match(scrut, arms) => {
            let all_inline = arms.iter().all(|a| {
                (a.stmts.is_empty() && a.value.is_some())
                    || (a.value.is_none()
                        && a.stmts.len() == 1
                        && matches!(a.stmts[0].kind, StmtKind::Return(_) | StmtKind::Break | StmtKind::Continue))
            });
            let s = if all_inline {
                let parts: Vec<String> = arms
                    .iter()
                    .map(|a| {
                        let rhs = if let Some(v) = &a.value {
                            fmt_expr(v, 0, false)
                        } else {
                            match &a.stmts[0].kind {
                                StmtKind::Return(Some(e)) => format!("return {}", fmt_expr(e, 0, false)),
                                StmtKind::Return(None) => "return".into(),
                                StmtKind::Break => "break".into(),
                                StmtKind::Continue => "continue".into(),
                                _ => unreachable!(),
                            }
                        };
                        format!("{} => {rhs}", fmt_pattern(&a.pattern))
                    })
                    .collect();
                format!("match {} {{ {} }}", fmt_expr(scrut, 0, false), parts.join(", "))
            } else {
                let mut buf = format!("match {} {{\n", fmt_expr(scrut, 0, false));
                for a in arms {
                    let pat = fmt_pattern(&a.pattern);
                    if a.stmts.is_empty() {
                        if let Some(v) = &a.value {
                            let _ = writeln!(buf, "    {pat} => {}", fmt_expr(v, 0, false));
                        } else {
                            let _ = writeln!(buf, "    {pat} {{}}");
                        }
                    } else if a.value.is_none()
                        && a.stmts.len() == 1
                        && matches!(a.stmts[0].kind, StmtKind::Return(_) | StmtKind::Break | StmtKind::Continue)
                    {
                        let rhs = match &a.stmts[0].kind {
                            StmtKind::Return(Some(e)) => format!("return {}", fmt_expr(e, 0, false)),
                            StmtKind::Return(None) => "return".into(),
                            StmtKind::Break => "break".into(),
                            StmtKind::Continue => "continue".into(),
                            _ => unreachable!(),
                        };
                        let _ = writeln!(buf, "    {pat} => {rhs}");
                    } else {
                        let _ = writeln!(buf, "    {pat} => {{");
                        let mut empty_ctx = FmtCtx {
                            comments: Vec::new(),
                            cpos: 0,
                            spans: Vec::new(),
                            spos: 0,
                        };
                        fmt_stmts(&a.stmts, 8, usize::MAX, &mut empty_ctx, &mut buf);
                        if let Some(v) = &a.value {
                            let _ = writeln!(buf, "        {}", fmt_expr(v, 0, false));
                        }
                        let _ = writeln!(buf, "    }}");
                    }
                }
                buf.push('}');
                buf
            };
            if parent_prec > 0 { format!("({s})") } else { s }
        }
        ExprKind::Pipe(l, r) => {
            let prec = 5u8;
            let ls = fmt_expr(l, prec, false);
            let rs = fmt_expr(r, prec, true);
            let s = format!("{ls} |> {rs}");
            let need_parens = prec < parent_prec || (is_right && prec == parent_prec);
            if need_parens { format!("({s})") } else { s }
        }
        ExprKind::Unary(UnOp::Neg, inner) => {
            let s = format!("-{}", fmt_expr(inner, 12, false));
            if 12 < parent_prec { format!("({s})") } else { s }
        }
        ExprKind::Unary(UnOp::Not, inner) => {
            let s = format!("not {}", fmt_expr(inner, 12, false));
            if 12 < parent_prec { format!("({s})") } else { s }
        }
        ExprKind::Binary(op, l, r) => {
            let prec = bin_prec(*op);
            let ls = fmt_expr(l, prec, false);
            let rs = fmt_expr(r, prec, true);
            let s = format!("{ls} {} {rs}", bin_sym(*op));
            let need_parens = prec < parent_prec || (is_right && prec == parent_prec);
            if need_parens { format!("({s})") } else { s }
        }
    }
}
