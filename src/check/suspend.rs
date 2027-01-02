use super::*;

fn is_direct_suspending_builtin(name: &str) -> bool {
    matches!(
        name,
        "tcp_listen"
            | "tcp_accept"
            | "tcp_connect"
            | "tcp_read"
            | "tcp_write"
            | "http_listen"
            | "http_accept"
            | "http_accept_timeout"
            | "sleep_ctx"
            | "chan_recv_ctx"
            | "chan_send_ctx"
            | "tcp_connect_ctx"
            | "tcp_read_ctx"
            | "http_request_ctx"
            | "http_request_ctx_bytes"
            | "http_dispatch_request"
            | "http_next"
            | "http_listen_config"
            | "http_shutdown"
            | "http_stream_start_keep_alive"
            | "http_respond"
            | "http_respond_bytes"
            | "http_respond_full"
            | "http_req_upgrade"
            | "http_stream_start"
            | "http_stream_write"
            | "http_stream_write_bytes"
            | "http_stream_end"
            | "http_stream_finish"
            | "http_get"
            | "http_post"
            | "http_request"
            | "http_request_timeout"
            | "http_client_open"
            | "http_client_open_bytes"
            | "http_client_read"
            | "send"
            | "recv"
            | "recv_timeout"
            | "sleep_ms"
            | "exec_run"
            | "exec_run_ex"
            | "exec_run_ctx"
            | "exec_wait"
    )
}

fn strip_priv_mangle(name: &str) -> &str {
    if let Some(rest) = name.strip_prefix("__priv_") {
        if let Some(idx) = rest.find("__") {
            if idx > 0 && rest[..idx].bytes().all(|b| b.is_ascii_digit()) {
                return &rest[idx + 2..];
            }
        }
    }
    name
}

fn format_func_display_name(f: &FuncDef) -> String {
    let base = demangle_module_name(strip_priv_mangle(&f.name));
    if let Some(sf) = f.source_file.as_deref() {
        if let Some(std_mod) = sf.strip_prefix("std/").and_then(|s| s.strip_suffix(".mg")) {
            return format!("{std_mod}.{base}");
        }
    }
    base.to_string()
}

fn display_callee(target: &str, display_names: &HashMap<String, String>) -> String {
    if let Some(disp) = display_names.get(target) {
        return disp.clone();
    }
    demangle_module_name(strip_priv_mangle(target)).to_string()
}

fn record_target(
    target: &str,
    known_funcs: &HashSet<String>,
    direct: &mut bool,
    callees: &mut HashSet<String>,
) {
    if is_direct_suspending_builtin(target) {
        *direct = true;
    } else if known_funcs.contains(target) {
        callees.insert(target.to_string());
    }
}

