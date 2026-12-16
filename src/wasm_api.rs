use std::alloc::{Layout, alloc, dealloc};
use std::cell::RefCell;
use std::fmt::Write as _;

use crate::{ast, check, collect_loop_invariants, escape_json, fmt, mir, mir_regions, modules, uses_arena, wasm};

struct ResultBuffer(RefCell<Vec<u8>>);

unsafe impl Sync for ResultBuffer {}

static RESULT: ResultBuffer = ResultBuffer(RefCell::new(Vec::new()));

fn set_result(bytes: Vec<u8>) {
    *RESULT.0.borrow_mut() = bytes;
}

fn read_input(ptr: i32, len: i32) -> Result<String, String> {
    if len <= 0 {
        return Ok(String::new());
    }
    if ptr == 0 {
        return Err("null input pointer".into());
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
    std::str::from_utf8(slice)
        .map(str::to_string)
        .map_err(|_| "input is not valid UTF-8".into())
}

fn extract_line(msg: &str) -> usize {
    if let Some(rest) = msg.strip_prefix("line ") {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(n) = digits.parse::<usize>() {
            return n.max(1);
        }
    }
    1
}

fn parse_source(src: &str) -> Result<ast::Program, String> {
    modules::load_program_from_source(src)
}

fn count_contracts(prog: &ast::Program) -> usize {
    let mut count = 0usize;
    for s in &prog.structs {
        count += s.invariants.len();
    }
    for f in &prog.funcs {
        count += f.requires.len() + f.ensures.len();
        let mut invs = Vec::new();
        collect_loop_invariants(&f.body, &mut invs);
        count += invs.len();
    }
    for imp in &prog.impls {
        for m in &imp.methods {
            count += m.requires.len() + m.ensures.len();
            let mut invs = Vec::new();
            collect_loop_invariants(&m.body, &mut invs);
            count += invs.len();
        }
    }
    count
}

fn format_diagnostics_json(ok: bool, diags: &[check::Diagnostic], summary: &str) -> String {
    let items: Vec<String> = diags
        .iter()
        .map(|d| {
            let hint_json = match &d.hint {
                Some(h) => format!("\"{}\"", escape_json(h)),
                None => "null".into(),
            };
            format!(
                "{{\"code\":\"{}\",\"message\":\"{}\",\"hint\":{},\"line\":{},\"col\":1}}",
                escape_json(d.code),
                escape_json(&d.message),
                hint_json,
                d.line
            )
        })
        .collect();
    format!(
        "{{\"ok\":{},\"diagnostics\":[{}],\"summary\":\"{}\"}}",
        ok,
        items.join(","),
        escape_json(summary)
    )
}

fn format_inspect(prog: &ast::Program) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "=== MAGIC HUMAN AUDIT VIEW: <memory> ===\n");
    let mut modules: Vec<Option<String>> = Vec::new();
    for s in &prog.structs {
        if !modules.contains(&s.module) {
            modules.push(s.module.clone());
        }
    }
    for e in &prog.enums {
        if !modules.contains(&e.module) {
            modules.push(e.module.clone());
        }
    }
    for f in &prog.funcs {
        if !modules.contains(&f.module) {
            modules.push(f.module.clone());
        }
    }
    for imp in &prog.impls {
        if !modules.contains(&imp.module) {
            modules.push(imp.module.clone());
        }
    }
    for m in &modules {
        match m {
            Some(mname) => {
                let _ = writeln!(out, "module {mname} {{");
            }
            None => {
                let _ = writeln!(out, "module <root> {{");
            }
        }
        for s in prog.structs.iter().filter(|s| &s.module == m) {
            let tag = if s.linear {
                "linear struct (must be consumed inside owning module)"
            } else {
                "struct"
            };
            let tp = if s.type_params.is_empty() {
                String::new()
            } else {
                format!("<{}>", s.type_params.join(", "))
            };
            let fs: Vec<String> = s
                .fields
                .iter()
                .map(|f| format!("{}: {}", f.name, f.ty.display()))
                .collect();
            let _ = writeln!(out, "  {tag} {}{tp} {{ {} }}", s.name, fs.join(", "));
            for inv in &s.invariants {
                let _ = writeln!(out, "      invariant {}", inv.fmt_clean());
            }
        }
        for e in prog.enums.iter().filter(|e| &e.module == m) {
            let vs: Vec<String> = e
                .variants
                .iter()
                .map(|v| {
                    if v.fields.is_empty() {
                        v.name.clone()
                    } else {
                        let ts: Vec<String> = v.fields.iter().map(ast::Type::display).collect();
                        format!("{}({})", v.name, ts.join(", "))
                    }
                })
                .collect();
            let _ = writeln!(out, "  enum {} {{ {} }}", e.name, vs.join(", "));
        }
        for f in prog.funcs.iter().filter(|f| &f.module == m) {
            let ps: Vec<String> = f
                .params
                .iter()
                .map(|p| {
                    let mut pref = String::new();
                    if p.is_move {
                        pref.push_str("move ");
                    }
                    if p.is_mut {
                        pref.push_str("mut ");
                    }
                    format!("{pref}{}: {}", p.name, p.ty.display())
                })
                .collect();
            let mut meta_parts = Vec::new();
            if f.needs.is_empty() {
                meta_parts.push("pure (no I/O)".to_string());
            } else {
                meta_parts.push(format!("needs {{ {} }}", f.needs.join(", ")));
            }
            if uses_arena(&f.body) {
                meta_parts.push("arena".to_string());
            }
            let tp = if f.type_params.is_empty() {
                String::new()
            } else {
                format!("<{}>", f.type_params.join(", "))
            };
            let vis = if f.is_priv { "priv " } else { "" };
            let ext = if f.extern_c.is_some() { "extern \"C\" " } else { "" };
            let _ = writeln!(
                out,
                "  {vis}{ext}fn {}{tp}({}) -> {}  |  {}",
                f.name,
                ps.join(", "),
                f.ret.display(),
                meta_parts.join("  ")
            );
            for r in &f.requires {
                let _ = writeln!(out, "      requires  {}", r.fmt_clean());
            }
            for e in &f.ensures {
                let _ = writeln!(out, "      ensures   {}", e.fmt_clean());
            }
            let mut invs = Vec::new();
            collect_loop_invariants(&f.body, &mut invs);
            for inv in invs {
                let _ = writeln!(out, "      invariant {}", inv.fmt_clean());
            }
        }
        for imp in prog.impls.iter().filter(|i| &i.module == m) {
            if imp.type_params.is_empty() {
                let _ = writeln!(out, "  impl {} {{", imp.struct_name);
            } else {
                let tp = imp.type_params.join(", ");
                let _ = writeln!(out, "  impl<{tp}> {}<{tp}> {{", imp.struct_name);
            }
            for f in &imp.methods {
                let ps: Vec<String> = f
                    .params
                    .iter()
                    .map(|p| {
                        let mut pref = String::new();
                        if p.is_move {
                            pref.push_str("move ");
                        }
                        if p.is_mut {
                            pref.push_str("mut ");
                        }
                        if p.name == "self" {
                            format!("{pref}self")
                        } else {
                            format!("{pref}{}: {}", p.name, p.ty.display())
                        }
                    })
                    .collect();
                let _ = writeln!(out, "    fn {}({}) -> {}", f.name, ps.join(", "), f.ret.display());
            }
            let _ = writeln!(out, "  }}");
        }
        let _ = writeln!(out, "}}\n");
    }
    if !prog.tests.is_empty() {
        let _ = writeln!(out, "tests ({}):", prog.tests.len());
        for t in &prog.tests {
            let _ = writeln!(out, "  test \"{}\"", t.name);
        }
    }
    if !prog.fuzzes.is_empty() {
        let _ = writeln!(out, "fuzz tests ({}):", prog.fuzzes.len());
        for fz in &prog.fuzzes {
            let ps: Vec<String> = fz
                .params
                .iter()
                .map(|p| match p.range {
                    Some((lo, hi)) => format!("{}: {} in {lo}..{hi}", p.name, p.ty.display()),
                    None => format!("{}: {}", p.name, p.ty.display()),
                })
                .collect();
            let _ = writeln!(out, "  fuzz \"{}\"({})", fz.name, ps.join(", "));
        }
    }
    out
}