fn collect_stmts(
    stmts: &[Stmt],
    type_info: &TypeInfo,
    known_funcs: &HashSet<String>,
    direct: &mut bool,
    callees: &mut HashSet<String>,
) {
    for stmt in stmts {
        match &stmt.kind {
            StmtKind::Let(_, _, _, e) | StmtKind::ScopedLet(_, _, _, e)
            | StmtKind::LetTuple(_, _, e)
            | StmtKind::Assign(_, e)
            | StmtKind::Assert(e)
            | StmtKind::Expr(e) => {
                collect_expr(e, type_info, known_funcs, direct, callees);
            }
            StmtKind::FieldAssign(b, _, v) => {
                collect_expr(b, type_info, known_funcs, direct, callees);
                collect_expr(v, type_info, known_funcs, direct, callees);
            }
            StmtKind::IndexAssign(b, i, v) => {
                collect_expr(b, type_info, known_funcs, direct, callees);
                collect_expr(i, type_info, known_funcs, direct, callees);
                collect_expr(v, type_info, known_funcs, direct, callees);
            }
            StmtKind::CompoundAssign(target, _, v) => {
                match target {
                    CompoundTarget::Var(_) => {}
                    CompoundTarget::Field(b, _) => {
                        collect_expr(b, type_info, known_funcs, direct, callees);
                    }
                    CompoundTarget::Index(b, i) => {
                        collect_expr(b, type_info, known_funcs, direct, callees);
                        collect_expr(i, type_info, known_funcs, direct, callees);
                    }
                }
                collect_expr(v, type_info, known_funcs, direct, callees);
            }
            StmtKind::If(c, then_b, else_b) => {
                collect_expr(c, type_info, known_funcs, direct, callees);
                collect_stmts(then_b, type_info, known_funcs, direct, callees);
                collect_stmts(else_b, type_info, known_funcs, direct, callees);
            }
            StmtKind::While(c, _, body) => {
                collect_expr(c, type_info, known_funcs, direct, callees);
                collect_stmts(body, type_info, known_funcs, direct, callees);
            }
            StmtKind::WhileLet { expr, body, .. } => {
                collect_expr(expr, type_info, known_funcs, direct, callees);
                collect_stmts(body, type_info, known_funcs, direct, callees);
            }
            StmtKind::For(_, it, invs, body) => {
                collect_expr(it, type_info, known_funcs, direct, callees);
                for inv in invs {
                    collect_expr(inv, type_info, known_funcs, direct, callees);
                }
                collect_stmts(body, type_info, known_funcs, direct, callees);
            }
            StmtKind::ForRange(_, start, end, _, _, body) => {
                collect_expr(start, type_info, known_funcs, direct, callees);
                collect_expr(end, type_info, known_funcs, direct, callees);
                collect_stmts(body, type_info, known_funcs, direct, callees);
            }
            StmtKind::Break | StmtKind::Continue | StmtKind::Handle(..) => {}
            StmtKind::Match(scrut, arms) => {
                collect_expr(scrut, type_info, known_funcs, direct, callees);
                for arm in arms {
                    collect_stmts(&arm.body, type_info, known_funcs, direct, callees);
                }
            }
            StmtKind::Arena(body) | StmtKind::Defer(body) | StmtKind::Block(body) => {
                collect_stmts(body, type_info, known_funcs, direct, callees);
            }
            StmtKind::Scope(body) => {
                *direct = true;
                collect_stmts(body, type_info, known_funcs, direct, callees);
            }
            StmtKind::Lock { mutex, body, .. } => {
                collect_expr(mutex, type_info, known_funcs, direct, callees);
                collect_stmts(body, type_info, known_funcs, direct, callees);
            }
            StmtKind::Spawn(_, args) => {
                *direct = true;
                for arg in args {
                    collect_expr(&arg.expr, type_info, known_funcs, direct, callees);
                }
            }
            StmtKind::Return(opt) => {
                if let Some(e) = opt {
                    collect_expr(e, type_info, known_funcs, direct, callees);
                }
            }
        }
    }
}

fn collect_expr(
    expr: &Expr,
    type_info: &TypeInfo,
    known_funcs: &HashSet<String>,
    direct: &mut bool,
    callees: &mut HashSet<String>,
) {
    match &expr.kind {
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::RawStr(_, _)
        | ExprKind::TypeRef(_, _) => {}
        ExprKind::Interp(parts) => {
            for part in parts {
                if let InterpPart::Expr(e) = part {
                    collect_expr(e, type_info, known_funcs, direct, callees);
                }
            }
        }
        ExprKind::Var(_) => {
            if let Some(target) = type_info.call_targets.get(&expr.id) {
                record_target(target, known_funcs, direct, callees);
            }
        }
        ExprKind::Field(b, _)
        | ExprKind::Unary(_, b)
        | ExprKind::Try(b)
        | ExprKind::Old(b)
        | ExprKind::Lambda(_, b) => {
            collect_expr(b, type_info, known_funcs, direct, callees);
        }
        ExprKind::Index(a, b) | ExprKind::Binary(_, a, b) => {
            collect_expr(a, type_info, known_funcs, direct, callees);
            collect_expr(b, type_info, known_funcs, direct, callees);
        }
        ExprKind::Slice(b, s, e) => {
            collect_expr(b, type_info, known_funcs, direct, callees);
            if let Some(se) = s {
                collect_expr(se, type_info, known_funcs, direct, callees);
            }
            if let Some(ee) = e {
                collect_expr(ee, type_info, known_funcs, direct, callees);
            }
        }
        ExprKind::ListLit(items, _) | ExprKind::TupleLit(items) => {
            for item in items {
                collect_expr(item, type_info, known_funcs, direct, callees);
            }
        }
        ExprKind::MapLit(entries) => {
            for (k, v) in entries {
                collect_expr(k, type_info, known_funcs, direct, callees);
                collect_expr(v, type_info, known_funcs, direct, callees);
            }
        }
        ExprKind::StructLit(_, _, fields) => {
            for (_, v) in fields {
                collect_expr(v, type_info, known_funcs, direct, callees);
            }
        }
        ExprKind::Quantifier { start, end, body, .. } => {
            collect_expr(start, type_info, known_funcs, direct, callees);
            collect_expr(end, type_info, known_funcs, direct, callees);
            collect_expr(body, type_info, known_funcs, direct, callees);
        }
        ExprKind::If(c, t, e) => {
            collect_expr(c, type_info, known_funcs, direct, callees);
            collect_expr(t, type_info, known_funcs, direct, callees);
            if let Some(el) = e {
                collect_expr(el, type_info, known_funcs, direct, callees);
            }
        }
        ExprKind::Match(scrut, arms) => {
            collect_expr(scrut, type_info, known_funcs, direct, callees);
            for arm in arms {
                collect_stmts(&arm.stmts, type_info, known_funcs, direct, callees);
                if let Some(val) = &arm.value {
                    collect_expr(val, type_info, known_funcs, direct, callees);
                }
            }
        }
        ExprKind::Lock { mutex, stmts, value, .. } => {
            collect_expr(mutex, type_info, known_funcs, direct, callees);
            collect_stmts(stmts, type_info, known_funcs, direct, callees);
            if let Some(val) = value {
                collect_expr(val, type_info, known_funcs, direct, callees);
            }
        }
        ExprKind::Call(name, _, args) => {
            for arg in args {
                collect_expr(&arg.expr, type_info, known_funcs, direct, callees);
            }
            let target = type_info
                .call_targets
                .get(&expr.id)
                .map(String::as_str)
                .unwrap_or(name.as_str());
            record_target(target, known_funcs, direct, callees);
        }
        ExprKind::MethodCall(base, _, args) => {
            collect_expr(base, type_info, known_funcs, direct, callees);
            for arg in args {
                collect_expr(&arg.expr, type_info, known_funcs, direct, callees);
            }
            if let Some(mres) = type_info.method_targets.get(&expr.id) {
                record_target(&mres.func_name, known_funcs, direct, callees);
            }
        }
        ExprKind::Pipe(lhs, rhs) => {
            collect_expr(lhs, type_info, known_funcs, direct, callees);
            if let ExprKind::Call(_, _, args) = &rhs.kind {
                for arg in args {
                    collect_expr(&arg.expr, type_info, known_funcs, direct, callees);
                }
            }
            if type_info.pipe_as_method.contains(&expr.id) {
                if let Some(mres) = type_info.method_targets.get(&expr.id) {
                    record_target(&mres.func_name, known_funcs, direct, callees);
                }
            } else {
                let rhs_name = match &rhs.kind {
                    ExprKind::Call(n, _, _) | ExprKind::Var(n) => Some(n.as_str()),
                    _ => None,
                };
                let target = type_info
                    .call_targets
                    .get(&expr.id)
                    .map(String::as_str)
                    .or(rhs_name);
                if let Some(t) = target {
                    record_target(t, known_funcs, direct, callees);
                }
            }
        }
    }
}

struct LockCheckCtx<'a> {
    func: &'a str,
    type_info: &'a TypeInfo,
    may_suspend: &'a HashSet<String>,
    display_names: &'a HashMap<String, String>,
}

fn report_suspend(diags: &mut Vec<Diagnostic>, line: usize, func: &str, op: &str, mu: &str) {
    err(
        diags,
        "suspend_in_lock",
        line,
        func,
        format!("cannot perform suspending operation '{op}' while holding lock on '{mu}'"),
    );
}

fn check_target(
    target: &str,
    line: usize,
    active_lock: Option<&str>,
    ctx: &LockCheckCtx,
    diags: &mut Vec<Diagnostic>,
) {
    if let Some(mu) = active_lock {
        if is_direct_suspending_builtin(target) || ctx.may_suspend.contains(target) {
            let op = display_callee(target, ctx.display_names);
            report_suspend(diags, line, ctx.func, &op, mu);
        }
    }
}