#[unsafe(no_mangle)]
pub extern "C" fn magic_alloc(len: i32) -> i32 {
    if len <= 0 {
        return 0;
    }
    let Ok(layout) = Layout::from_size_align(len as usize, 1) else {
        return 0;
    };
    unsafe { alloc(layout) as i32 }
}

#[unsafe(no_mangle)]
pub extern "C" fn magic_free(ptr: i32, len: i32) {
    if ptr == 0 || len <= 0 {
        return;
    }
    if let Ok(layout) = Layout::from_size_align(len as usize, 1) {
        unsafe { dealloc(ptr as *mut u8, layout) };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn magic_result_ptr() -> i32 {
    RESULT.0.borrow().as_ptr() as i32
}

#[unsafe(no_mangle)]
pub extern "C" fn magic_result_len() -> i32 {
    RESULT.0.borrow().len() as i32
}

#[unsafe(no_mangle)]
pub extern "C" fn magic_check_json(ptr: i32, len: i32) -> i32 {
    let src = match read_input(ptr, len) {
        Ok(s) => s,
        Err(e) => {
            let d = vec![check::Diagnostic {
                code: "invalid_utf8",
                line: 1,
                func: "<input>".into(),
                message: e,
                hint: None,
            }];
            set_result(format_diagnostics_json(false, &d, "invalid UTF-8 input").into_bytes());
            return 1;
        }
    };
    let mut prog = match parse_source(&src) {
        Ok(p) => p,
        Err(e) => {
            let d = vec![check::Diagnostic {
                code: "parse_error",
                line: extract_line(&e),
                func: "<parse>".into(),
                message: e,
                hint: None,
            }];
            set_result(format_diagnostics_json(false, &d, "parse failed").into_bytes());
            return 1;
        }
    };
    let expr_count = ast::assign_expr_ids(&mut prog);
    let (mut diags, type_info, concrete_prog) = check::check_program(&prog, expr_count);
    if diags.is_empty() {
        let mir_prog = mir::lower_program(&concrete_prog, &type_info);
        diags.extend(mir_regions::check(&mir_prog));
    }
    if !diags.is_empty() {
        let summary = format!("{} diagnostic error(s)", diags.len());
        set_result(format_diagnostics_json(false, &diags, &summary).into_bytes());
        return 1;
    }
    let contracts = count_contracts(&prog);
    let summary = if contracts > 0 {
        format!(
            "magic check ok: types, ownership/linear, modules, regions, capabilities (z3_skipped: {contracts} contract(s) not proved in browser)"
        )
    } else {
        "magic check ok: types, ownership/linear, modules, regions, capabilities".into()
    };
    set_result(format_diagnostics_json(true, &[], &summary).into_bytes());
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn magic_fmt(ptr: i32, len: i32) -> i32 {
    let src = match read_input(ptr, len) {
        Ok(s) => s,
        Err(e) => {
            set_result(e.into_bytes());
            return 1;
        }
    };
    match fmt::format_source(&src) {
        Ok(formatted) => {
            set_result(formatted.into_bytes());
            0
        }
        Err(e) => {
            set_result(e.into_bytes());
            1
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn magic_inspect(ptr: i32, len: i32) -> i32 {
    let src = match read_input(ptr, len) {
        Ok(s) => s,
        Err(e) => {
            set_result(e.into_bytes());
            return 1;
        }
    };
    let mut prog = match parse_source(&src) {
        Ok(p) => p,
        Err(e) => {
            set_result(format!("parse error: {e}").into_bytes());
            return 1;
        }
    };
    let expr_count = ast::assign_expr_ids(&mut prog);
    let (mut diags, type_info, concrete_prog) = check::check_program(&prog, expr_count);
    if diags.is_empty() {
        let mir_prog = mir::lower_program(&concrete_prog, &type_info);
        diags.extend(mir_regions::check(&mir_prog));
    }
    if !diags.is_empty() {
        let mut msg = String::new();
        for d in &diags {
            let _ = writeln!(msg, "[{}] line {} in `{}`: {}", d.code, d.line, d.func, d.message);
        }
        set_result(msg.into_bytes());
        return 1;
    }
    set_result(format_inspect(&prog).into_bytes());
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn magic_compile_wasm(ptr: i32, len: i32, fuel: i32) -> i32 {
    let src = match read_input(ptr, len) {
        Ok(s) => s,
        Err(e) => {
            set_result(e.into_bytes());
            return 1;
        }
    };
    let mut prog = match parse_source(&src) {
        Ok(p) => p,
        Err(e) => {
            set_result(format!("parse error: {e}").into_bytes());
            return 1;
        }
    };
    let expr_count = ast::assign_expr_ids(&mut prog);
    let (mut diags, type_info, concrete_prog) = check::check_program(&prog, expr_count);
    if !diags.is_empty() {
        let summary = format!("{} diagnostic error(s)", diags.len());
        set_result(format_diagnostics_json(false, &diags, &summary).into_bytes());
        return 1;
    }
    let mir_prog = mir::lower_program(&concrete_prog, &type_info);
    diags.extend(mir_regions::check(&mir_prog));
    if !diags.is_empty() {
        let summary = format!("{} diagnostic error(s)", diags.len());
        set_result(format_diagnostics_json(false, &diags, &summary).into_bytes());
        return 1;
    }
    let fuel_opt = if fuel > 0 { Some(i64::from(fuel)) } else { None };
    match wasm::compile_wasm_bytes(&mir_prog, fuel_opt, 64) {
        Ok(bytes) => {
            set_result(bytes);
            0
        }
        Err(e) => {
            set_result(e.into_bytes());
            1
        }
    }
}