fn check_stmts(
    stmts: &[Stmt],
    active_lock: Option<&str>,
    ctx: &LockCheckCtx,
    diags: &mut Vec<Diagnostic>,
) {
    for stmt in stmts {
        match &stmt.kind {
            StmtKind::Let(_, _, _, e) | StmtKind::ScopedLet(_, _, _, e)
            | StmtKind::LetTuple(_, _, e)
            | StmtKind::Assign(_, e)
            | StmtKind::Assert(e)
            | StmtKind::Expr(e) => {
                check_expr(e, active_lock, ctx, diags);
            }
            StmtKind::FieldAssign(b, _, v) => {
                check_expr(b, active_lock, ctx, diags);
                check_expr(v, active_lock, ctx, diags);
            }
            StmtKind::IndexAssign(b, i, v) => {
                check_expr(b, active_lock, ctx, diags);
                check_expr(i, active_lock, ctx, diags);
                check_expr(v, active_lock, ctx, diags);
            }
            StmtKind::CompoundAssign(target, _, v) => {
                match target {
                    CompoundTarget::Var(_) => {}
                    CompoundTarget::Field(b, _) => {
                        check_expr(b, active_lock, ctx, diags);
                    }
                    CompoundTarget::Index(b, i) => {
                        check_expr(b, active_lock, ctx, diags);
                        check_expr(i, active_lock, ctx, diags);
                    }
                }
                check_expr(v, active_lock, ctx, diags);
            }
            StmtKind::If(c, then_b, else_b) => {
                check_expr(c, active_lock, ctx, diags);
                check_stmts(then_b, active_lock, ctx, diags);
                check_stmts(else_b, active_lock, ctx, diags);
            }
            StmtKind::While(c, _, body) => {
                check_expr(c, active_lock, ctx, diags);
                check_stmts(body, active_lock, ctx, diags);
            }
            StmtKind::WhileLet { expr, body, .. } => {
                check_expr(expr, active_lock, ctx, diags);
                check_stmts(body, active_lock, ctx, diags);
            }
            StmtKind::For(_, it, invs, body) => {
                check_expr(it, active_lock, ctx, diags);
                for inv in invs {
                    check_expr(inv, active_lock, ctx, diags);
                }
                check_stmts(body, active_lock, ctx, diags);
            }
            StmtKind::ForRange(_, start, end, _, _, body) => {
                check_expr(start, active_lock, ctx, diags);
                check_expr(end, active_lock, ctx, diags);
                check_stmts(body, active_lock, ctx, diags);
            }
            StmtKind::Break | StmtKind::Continue | StmtKind::Handle(..) => {}
            StmtKind::Match(scrut, arms) => {
                check_expr(scrut, active_lock, ctx, diags);
                for arm in arms {
                    check_stmts(&arm.body, active_lock, ctx, diags);
                }
            }
            StmtKind::Arena(body) | StmtKind::Defer(body) | StmtKind::Block(body) => {
                check_stmts(body, active_lock, ctx, diags);
            }
            StmtKind::Scope(body) => {
                if let Some(mu) = active_lock {
                    report_suspend(diags, stmt.line, ctx.func, "scope", mu);
                }
                check_stmts(body, active_lock, ctx, diags);
            }
            StmtKind::Lock { mutex, body, .. } => {
                check_expr(mutex, active_lock, ctx, diags);
                let mu_name = mutex.fmt_clean();
                check_stmts(body, Some(&mu_name), ctx, diags);
            }
            StmtKind::Spawn(_, args) => {
                for arg in args {
                    check_expr(&arg.expr, active_lock, ctx, diags);
                }
                if let Some(mu) = active_lock {
                    report_suspend(diags, stmt.line, ctx.func, "spawn", mu);
                }
            }
            StmtKind::Return(opt) => {
                if let Some(e) = opt {
                    check_expr(e, active_lock, ctx, diags);
                }
            }
        }
    }
}

fn check_expr(
    expr: &Expr,
    active_lock: Option<&str>,
    ctx: &LockCheckCtx,
    diags: &mut Vec<Diagnostic>,
) {
    match &expr.kind {
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::RawStr(_, _)
        | ExprKind::TypeRef(_, _) => {}
        ExprKind::Interp(parts) => {
            for part in parts {
                if let InterpPart::Expr(e) = part {
                    check_expr(e, active_lock, ctx, diags);
                }
            }
        }
        ExprKind::Var(_) => {
            if let Some(target) = ctx.type_info.call_targets.get(&expr.id) {
                check_target(target, expr.line, active_lock, ctx, diags);
            }
        }
        ExprKind::Field(b, _)
        | ExprKind::Unary(_, b)
        | ExprKind::Try(b)
        | ExprKind::Old(b)
        | ExprKind::Lambda(_, b) => {
            check_expr(b, active_lock, ctx, diags);
        }
        ExprKind::Index(a, b) | ExprKind::Binary(_, a, b) => {
            check_expr(a, active_lock, ctx, diags);
            check_expr(b, active_lock, ctx, diags);
        }
        ExprKind::Slice(b, s, e) => {
            check_expr(b, active_lock, ctx, diags);
            if let Some(se) = s {
                check_expr(se, active_lock, ctx, diags);
            }
            if let Some(ee) = e {
                check_expr(ee, active_lock, ctx, diags);
            }
        }
        ExprKind::ListLit(items, _) | ExprKind::TupleLit(items) => {
            for item in items {
                check_expr(item, active_lock, ctx, diags);
            }
        }
        ExprKind::MapLit(entries) => {
            for (k, v) in entries {
                check_expr(k, active_lock, ctx, diags);
                check_expr(v, active_lock, ctx, diags);
            }
        }
        ExprKind::StructLit(_, _, fields) => {
            for (_, v) in fields {
                check_expr(v, active_lock, ctx, diags);
            }
        }
        ExprKind::Quantifier { start, end, body, .. } => {
            check_expr(start, active_lock, ctx, diags);
            check_expr(end, active_lock, ctx, diags);
            check_expr(body, active_lock, ctx, diags);
        }
        ExprKind::If(c, t, e) => {
            check_expr(c, active_lock, ctx, diags);
            check_expr(t, active_lock, ctx, diags);
            if let Some(el) = e {
                check_expr(el, active_lock, ctx, diags);
            }
        }
        ExprKind::Match(scrut, arms) => {
            check_expr(scrut, active_lock, ctx, diags);
            for arm in arms {
                check_stmts(&arm.stmts, active_lock, ctx, diags);
                if let Some(val) = &arm.value {
                    check_expr(val, active_lock, ctx, diags);
                }
            }
        }
        ExprKind::Lock { mutex, stmts, value, .. } => {
            check_expr(mutex, active_lock, ctx, diags);
            let mu_name = mutex.fmt_clean();
            check_stmts(stmts, Some(&mu_name), ctx, diags);
            if let Some(val) = value {
                check_expr(val, Some(&mu_name), ctx, diags);
            }
        }
        ExprKind::Call(name, _, args) => {
            for arg in args {
                check_expr(&arg.expr, active_lock, ctx, diags);
            }
            let target = ctx
                .type_info
                .call_targets
                .get(&expr.id)
                .map(String::as_str)
                .unwrap_or(name.as_str());
            check_target(target, expr.line, active_lock, ctx, diags);
        }
        ExprKind::MethodCall(base, _, args) => {
            check_expr(base, active_lock, ctx, diags);
            for arg in args {
                check_expr(&arg.expr, active_lock, ctx, diags);
            }
            if let Some(mres) = ctx.type_info.method_targets.get(&expr.id) {
                check_target(&mres.func_name, expr.line, active_lock, ctx, diags);
            }
        }
        ExprKind::Pipe(lhs, rhs) => {
            check_expr(lhs, active_lock, ctx, diags);
            if let ExprKind::Call(_, _, args) = &rhs.kind {
                for arg in args {
                    check_expr(&arg.expr, active_lock, ctx, diags);
                }
            }
            if ctx.type_info.pipe_as_method.contains(&expr.id) {
                if let Some(mres) = ctx.type_info.method_targets.get(&expr.id) {
                    check_target(&mres.func_name, expr.line, active_lock, ctx, diags);
                }
            } else {
                let rhs_name = match &rhs.kind {
                    ExprKind::Call(n, _, _) | ExprKind::Var(n) => Some(n.as_str()),
                    _ => None,
                };
                let target = ctx
                    .type_info
                    .call_targets
                    .get(&expr.id)
                    .map(String::as_str)
                    .or(rhs_name);
                if let Some(t) = target {
                    check_target(t, expr.line, active_lock, ctx, diags);
                }
            }
        }
    }
}

pub(super) fn check_suspend_in_lock(
    prog: &Program,
    type_info: &TypeInfo,
    diags: &mut Vec<Diagnostic>,
) {
    let mut known_funcs: HashSet<String> = HashSet::new();
    let mut display_names: HashMap<String, String> = HashMap::new();
    for f in &prog.funcs {
        known_funcs.insert(f.name.clone());
        display_names.insert(f.name.clone(), type_info.source_labels.get(&f.name).cloned().unwrap_or_else(|| format_func_display_name(f)));
    }
    for imp in &prog.impls {
        let base_struct = demangle_module_name(&imp.struct_name);
        for m in &imp.methods {
            let key = format!("{}__{}", imp.struct_name, m.name);
            known_funcs.insert(key.clone());
            let label = type_info.source_labels.get(&key).cloned().unwrap_or_else(|| format!("{base_struct}.{}", m.name));
            display_names.insert(key, label);
        }
    }

    let mut may_suspend: HashSet<String> = HashSet::new();
    let mut call_graph: HashMap<String, HashSet<String>> = HashMap::new();

    for f in &prog.funcs {
        if f.extern_c.is_some() {
            may_suspend.insert(f.name.clone());
            continue;
        }
        let mut direct = false;
        let mut callees = HashSet::new();
        collect_stmts(&f.body, type_info, &known_funcs, &mut direct, &mut callees);
        if direct {
            may_suspend.insert(f.name.clone());
        }
        call_graph.insert(f.name.clone(), callees);
    }

    for imp in &prog.impls {
        for m in &imp.methods {
            let key = format!("{}__{}", imp.struct_name, m.name);
            if m.extern_c.is_some() {
                may_suspend.insert(key);
                continue;
            }
            let mut direct = false;
            let mut callees = HashSet::new();
            collect_stmts(&m.body, type_info, &known_funcs, &mut direct, &mut callees);
            if direct {
                may_suspend.insert(key.clone());
            }
            call_graph.insert(key, callees);
        }
    }

    let mut rev_callers: HashMap<String, Vec<String>> = HashMap::new();
    for (caller, callees) in &call_graph {
        for callee in callees {
            rev_callers.entry(callee.clone()).or_default().push(caller.clone());
        }
    }
    let mut wl: Vec<String> = may_suspend.iter().cloned().collect();
    while let Some(callee) = wl.pop() {
        if let Some(callers) = rev_callers.get(&callee) {
            for caller in callers {
                if may_suspend.insert(caller.clone()) {
                    wl.push(caller.clone());
                }
            }
        }
    }

    for f in &prog.funcs {
        if f.extern_c.is_some() {
            continue;
        }
        let func_label = display_names.get(&f.name).map(String::as_str).unwrap_or(&f.name);
        let ctx = LockCheckCtx {
            func: func_label,
            type_info,
            may_suspend: &may_suspend,
            display_names: &display_names,
        };
        check_stmts(&f.body, None, &ctx, diags);
    }

    for imp in &prog.impls {
        let base_struct = demangle_module_name(&imp.struct_name);
        for m in &imp.methods {
            if m.extern_c.is_some() {
                continue;
            }
            let key = format!("{}__{}", imp.struct_name, m.name);
            let label = display_names.get(&key).map(String::as_str).unwrap_or(base_struct);
            let ctx = LockCheckCtx {
                func: label,
                type_info,
                may_suspend: &may_suspend,
                display_names: &display_names,
            };
            check_stmts(&m.body, None, &ctx, diags);
        }
    }

    for t in &prog.tests {
        let label = format!("test \"{}\"", t.name);
        let ctx = LockCheckCtx {
            func: &label,
            type_info,
            may_suspend: &may_suspend,
            display_names: &display_names,
        };
        check_stmts(&t.body, None, &ctx, diags);
    }

    for fz in &prog.fuzzes {
        let label = format!("fuzz \"{}\"", fz.name);
        let ctx = LockCheckCtx {
            func: &label,
            type_info,
            may_suspend: &may_suspend,
            display_names: &display_names,
        };
        check_stmts(&fz.body, None, &ctx, diags);
    }
}
