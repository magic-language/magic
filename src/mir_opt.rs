use std::collections::{HashMap, HashSet};

use crate::ast::{BinOp, Type, UnOp};
use crate::mir::*;

mod ranges;

pub fn optimize(prog: &mut MirProgram) {
    let structs: HashMap<String, MirStruct> = prog
        .structs
        .iter()
        .map(|s| (s.name.clone(), s.clone()))
        .collect();

    for f in &mut prog.funcs {
        strip_dead_consume(&mut f.body);
    }

    inline_program(prog);

    for f in &mut prog.funcs {
        strip_dead_consume(&mut f.body);
        for _ in 0..3 {
            if !sroa_func(f, &structs) {
                break;
            }
        }
        for _ in 0..3 {
            let changed_s = simplify_func(f);
            let changed_d = eliminate_dead_assigns(f);
            if !changed_s && !changed_d {
                break;
            }
        }
    }

    ranges::prove(prog);
}

pub(crate) fn before_increment<'a>(body: &'a [MirStmt], step: &[MirStmt], var: usize) -> Option<&'a [MirStmt]> {
    match step {
        [inc] if is_inc_one(inc, var) => Some(body),
        [] if body.last().is_some_and(|s| is_inc_one(s, var)) => Some(&body[..body.len() - 1]),
        _ => None,
    }
}

fn is_inc_one(stmt: &MirStmt, var: usize) -> bool {
    let MirStmt::Assign { dst, is_decl: false, expr } = stmt else { return false };
    let MirExprKind::BinOp { op: BinOp::Add, lhs, rhs, .. } = &expr.kind else { return false };
    *dst == var && expr.ty.is_int() && lhs.ty == expr.ty && rhs.ty == expr.ty
        && matches!(lhs.kind, MirExprKind::Local(id) if id == var)
        && matches!(rhs.kind, MirExprKind::ConstInt(1))
}

fn is_pure_local_or_const(e: &MirExpr) -> bool {
    match &e.kind {
        MirExprKind::ConstInt(_)
        | MirExprKind::ConstFloat(_)
        | MirExprKind::ConstBool(_)
        | MirExprKind::ConstStr(_)
        | MirExprKind::Zero
        | MirExprKind::Local(_) => true,
        MirExprKind::FieldGet { base, .. } => is_pure_local_or_const(base),
        _ => false,
    }
}

fn is_literal_local(e: &MirExpr) -> bool {
    matches!(e.kind, MirExprKind::Local(_))
}

fn strip_dead_consume(stmts: &mut Vec<MirStmt>) {
    stmts.retain(|s| {
        if let MirStmt::Expr(MirExpr {
            kind: MirExprKind::Intrinsic { name, args },
            ..
        }) = s
        {
            if name == "consume" && !args.is_empty() && args.iter().all(is_literal_local) {
                return false;
            }
        }
        true
    });
    for s in stmts.iter_mut() {
        match s {
            MirStmt::If { then_body, else_body, .. } => {
                strip_dead_consume(then_body);
                strip_dead_consume(else_body);
            }
            MirStmt::While { step, body, .. } => {
                strip_dead_consume(step);
                strip_dead_consume(body);
            }
            MirStmt::Match { arms, .. } => {
                for a in arms {
                    strip_dead_consume(&mut a.body);
                }
            }
            MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } | MirStmt::LockScope { body, .. } => {
                strip_dead_consume(body);
            }
            _ => {}
        }
    }
}

fn stmt_count(stmts: &[MirStmt]) -> usize {
    let mut n = 0usize;
    for s in stmts {
        n += 1;
        match s {
            MirStmt::If { then_body, else_body, .. } => n += stmt_count(then_body) + stmt_count(else_body),
            MirStmt::While { step, body, .. } => n += stmt_count(step) + stmt_count(body),
            MirStmt::Match { arms, .. } => {
                for a in arms {
                    n += stmt_count(&a.body);
                }
            }
            MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } | MirStmt::LockScope { body, .. } => n += stmt_count(body),
            _ => {}
        }
    }
    n
}

fn collect_calls_expr(e: &MirExpr, out: &mut HashSet<String>) {
    match &e.kind {
        MirExprKind::UnaryOp { expr, .. }
        | MirExprKind::Cast { expr, .. }
        | MirExprKind::FieldGet { base: expr, .. }
        | MirExprKind::SliceLen { slice: expr }
        | MirExprKind::PoolNew { cap: expr, .. }
        | MirExprKind::PoolLen { pool: expr }
        | MirExprKind::PoolCap { pool: expr }
        | MirExprKind::IdIndex { id: expr }
        | MirExprKind::IdGen { id: expr }
        | MirExprKind::Try { expr, .. }
        | MirExprKind::DeepClone(expr) => collect_calls_expr(expr, out),
        MirExprKind::ConstructWrapper { payload: Some(expr), .. } => collect_calls_expr(expr, out),
        MirExprKind::BinOp { lhs, rhs, .. }
        | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
        | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
        | MirExprKind::PoolInsert { pool: lhs, val: rhs }
        | MirExprKind::PoolGet { pool: lhs, id: rhs }
        | MirExprKind::PoolRemove { pool: lhs, id: rhs } => {
            collect_calls_expr(lhs, out);
            collect_calls_expr(rhs, out);
        }
        MirExprKind::PoolSet { pool, id, val } => {
            collect_calls_expr(pool, out);
            collect_calls_expr(id, out);
            collect_calls_expr(val, out);
        }
        MirExprKind::If { cond, then_expr, else_expr } => {
            collect_calls_expr(cond, out);
            collect_calls_expr(then_expr, out);
            collect_calls_expr(else_expr, out);
        }
        MirExprKind::Construct { fields, .. }
        | MirExprKind::ConstructEnum { fields, .. }
        | MirExprKind::Intrinsic { args: fields, .. }
        | MirExprKind::ListLit(fields)
        | MirExprKind::Interp(fields) => {
            for f in fields {
                collect_calls_expr(f, out);
            }
        }
        MirExprKind::MapLit(entries) => {
            for (k, v) in entries {
                collect_calls_expr(k, out);
                collect_calls_expr(v, out);
            }
        }
        MirExprKind::Call { func, args } => {
            out.insert(func.clone());
            for a in args {
                collect_calls_expr(&a.expr, out);
            }
        }
        _ => {}
    }
}

pub(crate) fn collect_calls_stmts(stmts: &[MirStmt], out: &mut HashSet<String>) {
    for s in stmts {
        match s {
            MirStmt::Assign { expr, .. }
            | MirStmt::Expr(expr)
            | MirStmt::Assert { cond: expr, .. } => collect_calls_expr(expr, out),
            MirStmt::PlaceSet { place, val: expr, .. } => {
                collect_calls_place(place, out);
                collect_calls_expr(expr, out);
            }
            MirStmt::SliceSet { slice, idx, val, .. } => {
                collect_calls_expr(slice, out);
                collect_calls_expr(idx, out);
                collect_calls_expr(val, out);
            }
            MirStmt::If { cond, then_body, else_body } => {
                collect_calls_expr(cond, out);
                collect_calls_stmts(then_body, out);
                collect_calls_stmts(else_body, out);
            }
            MirStmt::While { cond, step, body } => {
                collect_calls_expr(cond, out);
                collect_calls_stmts(step, out);
                collect_calls_stmts(body, out);
            }
            MirStmt::Match { scrutinee, arms } => {
                collect_calls_expr(scrutinee, out);
                for a in arms {
                    collect_calls_stmts(&a.body, out);
                }
            }
            MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } => collect_calls_stmts(body, out),
            MirStmt::LockScope { mutex, body, .. } => {
                collect_calls_expr(mutex, out);
                collect_calls_stmts(body, out);
            }
            MirStmt::Spawn { func, args } => {
                out.insert(func.clone());
                for a in args {
                    collect_calls_expr(a, out);
                }
            }
            MirStmt::Return { val: Some(e), .. } => collect_calls_expr(e, out),
            _ => {}
        }
    }
}

fn expr_inlineable_ops(e: &MirExpr) -> bool {
    match &e.kind {
        MirExprKind::Try { .. } | MirExprKind::Lambda { .. } => false,
        MirExprKind::UnaryOp { expr, .. }
        | MirExprKind::Cast { expr, .. }
        | MirExprKind::FieldGet { base: expr, .. }
        | MirExprKind::SliceLen { slice: expr }
        | MirExprKind::PoolNew { cap: expr, .. }
        | MirExprKind::PoolLen { pool: expr }
        | MirExprKind::PoolCap { pool: expr }
        | MirExprKind::IdIndex { id: expr }
        | MirExprKind::IdGen { id: expr }
        | MirExprKind::DeepClone(expr) => expr_inlineable_ops(expr),
        MirExprKind::ConstructWrapper { payload, .. } => payload.as_ref().is_none_or(|p| expr_inlineable_ops(p)),
        MirExprKind::BinOp { lhs, rhs, .. }
        | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
        | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
        | MirExprKind::PoolInsert { pool: lhs, val: rhs }
        | MirExprKind::PoolGet { pool: lhs, id: rhs }
        | MirExprKind::PoolRemove { pool: lhs, id: rhs } => {
            expr_inlineable_ops(lhs) && expr_inlineable_ops(rhs)
        }
        MirExprKind::PoolSet { pool, id, val } => {
            expr_inlineable_ops(pool) && expr_inlineable_ops(id) && expr_inlineable_ops(val)
        }
        MirExprKind::If { cond, then_expr, else_expr } => {
            expr_inlineable_ops(cond) && expr_inlineable_ops(then_expr) && expr_inlineable_ops(else_expr)
        }
        MirExprKind::Construct { fields, .. }
        | MirExprKind::ConstructEnum { fields, .. }
        | MirExprKind::Intrinsic { args: fields, .. }
        | MirExprKind::ListLit(fields)
        | MirExprKind::Interp(fields) => fields.iter().all(expr_inlineable_ops),
        MirExprKind::MapLit(entries) => entries.iter().all(|(k, v)| expr_inlineable_ops(k) && expr_inlineable_ops(v)),
        MirExprKind::Call { args, .. } => args.iter().all(|a| expr_inlineable_ops(&a.expr)),
        _ => true,
    }
}

fn stmts_contain_return(stmts: &[MirStmt]) -> bool {
    for s in stmts {
        match s {
            MirStmt::Return { .. } => return true,
            MirStmt::If { then_body, else_body, .. } => {
                if stmts_contain_return(then_body) || stmts_contain_return(else_body) {
                    return true;
                }
            }
            MirStmt::While { step, body, .. } => {
                if stmts_contain_return(step) || stmts_contain_return(body) {
                    return true;
                }
            }
            MirStmt::Match { arms, .. } => {
                if arms.iter().any(|a| stmts_contain_return(&a.body)) {
                    return true;
                }
            }
            MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } | MirStmt::LockScope { body, .. } => {
                if stmts_contain_return(body) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn stmts_always_return(stmts: &[MirStmt]) -> bool {
    for s in stmts {
        match s {
            MirStmt::Return { .. } => return true,
            MirStmt::If { then_body, else_body, .. } => {
                if stmts_always_return(then_body) && stmts_always_return(else_body) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn can_zero_init(ty: &Type) -> bool {
    ty.is_numeric() || matches!(ty, Type::Bool | Type::Void)
}

fn can_inline_stmts(stmts: &[MirStmt], in_loop: bool) -> bool {
    for s in stmts {
        match s {
            MirStmt::ArenaScope { .. } | MirStmt::TaskScope { .. } | MirStmt::LockScope { .. } | MirStmt::Spawn { .. } => return false,
            MirStmt::Assign { expr, .. }
            | MirStmt::Expr(expr)
            | MirStmt::Assert { cond: expr, .. }
            | MirStmt::PlaceSet { val: expr, .. } => {
                if !expr_inlineable_ops(expr) {
                    return false;
                }
            }
            MirStmt::SliceSet { slice, idx, val, .. } => {
                if !expr_inlineable_ops(slice) || !expr_inlineable_ops(idx) || !expr_inlineable_ops(val) {
                    return false;
                }
            }
            MirStmt::While { cond, step, body } => {
                if !expr_inlineable_ops(cond)
                    || !can_inline_stmts(step, true)
                    || !can_inline_stmts(body, true)
                {
                    return false;
                }
            }
            MirStmt::Match { scrutinee, arms } => {
                if !expr_inlineable_ops(scrutinee) {
                    return false;
                }
                for a in arms {
                    if stmts_contain_return(&a.body) || !can_inline_stmts(&a.body, in_loop) {
                        return false;
                    }
                }
            }
            MirStmt::If { cond, then_body, else_body } => {
                if !expr_inlineable_ops(cond)
                    || !can_inline_stmts(then_body, in_loop)
                    || !can_inline_stmts(else_body, in_loop)
                {
                    return false;
                }
                let tr = stmts_contain_return(then_body);
                let er = stmts_contain_return(else_body);
                if tr || er {
                    if in_loop {
                        return false;
                    }
                    let ta = stmts_always_return(then_body);
                    let ea = stmts_always_return(else_body);
                    let ok = (ta && !er) || (ea && !tr) || (ta && ea);
                    if !ok {
                        return false;
                    }
                }
            }
            MirStmt::Return { val, unwind_arenas, unwind_scopes, unwind_locks } => {
                if in_loop || *unwind_arenas > 0 || *unwind_scopes > 0 || !unwind_locks.is_empty() {
                    return false;
                }
                if let Some(e) = val {
                    if !expr_inlineable_ops(e) {
                        return false;
                    }
                }
            }
            MirStmt::Break { .. } | MirStmt::Continue { .. } => {}
        }
    }
    true
}

fn has_branching_return(stmts: &[MirStmt]) -> bool {
    for (idx, s) in stmts.iter().enumerate() {
        match s {
            MirStmt::Return { .. } => {
                if idx + 1 < stmts.len() {
                    return true;
                }
            }
            MirStmt::If { then_body, else_body, .. } => {
                if stmts_contain_return(then_body) || stmts_contain_return(else_body) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn zero_mir_expr(ty: &Type) -> MirExpr {
    let kind = match ty {
        Type::Bool => MirExprKind::ConstBool(false),
        Type::F32 | Type::F64 => MirExprKind::ConstFloat(0.0),
        _ => MirExprKind::ConstInt(0),
    };
    MirExpr { kind, ty: ty.clone(), line: 0 }
}

fn is_inlineable_callee(f: &MirFunc, recursive: bool) -> bool {
    if f.params.iter().any(|p| p.ty.is_view()) {
        return false;
    }
    if f.extern_c.is_some() {
        return false;
    }
    if recursive {
        return false;
    }
    if stmt_count(&f.body) > 50 {
        return false;
    }
    if !can_inline_stmts(&f.body, false) {
        return false;
    }
    if has_branching_return(&f.body) && !can_zero_init(&f.ret) {
        return false;
    }
    true
}

fn recursive_funcs(callees: &[Vec<usize>], steps: &mut u64) -> Vec<bool> {
    let n = callees.len();
    let mut index = vec![usize::MAX; n];
    let mut low = vec![0usize; n];
    let mut on_stack = vec![false; n];
    let mut recursive = vec![false; n];
    let mut stack: Vec<usize> = Vec::new();
    let mut frames: Vec<(usize, usize)> = Vec::new();
    let mut next_index = 0usize;
    for root in 0..n {
        if index[root] != usize::MAX {
            continue;
        }
        index[root] = next_index;
        low[root] = next_index;
        next_index += 1;
        stack.push(root);
        on_stack[root] = true;
        frames.push((root, 0));
        while let Some((v, ei)) = frames.pop() {
            if ei < callees[v].len() {
                let w = callees[v][ei];
                *steps += 1;
                frames.push((v, ei + 1));
                if index[w] == usize::MAX {
                    index[w] = next_index;
                    low[w] = next_index;
                    next_index += 1;
                    stack.push(w);
                    on_stack[w] = true;
                    frames.push((w, 0));
                } else if on_stack[w] && index[w] < low[v] {
                    low[v] = index[w];
                }
                continue;
            }
            if low[v] == index[v] {
                let mut comp: Vec<usize> = Vec::new();
                loop {
                    let w = stack.pop().expect("tarjan stack");
                    on_stack[w] = false;
                    comp.push(w);
                    if w == v {
                        break;
                    }
                }
                let multi = comp.len() > 1;
                for &w in &comp {
                    *steps += 1;
                    if multi || callees[w].contains(&w) {
                        recursive[w] = true;
                    }
                }
            }
            if let Some(&(parent, _)) = frames.last() {
                if low[v] < low[parent] {
                    low[parent] = low[v];
                }
            }
        }
    }
    recursive
}

#[derive(Clone)]
enum LocalSubst {
    Local(usize),
    MutPlace(MirPlace),
}

fn place_to_expr(place: &MirPlace, caller_locals: &[MirLocal], structs: &HashMap<String, MirStruct>) -> MirExpr {
    match place {
        MirPlace::Local(id) => MirExpr {
            kind: MirExprKind::Local(*id),
            ty: caller_locals[*id].ty.clone(),
            line: 0,
        },
        MirPlace::Field(base, fidx, fname) => {
            let be = place_to_expr(base, caller_locals, structs);
            let fty = if let Type::Struct(ref sname) = be.ty {
                structs
                    .get(sname)
                    .and_then(|sd| sd.fields.get(*fidx))
                    .map(|(_, t)| t.clone())
                    .unwrap_or(Type::Unknown)
            } else {
                Type::Unknown
            };
            MirExpr {
                kind: MirExprKind::FieldGet {
                    base: Box::new(be),
                    field_idx: *fidx,
                    field_name: fname.clone(),
                },
                ty: fty,
                line: 0,
            }
        }
        MirPlace::Index(base, idx, elem_ty, check) => {
            let be = place_to_expr(base, caller_locals, structs);
            let line = idx.line;
            MirExpr {
                kind: MirExprKind::SliceGet {
                    slice: Box::new(be),
                    idx: idx.clone(),
                    check: *check,
                },
                ty: elem_ty.clone(),
                line,
            }
        }
    }
}

fn collect_calls_place(place: &MirPlace, out: &mut HashSet<String>) {
    match place {
        MirPlace::Local(_) => {}
        MirPlace::Field(base, ..) => collect_calls_place(base, out),
        MirPlace::Index(base, idx, ..) => {
            collect_calls_place(base, out);
            collect_calls_expr(idx, out);
        }
    }
}

fn subst_place(
    place: &MirPlace,
    map: &HashMap<usize, LocalSubst>,
    caller_locals: &[MirLocal],
    structs: &HashMap<String, MirStruct>,
) -> MirPlace {
    match place {
        MirPlace::Local(id) => match map.get(id) {
            Some(LocalSubst::Local(nid)) => MirPlace::Local(*nid),
            Some(LocalSubst::MutPlace(p)) => p.clone(),
            None => MirPlace::Local(*id),
        },
        MirPlace::Field(base, fidx, fname) => {
            MirPlace::Field(Box::new(subst_place(base, map, caller_locals, structs)), *fidx, fname.clone())
        }
        MirPlace::Index(base, idx, elem_ty, check) => MirPlace::Index(
            Box::new(subst_place(base, map, caller_locals, structs)),
            Box::new(subst_expr(idx, map, caller_locals, structs)),
            elem_ty.clone(),
            *check,
        ),
    }
}

fn subst_expr(
    e: &MirExpr,
    map: &HashMap<usize, LocalSubst>,
    caller_locals: &[MirLocal],
    structs: &HashMap<String, MirStruct>,
) -> MirExpr {
    let kind = match &e.kind {
        MirExprKind::ConstInt(n) => MirExprKind::ConstInt(*n),
        MirExprKind::ConstFloat(x) => MirExprKind::ConstFloat(*x),
        MirExprKind::ConstBool(b) => MirExprKind::ConstBool(*b),
        MirExprKind::ConstStr(s) => MirExprKind::ConstStr(s.clone()),
        MirExprKind::Zero => MirExprKind::Zero,
        MirExprKind::FnRef(n) => MirExprKind::FnRef(n.clone()),
        MirExprKind::Local(id) => match map.get(id) {
            Some(LocalSubst::Local(nid)) => MirExprKind::Local(*nid),
            Some(LocalSubst::MutPlace(p)) => {
                let mut out = place_to_expr(p, caller_locals, structs);
                out.line = e.line;
                return out;
            }
            None => MirExprKind::Local(*id),
        },
        MirExprKind::BinOp { op, lhs, rhs, .. } => MirExprKind::BinOp {
            check: Check::Runtime,
            op: *op,
            lhs: Box::new(subst_expr(lhs, map, caller_locals, structs)),
            rhs: Box::new(subst_expr(rhs, map, caller_locals, structs)),
        },
        MirExprKind::UnaryOp { op, expr } => MirExprKind::UnaryOp {
            op: *op,
            expr: Box::new(subst_expr(expr, map, caller_locals, structs)),
        },
        MirExprKind::Cast { expr, to } => MirExprKind::Cast {
            expr: Box::new(subst_expr(expr, map, caller_locals, structs)),
            to: to.clone(),
        },
        MirExprKind::Call { func, args } => MirExprKind::Call {
            func: func.clone(),
            args: args
                .iter()
                .map(|a| MirCallArg {
                    expr: subst_expr(&a.expr, map, caller_locals, structs),
                    mut_place: a.mut_place.as_ref().map(|p| subst_place(p, map, caller_locals, structs)),
                })
                .collect(),
        },
        MirExprKind::Intrinsic { name, args } => MirExprKind::Intrinsic {
            name: name.clone(),
            args: args
                .iter()
                .map(|a| subst_expr(a, map, caller_locals, structs))
                .collect(),
        },
        MirExprKind::SliceAlloc { len, init, elem_ty } => MirExprKind::SliceAlloc {
            len: Box::new(subst_expr(len, map, caller_locals, structs)),
            init: Box::new(subst_expr(init, map, caller_locals, structs)),
            elem_ty: elem_ty.clone(),
        },
        MirExprKind::SliceLen { slice } => MirExprKind::SliceLen {
            slice: Box::new(subst_expr(slice, map, caller_locals, structs)),
        },
        MirExprKind::SliceGet { slice, idx, .. } => MirExprKind::SliceGet {
            check: Check::Runtime,
            slice: Box::new(subst_expr(slice, map, caller_locals, structs)),
            idx: Box::new(subst_expr(idx, map, caller_locals, structs)),
        },
        MirExprKind::PoolNew { cap, elem_ty } => MirExprKind::PoolNew {
            cap: Box::new(subst_expr(cap, map, caller_locals, structs)),
            elem_ty: elem_ty.clone(),
        },
        MirExprKind::PoolInsert { pool, val } => MirExprKind::PoolInsert {
            pool: Box::new(subst_expr(pool, map, caller_locals, structs)),
            val: Box::new(subst_expr(val, map, caller_locals, structs)),
        },
        MirExprKind::PoolGet { pool, id } => MirExprKind::PoolGet {
            pool: Box::new(subst_expr(pool, map, caller_locals, structs)),
            id: Box::new(subst_expr(id, map, caller_locals, structs)),
        },
        MirExprKind::PoolSet { pool, id, val } => MirExprKind::PoolSet {
            pool: Box::new(subst_expr(pool, map, caller_locals, structs)),
            id: Box::new(subst_expr(id, map, caller_locals, structs)),
            val: Box::new(subst_expr(val, map, caller_locals, structs)),
        },
        MirExprKind::If { cond, then_expr, else_expr } => MirExprKind::If {
            cond: Box::new(subst_expr(cond, map, caller_locals, structs)),
            then_expr: Box::new(subst_expr(then_expr, map, caller_locals, structs)),
            else_expr: Box::new(subst_expr(else_expr, map, caller_locals, structs)),
        },
        MirExprKind::PoolRemove { pool, id } => MirExprKind::PoolRemove {
            pool: Box::new(subst_expr(pool, map, caller_locals, structs)),
            id: Box::new(subst_expr(id, map, caller_locals, structs)),
        },
        MirExprKind::PoolLen { pool } => MirExprKind::PoolLen {
            pool: Box::new(subst_expr(pool, map, caller_locals, structs)),
        },
        MirExprKind::PoolCap { pool } => MirExprKind::PoolCap {
            pool: Box::new(subst_expr(pool, map, caller_locals, structs)),
        },
        MirExprKind::IdIndex { id } => MirExprKind::IdIndex {
            id: Box::new(subst_expr(id, map, caller_locals, structs)),
        },
        MirExprKind::IdGen { id } => MirExprKind::IdGen {
            id: Box::new(subst_expr(id, map, caller_locals, structs)),
        },
        MirExprKind::FieldGet { base, field_idx, field_name } => MirExprKind::FieldGet {
            base: Box::new(subst_expr(base, map, caller_locals, structs)),
            field_idx: *field_idx,
            field_name: field_name.clone(),
        },
        MirExprKind::Construct { struct_name, fields } => MirExprKind::Construct {
            struct_name: struct_name.clone(),
            fields: fields
                .iter()
                .map(|f| subst_expr(f, map, caller_locals, structs))
                .collect(),
        },
        MirExprKind::ConstructEnum { enum_idx, variant_idx, fields } => MirExprKind::ConstructEnum {
            enum_idx: *enum_idx,
            variant_idx: *variant_idx,
            fields: fields
                .iter()
                .map(|f| subst_expr(f, map, caller_locals, structs))
                .collect(),
        },
        MirExprKind::ConstructWrapper { kind, payload } => MirExprKind::ConstructWrapper {
            kind: *kind,
            payload: payload
                .as_ref()
                .map(|p| Box::new(subst_expr(p, map, caller_locals, structs))),
        },
        MirExprKind::ListLit(items) => MirExprKind::ListLit(
            items
                .iter()
                .map(|x| subst_expr(x, map, caller_locals, structs))
                .collect(),
        ),
        MirExprKind::MapLit(entries) => MirExprKind::MapLit(
            entries
                .iter()
                .map(|(k, v)| {
                    (
                        subst_expr(k, map, caller_locals, structs),
                        subst_expr(v, map, caller_locals, structs),
                    )
                })
                .collect(),
        ),
        MirExprKind::Interp(parts) => MirExprKind::Interp(
            parts
                .iter()
                .map(|x| subst_expr(x, map, caller_locals, structs))
                .collect(),
        ),
        MirExprKind::DeepClone(inner) => MirExprKind::DeepClone(Box::new(subst_expr(
            inner,
            map,
            caller_locals,
            structs,
        ))),
        other => other.clone(),
    };
    MirExpr { kind, ty: e.ty.clone(), line: e.line }
}

fn subst_pattern(pat: &MirPattern, map: &HashMap<usize, LocalSubst>) -> MirPattern {
    let map_bind = |b: usize| match map.get(&b) {
        Some(LocalSubst::Local(nid)) => *nid,
        _ => b,
    };
    match pat {
        MirPattern::Wildcard => MirPattern::Wildcard,
        MirPattern::Int(n) => MirPattern::Int(*n),
        MirPattern::Bool(b) => MirPattern::Bool(*b),
        MirPattern::EnumVariant { enum_idx, variant_idx, binds } => MirPattern::EnumVariant {
            enum_idx: *enum_idx,
            variant_idx: *variant_idx,
            binds: binds.iter().map(|&b| map_bind(b)).collect(),
        },
        MirPattern::Ok(b) => MirPattern::Ok(b.map(map_bind)),
        MirPattern::Err(b) => MirPattern::Err(b.map(map_bind)),
        MirPattern::Some(b) => MirPattern::Some(b.map(map_bind)),
        MirPattern::None => MirPattern::None,
    }
}

enum RetTarget {
    Discard,
    Assign { dst: usize, is_decl: bool },
}

fn subst_and_lower_returns(
    stmts: &[MirStmt],
    map: &HashMap<usize, LocalSubst>,
    ret_target: &RetTarget,
    caller_locals: &[MirLocal],
    structs: &HashMap<String, MirStruct>,
) -> Vec<MirStmt> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < stmts.len() {
        match &stmts[i] {
            MirStmt::Assign { dst, is_decl, expr } => {
                let se = subst_expr(expr, map, caller_locals, structs);
                match map.get(dst) {
                    Some(LocalSubst::Local(nid)) => {
                        out.push(MirStmt::Assign { dst: *nid, is_decl: *is_decl, expr: se });
                    }
                    Some(LocalSubst::MutPlace(MirPlace::Local(cid))) => {
                        out.push(MirStmt::Assign { dst: *cid, is_decl: false, expr: se });
                    }
                    Some(LocalSubst::MutPlace(place)) => {
                        out.push(MirStmt::PlaceSet { place: place.clone(), val: se });
                    }
                    None => {
                        out.push(MirStmt::Assign { dst: *dst, is_decl: *is_decl, expr: se });
                    }
                }
            }
            MirStmt::PlaceSet { place, val } => {
                out.push(MirStmt::PlaceSet {
                    place: subst_place(place, map, caller_locals, structs),
                    val: subst_expr(val, map, caller_locals, structs),
                });
            }
            MirStmt::SliceSet { slice, idx, val, .. } => {
                out.push(MirStmt::SliceSet {
                    check: Check::Runtime,
                    slice: subst_expr(slice, map, caller_locals, structs),
                    idx: subst_expr(idx, map, caller_locals, structs),
                    val: subst_expr(val, map, caller_locals, structs),
                });
            }
            MirStmt::Assert { cond, line, text } => {
                out.push(MirStmt::Assert {
                    cond: subst_expr(cond, map, caller_locals, structs),
                    line: *line,
                    text: text.clone(),
                });
            }
            MirStmt::Expr(e) => {
                out.push(MirStmt::Expr(subst_expr(e, map, caller_locals, structs)));
            }
            MirStmt::While { cond, step, body } => {
                out.push(MirStmt::While {
                    cond: subst_expr(cond, map, caller_locals, structs),
                    step: subst_and_lower_returns(step, map, &RetTarget::Discard, caller_locals, structs),
                    body: subst_and_lower_returns(body, map, &RetTarget::Discard, caller_locals, structs),
                });
            }
            MirStmt::Match { scrutinee, arms } => {
                out.push(MirStmt::Match {
                    scrutinee: subst_expr(scrutinee, map, caller_locals, structs),
                    arms: arms
                        .iter()
                        .map(|a| MirMatchArm {
                            pattern: subst_pattern(&a.pattern, map),
                            body: subst_and_lower_returns(&a.body, map, &RetTarget::Discard, caller_locals, structs),
                        })
                        .collect(),
                });
            }
            MirStmt::Break { .. } | MirStmt::Continue { .. } => out.push(stmts[i].clone()),
            MirStmt::Return { val, .. } => {
                if let Some(e) = val {
                    let se = subst_expr(e, map, caller_locals, structs);
                    match ret_target {
                        RetTarget::Assign { dst, is_decl } => {
                            out.push(MirStmt::Assign { dst: *dst, is_decl: *is_decl, expr: se });
                        }
                        RetTarget::Discard => {
                            if !is_pure_local_or_const(&se) {
                                out.push(MirStmt::Expr(se));
                            }
                        }
                    }
                }
                break;
            }
            MirStmt::If { cond, then_body, else_body } => {
                let sc = subst_expr(cond, map, caller_locals, structs);
                let tr = stmts_contain_return(then_body);
                let er = stmts_contain_return(else_body);
                if !tr && !er {
                    out.push(MirStmt::If {
                        cond: sc,
                        then_body: subst_and_lower_returns(then_body, map, ret_target, caller_locals, structs),
                        else_body: subst_and_lower_returns(else_body, map, ret_target, caller_locals, structs),
                    });
                } else {
                    let ta = stmts_always_return(then_body);
                    let ea = stmts_always_return(else_body);
                    if ta && ea {
                        out.push(MirStmt::If {
                            cond: sc,
                            then_body: subst_and_lower_returns(then_body, map, ret_target, caller_locals, structs),
                            else_body: subst_and_lower_returns(else_body, map, ret_target, caller_locals, structs),
                        });
                        break;
                    } else if ta && !er {
                        let mut rest_else = else_body.clone();
                        rest_else.extend_from_slice(&stmts[i + 1..]);
                        out.push(MirStmt::If {
                            cond: sc,
                            then_body: subst_and_lower_returns(then_body, map, ret_target, caller_locals, structs),
                            else_body: subst_and_lower_returns(&rest_else, map, ret_target, caller_locals, structs),
                        });
                        break;
                    } else {
                        let mut rest_then = then_body.clone();
                        rest_then.extend_from_slice(&stmts[i + 1..]);
                        out.push(MirStmt::If {
                            cond: sc,
                            then_body: subst_and_lower_returns(&rest_then, map, ret_target, caller_locals, structs),
                            else_body: subst_and_lower_returns(else_body, map, ret_target, caller_locals, structs),
                        });
                        break;
                    }
                }
            }
            other => out.push(other.clone()),
        }
        i += 1;
    }
    out
}

fn alloc_caller_local(caller: &mut MirFunc, ty: Type) -> usize {
    let id = caller.locals.len();
    caller.locals.push(MirLocal {
        id,
        name: format!("__inl_{id}"),
        ty,
        is_param: false,
        is_mut_param: false,
    });
    id
}

fn bind_mut_place_indices(place: &MirPlace, caller: &mut MirFunc, out: &mut Vec<MirStmt>) -> MirPlace {
    match place {
        MirPlace::Local(id) => MirPlace::Local(*id),
        MirPlace::Field(base, fidx, fname) => MirPlace::Field(
            Box::new(bind_mut_place_indices(base, caller, out)),
            *fidx,
            fname.clone(),
        ),
        MirPlace::Index(base, idx_expr, elem_ty, chk) => {
            let new_base = bind_mut_place_indices(base, caller, out);
            let new_idx = match idx_expr.kind {
                MirExprKind::ConstInt(_) => idx_expr.as_ref().clone(),
                _ => {
                    let idx_ty = idx_expr.ty.clone();
                    let line = idx_expr.line;
                    let tmp = alloc_caller_local(caller, idx_ty.clone());
                    out.push(MirStmt::Assign {
                        dst: tmp,
                        is_decl: true,
                        expr: idx_expr.as_ref().clone(),
                    });
                    MirExpr {
                        line,
                        kind: MirExprKind::Local(tmp),
                        ty: idx_ty,
                    }
                }
            };
            MirPlace::Index(Box::new(new_base), Box::new(new_idx), elem_ty.clone(), *chk)
        }
    }
}

fn inline_call_into(
    caller: &mut MirFunc,
    callee: &MirFunc,
    args: &[MirCallArg],
    dst_opt: Option<(usize, bool)>,
    structs: &HashMap<String, MirStruct>,
) -> Vec<MirStmt> {
    for element in &callee.growing_elements {
        if !caller.growing_elements.contains(element) {
            caller.growing_elements.push(element.clone());
        }
    }

    let mut out = Vec::new();
    let mut map: HashMap<usize, LocalSubst> = HashMap::new();
    let mut param_ids: HashSet<usize> = HashSet::new();

    for (p, a) in callee.params.iter().zip(args) {
        param_ids.insert(p.local);
        if p.is_mut {
            if let Some(ref place) = a.mut_place {
                let bound = bind_mut_place_indices(place, caller, &mut out);
                map.insert(p.local, LocalSubst::MutPlace(bound));
                continue;
            }
        }
        let nid = alloc_caller_local(caller, p.ty.clone());
        out.push(MirStmt::Assign {
            dst: nid,
            is_decl: true,
            expr: a.expr.clone(),
        });
        map.insert(p.local, LocalSubst::Local(nid));
    }

    for l in &callee.locals {
        if !param_ids.contains(&l.id) {
            let nid = alloc_caller_local(caller, l.ty.clone());
            map.insert(l.id, LocalSubst::Local(nid));
        }
    }

    let branching = has_branching_return(&callee.body);
    match dst_opt {
        None => {
            let body_stmts = subst_and_lower_returns(&callee.body, &map, &RetTarget::Discard, &caller.locals, structs);
            out.extend(body_stmts);
        }
        Some((dst, is_decl)) => {
            if branching {
                let ret_tmp = alloc_caller_local(caller, callee.ret.clone());
                out.push(MirStmt::Assign {
                    dst: ret_tmp,
                    is_decl: true,
                    expr: zero_mir_expr(&callee.ret),
                });
                let body_stmts = subst_and_lower_returns(
                    &callee.body,
                    &map,
                    &RetTarget::Assign { dst: ret_tmp, is_decl: false },
                    &caller.locals,
                    structs,
                );
                out.extend(body_stmts);
                out.push(MirStmt::Assign {
                    dst,
                    is_decl,
                    expr: MirExpr { kind: MirExprKind::Local(ret_tmp), ty: callee.ret.clone(), line: 0 },
                });
            } else {
                let body_stmts = subst_and_lower_returns(
                    &callee.body,
                    &map,
                    &RetTarget::Assign { dst, is_decl },
                    &caller.locals,
                    structs,
                );
                out.extend(body_stmts);
            }
        }
    }
    out
}

fn save_operand(e: &mut MirExpr, caller: &mut MirFunc, pre: &mut Vec<MirStmt>) {
    let ty = e.ty.clone();
    let line = e.line;
    let dst = alloc_caller_local(caller, ty.clone());
    let expr = std::mem::replace(e, MirExpr { kind: MirExprKind::Local(dst), ty, line });
    pre.push(MirStmt::Assign { dst, is_decl: true, expr });
}

fn hoist_operands<'a>(
    operands: impl IntoIterator<Item = &'a mut MirExpr>,
    caller: &mut MirFunc,
    inlineable_names: &HashSet<String>,
    pre: &mut Vec<MirStmt>,
) {
    let mut pending: Vec<&mut MirExpr> = Vec::new();
    for operand in operands {
        let start = pre.len();
        hoist_nested_calls_expr(operand, caller, inlineable_names, pre);
        if pre.len() != start && !pending.is_empty() {
            let calls = pre.split_off(start);
            for earlier in pending.drain(..) {
                save_operand(earlier, caller, pre);
            }
            pre.extend(calls);
        }
        if !matches!(
            operand.kind,
            MirExprKind::ConstInt(_)
                | MirExprKind::ConstFloat(_)
                | MirExprKind::ConstBool(_)
                | MirExprKind::ConstStr(_)
        ) {
            pending.push(operand);
        }
    }
}

fn hoist_args(
    args: &mut [MirCallArg],
    caller: &mut MirFunc,
    inlineable_names: &HashSet<String>,
    pre: &mut Vec<MirStmt>,
) {
    let values = args.iter_mut().filter(|a| a.mut_place.is_none()).map(|a| &mut a.expr);
    hoist_operands(values, caller, inlineable_names, pre);
}

fn hoist_nested_calls_expr(
    e: &mut MirExpr,
    caller: &mut MirFunc,
    inlineable_names: &HashSet<String>,
    pre: &mut Vec<MirStmt>,
) {
    match &mut e.kind {
        MirExprKind::BinOp { op, lhs, rhs, .. } => {
            if matches!(op, BinOp::And | BinOp::Or | BinOp::Implies) {
                hoist_nested_calls_expr(lhs, caller, inlineable_names, pre);
            } else {
                hoist_operands([lhs.as_mut(), rhs.as_mut()], caller, inlineable_names, pre);
            }
        }
        MirExprKind::UnaryOp { expr, .. }
        | MirExprKind::Cast { expr, .. }
        | MirExprKind::FieldGet { base: expr, .. }
        | MirExprKind::SliceLen { slice: expr }
        | MirExprKind::PoolNew { cap: expr, .. }
        | MirExprKind::PoolLen { pool: expr }
        | MirExprKind::PoolCap { pool: expr }
        | MirExprKind::IdIndex { id: expr }
        | MirExprKind::IdGen { id: expr }
        | MirExprKind::DeepClone(expr) => {
            hoist_nested_calls_expr(expr, caller, inlineable_names, pre);
        }
        MirExprKind::ConstructWrapper { payload: Some(expr), .. } => {
            hoist_nested_calls_expr(expr, caller, inlineable_names, pre);
        }
        MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
        | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
        | MirExprKind::PoolInsert { pool: lhs, val: rhs }
        | MirExprKind::PoolGet { pool: lhs, id: rhs }
        | MirExprKind::PoolRemove { pool: lhs, id: rhs } => {
            hoist_operands([lhs.as_mut(), rhs.as_mut()], caller, inlineable_names, pre);
        }
        MirExprKind::PoolSet { pool, id, val } => {
            hoist_operands([pool.as_mut(), id.as_mut(), val.as_mut()], caller, inlineable_names, pre);
        }
        MirExprKind::If { cond, .. } => {
            hoist_nested_calls_expr(cond, caller, inlineable_names, pre);
        }
        MirExprKind::Construct { fields, .. }
        | MirExprKind::ConstructEnum { fields, .. }
        | MirExprKind::Intrinsic { args: fields, .. }
        | MirExprKind::ListLit(fields)
        | MirExprKind::Interp(fields) => {
            hoist_operands(fields, caller, inlineable_names, pre);
        }
        MirExprKind::MapLit(entries) => {
            hoist_operands(entries.iter_mut().flat_map(|(k, v)| [k, v]), caller, inlineable_names, pre);
        }
        MirExprKind::Call { func, args } => {
            hoist_args(args, caller, inlineable_names, pre);
            if inlineable_names.contains(func.as_str()) && e.ty != Type::Void {
                save_operand(e, caller, pre);
            }
        }
        _ => {}
    }
}

fn inline_in_stmts(
    stmts: Vec<MirStmt>,
    caller: &mut MirFunc,
    callee_ids: &HashMap<String, usize>,
    callees: &[MirFunc],
    inlineable_names: &HashSet<String>,
    structs: &HashMap<String, MirStruct>,
    budget: &mut usize,
    changed: &mut bool,
) -> Vec<MirStmt> {
    let mut out = Vec::with_capacity(stmts.len());
    for s in stmts {
        match s {
            MirStmt::Assign { dst, is_decl, mut expr } => {
                let mut pre = Vec::new();
                let top_call = match &mut expr.kind {
                    MirExprKind::Call { func, args } => {
                        hoist_args(args, caller, inlineable_names, &mut pre);
                        expr.ty != Type::Void && inlineable_names.contains(func.as_str())
                    }
                    _ => {
                        hoist_nested_calls_expr(&mut expr, caller, inlineable_names, &mut pre);
                        false
                    }
                };
                if !pre.is_empty() {
                    let expanded = inline_in_stmts(pre, caller, callee_ids, callees, inlineable_names, structs, budget, changed);
                    out.extend(expanded);
                }
                if top_call {
                    if let MirExprKind::Call { ref func, ref args } = expr.kind {
                        if let Some(&ci) = callee_ids.get(func.as_str()) {
                            let callee = &callees[ci];
                            let cost = stmt_count(&callee.body);
                            if *budget >= cost {
                                *budget -= cost;
                                *changed = true;
                                let inlined = inline_call_into(caller, callee, args, Some((dst, is_decl)), structs);
                                out.extend(inlined);
                                continue;
                            }
                        }
                    }
                }
                out.push(MirStmt::Assign { dst, is_decl, expr });
            }
            MirStmt::Expr(mut expr) => {
                let mut pre = Vec::new();
                let top_call = match &mut expr.kind {
                    MirExprKind::Call { func, args } => {
                        hoist_args(args, caller, inlineable_names, &mut pre);
                        inlineable_names.contains(func.as_str())
                    }
                    _ => {
                        hoist_nested_calls_expr(&mut expr, caller, inlineable_names, &mut pre);
                        false
                    }
                };
                if !pre.is_empty() {
                    let expanded = inline_in_stmts(pre, caller, callee_ids, callees, inlineable_names, structs, budget, changed);
                    out.extend(expanded);
                }
                if top_call {
                    if let MirExprKind::Call { ref func, ref args } = expr.kind {
                        if let Some(&ci) = callee_ids.get(func.as_str()) {
                            let callee = &callees[ci];
                            let cost = stmt_count(&callee.body);
                            if *budget >= cost {
                                *budget -= cost;
                                *changed = true;
                                let inlined = inline_call_into(caller, callee, args, None, structs);
                                out.extend(inlined);
                                continue;
                            }
                        }
                    }
                }
                out.push(MirStmt::Expr(expr));
            }
            MirStmt::PlaceSet { mut place, mut val } => {
                let mut pre = Vec::new();
                hoist_nested_calls_place(&mut place, caller, inlineable_names, &mut pre);
                hoist_nested_calls_expr(&mut val, caller, inlineable_names, &mut pre);
                if !pre.is_empty() {
                    let expanded = inline_in_stmts(pre, caller, callee_ids, callees, inlineable_names, structs, budget, changed);
                    out.extend(expanded);
                }
                out.push(MirStmt::PlaceSet { place, val });
            }
            MirStmt::SliceSet { mut slice, mut idx, mut val, .. } => {
                let mut pre = Vec::new();
                hoist_operands([&mut slice, &mut idx, &mut val], caller, inlineable_names, &mut pre);
                if !pre.is_empty() {
                    let expanded = inline_in_stmts(pre, caller, callee_ids, callees, inlineable_names, structs, budget, changed);
                    out.extend(expanded);
                }
                out.push(MirStmt::SliceSet { check: Check::Runtime, slice, idx, val });
            }
            MirStmt::If { mut cond, then_body, else_body } => {
                let mut pre = Vec::new();
                hoist_nested_calls_expr(&mut cond, caller, inlineable_names, &mut pre);
                if !pre.is_empty() {
                    let expanded = inline_in_stmts(pre, caller, callee_ids, callees, inlineable_names, structs, budget, changed);
                    out.extend(expanded);
                }
                let tb = inline_in_stmts(then_body, caller, callee_ids, callees, inlineable_names, structs, budget, changed);
                let eb = inline_in_stmts(else_body, caller, callee_ids, callees, inlineable_names, structs, budget, changed);
                out.push(MirStmt::If { cond, then_body: tb, else_body: eb });
            }
            MirStmt::While { cond, step, body } => {
                let nb = inline_in_stmts(body, caller, callee_ids, callees, inlineable_names, structs, budget, changed);
                let ns = inline_in_stmts(step, caller, callee_ids, callees, inlineable_names, structs, budget, changed);
                out.push(MirStmt::While { cond, step: ns, body: nb });
            }
            MirStmt::Match { mut scrutinee, arms } => {
                let mut pre = Vec::new();
                hoist_nested_calls_expr(&mut scrutinee, caller, inlineable_names, &mut pre);
                if !pre.is_empty() {
                    let expanded = inline_in_stmts(pre, caller, callee_ids, callees, inlineable_names, structs, budget, changed);
                    out.extend(expanded);
                }
                let narms = arms
                    .into_iter()
                    .map(|a| MirMatchArm {
                        pattern: a.pattern,
                        body: inline_in_stmts(a.body, caller, callee_ids, callees, inlineable_names, structs, budget, changed),
                    })
                    .collect();
                out.push(MirStmt::Match { scrutinee, arms: narms });
            }
            MirStmt::ArenaScope { body } => {
                let nb = inline_in_stmts(body, caller, callee_ids, callees, inlineable_names, structs, budget, changed);
                out.push(MirStmt::ArenaScope { body: nb });
            }
            MirStmt::TaskScope { body } => {
                let nb = inline_in_stmts(body, caller, callee_ids, callees, inlineable_names, structs, budget, changed);
                out.push(MirStmt::TaskScope { body: nb });
            }
            MirStmt::LockScope { mut mutex, binding, is_mut, body } => {
                let mut pre = Vec::new();
                hoist_nested_calls_expr(&mut mutex, caller, inlineable_names, &mut pre);
                if !pre.is_empty() {
                    let expanded = inline_in_stmts(pre, caller, callee_ids, callees, inlineable_names, structs, budget, changed);
                    out.extend(expanded);
                }
                let nb = inline_in_stmts(body, caller, callee_ids, callees, inlineable_names, structs, budget, changed);
                out.push(MirStmt::LockScope { mutex, binding, is_mut, body: nb });
            }
            MirStmt::Return { mut val, unwind_arenas, unwind_scopes, unwind_locks } => {
                if let Some(ref mut e) = val {
                    let mut pre = Vec::new();
                    hoist_nested_calls_expr(e, caller, inlineable_names, &mut pre);
                    if !pre.is_empty() {
                        let expanded = inline_in_stmts(pre, caller, callee_ids, callees, inlineable_names, structs, budget, changed);
                        out.extend(expanded);
                    }
                }
                out.push(MirStmt::Return { val, unwind_arenas, unwind_scopes, unwind_locks });
            }
            MirStmt::Assert { mut cond, line, text } => {
                let mut pre = Vec::new();
                hoist_nested_calls_expr(&mut cond, caller, inlineable_names, &mut pre);
                if !pre.is_empty() {
                    let expanded = inline_in_stmts(pre, caller, callee_ids, callees, inlineable_names, structs, budget, changed);
                    out.extend(expanded);
                }
                out.push(MirStmt::Assert { cond, line, text });
            }
            other => out.push(other),
        }
    }
    out
}

fn inline_program(prog: &mut MirProgram) {
    let mut steps = 0u64;
    inline_program_counted(prog, &mut steps);
}

fn inline_program_counted(prog: &mut MirProgram, steps: &mut u64) {
    let structs: HashMap<String, MirStruct> = prog
        .structs
        .iter()
        .map(|s| (s.name.clone(), s.clone()))
        .collect();

    for _round in 0..4 {
        let snapshot: Vec<MirFunc> = prog.funcs.clone();
        let ids: HashMap<&str, usize> = snapshot
            .iter()
            .enumerate()
            .map(|(i, f)| (f.name.as_str(), i))
            .collect();
        let n = snapshot.len();
        let mut callees: Vec<Vec<usize>> = Vec::with_capacity(n);
        let mut callers: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (i, f) in snapshot.iter().enumerate() {
            let mut names = HashSet::new();
            collect_calls_stmts(&f.body, &mut names);
            let mut edges: Vec<usize> = names.iter().filter_map(|name| ids.get(name.as_str()).copied()).collect();
            edges.sort_unstable();
            edges.dedup();
            for &c in &edges {
                *steps += 1;
                callers[c].push(i);
            }
            *steps += edges.len() as u64;
            callees.push(edges);
        }
        let recursive = recursive_funcs(&callees, steps);
        let mut inlineable_ok = vec![false; n];
        for i in 0..n {
            *steps += 1;
            inlineable_ok[i] = is_inlineable_callee(&snapshot[i], recursive[i]);
        }
        let mut by_name: HashMap<String, usize> = HashMap::with_capacity(n);
        for (i, f) in snapshot.iter().enumerate() {
            by_name.insert(f.name.clone(), i);
        }

        let mut any_changed = false;
        for i in 0..n {
            let caller = &mut prog.funcs[i];
            let mut inlineable: HashSet<String> = HashSet::new();
            for &c in &callees[i] {
                *steps += 1;
                if !inlineable_ok[c] {
                    continue;
                }
                if snapshot[c].name == caller.name || snapshot[c].source_file != caller.source_file {
                    continue;
                }
                inlineable.insert(snapshot[c].name.clone());
            }
            if inlineable.is_empty() {
                continue;
            }
            let cur_size = stmt_count(&caller.body);
            let mut budget = 600usize.saturating_sub(cur_size);
            if budget == 0 {
                continue;
            }
            let mut changed = false;
            let body = std::mem::take(&mut caller.body);
            caller.body = inline_in_stmts(body, caller, &by_name, &snapshot, &inlineable, &structs, &mut budget, &mut changed);
            *steps += 1;
            if changed {
                any_changed = true;
            }
        }
        if !any_changed {
            break;
        }
    }
}

fn is_scalar_field_type(ty: &Type) -> bool {
    !matches!(ty, Type::Struct(_) | Type::Option(_) | Type::Result(_, _) | Type::Enum(_))
}

fn scan_sroa_expr(e: &MirExpr, escaped: &mut HashSet<usize>) {
    match &e.kind {
        MirExprKind::Local(id) => {
            escaped.insert(*id);
        }
        MirExprKind::FieldGet { base, .. } => {
            if !matches!(base.kind, MirExprKind::Local(_)) {
                scan_sroa_expr(base, escaped);
            }
        }
        MirExprKind::UnaryOp { expr, .. }
        | MirExprKind::Cast { expr, .. }
        | MirExprKind::SliceLen { slice: expr }
        | MirExprKind::PoolNew { cap: expr, .. }
        | MirExprKind::PoolLen { pool: expr }
        | MirExprKind::PoolCap { pool: expr }
        | MirExprKind::IdIndex { id: expr }
        | MirExprKind::IdGen { id: expr }
        | MirExprKind::Try { expr, .. }
        | MirExprKind::DeepClone(expr) => scan_sroa_expr(expr, escaped),
        MirExprKind::ConstructWrapper { payload: Some(expr), .. } => scan_sroa_expr(expr, escaped),
        MirExprKind::BinOp { lhs, rhs, .. }
        | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
        | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
        | MirExprKind::PoolInsert { pool: lhs, val: rhs }
        | MirExprKind::PoolGet { pool: lhs, id: rhs }
        | MirExprKind::PoolRemove { pool: lhs, id: rhs } => {
            scan_sroa_expr(lhs, escaped);
            scan_sroa_expr(rhs, escaped);
        }
        MirExprKind::PoolSet { pool, id, val } => {
            scan_sroa_expr(pool, escaped);
            scan_sroa_expr(id, escaped);
            scan_sroa_expr(val, escaped);
        }
        MirExprKind::If { cond, then_expr, else_expr } => {
            scan_sroa_expr(cond, escaped);
            scan_sroa_expr(then_expr, escaped);
            scan_sroa_expr(else_expr, escaped);
        }
        MirExprKind::Construct { fields, .. }
        | MirExprKind::ConstructEnum { fields, .. }
        | MirExprKind::ListLit(fields)
        | MirExprKind::Interp(fields) => {
            for f in fields {
                scan_sroa_expr(f, escaped);
            }
        }
        MirExprKind::Intrinsic { name, args } => {
            if name == "consume" && args.len() == 1 && matches!(args[0].kind, MirExprKind::Local(_)) {
                return;
            }
            for a in args {
                scan_sroa_expr(a, escaped);
            }
        }
        MirExprKind::MapLit(entries) => {
            for (k, v) in entries {
                scan_sroa_expr(k, escaped);
                scan_sroa_expr(v, escaped);
            }
        }
        MirExprKind::Call { args, .. } => {
            for a in args {
                scan_sroa_expr(&a.expr, escaped);
                if let Some(ref p) = a.mut_place {
                    mark_place_escaped(p, escaped);
                }
            }
        }
        _ => {}
    }
}

fn hoist_nested_calls_place(
    place: &mut MirPlace,
    caller: &mut MirFunc,
    inlineable: &HashSet<String>,
    pre: &mut Vec<MirStmt>,
) {
    match place {
        MirPlace::Local(_) => {}
        MirPlace::Field(base, ..) => hoist_nested_calls_place(base, caller, inlineable, pre),
        MirPlace::Index(base, idx, ..) => {
            hoist_nested_calls_place(base, caller, inlineable, pre);
            hoist_nested_calls_expr(idx, caller, inlineable, pre);
        }
    }
}

fn mark_place_escaped(p: &MirPlace, escaped: &mut HashSet<usize>) {
    match p {
        MirPlace::Local(id) => {
            escaped.insert(*id);
        }
        MirPlace::Field(base, _, _) => mark_place_escaped(base, escaped),
        MirPlace::Index(base, idx, _, _) => {
            mark_place_escaped(base, escaped);
            scan_sroa_expr(idx, escaped);
        }
    }
}

fn rewrite_sroa_place(p: &mut MirPlace, promoted: &HashMap<usize, Vec<usize>>) {
    match p {
        MirPlace::Local(_) => {}
        MirPlace::Field(base, ..) => rewrite_sroa_place(base, promoted),
        MirPlace::Index(base, idx, ..) => {
            rewrite_sroa_place(base, promoted);
            rewrite_sroa_expr(idx, promoted);
        }
    }
}

fn simplify_place(p: &mut MirPlace, env: &HashMap<usize, MirExpr>, changed: &mut bool) {
    match p {
        MirPlace::Local(_) => {}
        MirPlace::Field(base, ..) => simplify_place(base, env, changed),
        MirPlace::Index(base, idx, ..) => {
            simplify_place(base, env, changed);
            simplify_expr(idx, env, changed);
        }
    }
}

fn collect_reads_place(p: &MirPlace, reads: &mut HashSet<usize>) {
    match p {
        MirPlace::Local(id) => {
            reads.insert(*id);
        }
        MirPlace::Field(base, ..) => collect_reads_place(base, reads),
        MirPlace::Index(base, idx, ..) => {
            collect_reads_place(base, reads);
            collect_reads_expr(idx, reads);
        }
    }
}

fn scan_sroa_stmts(
    stmts: &[MirStmt],
    escaped: &mut HashSet<usize>,
    decl_counts: &mut HashMap<usize, usize>,
    copy_edges: &mut Vec<(usize, usize)>,
) {
    for s in stmts {
        match s {
            MirStmt::Assign { dst, is_decl, expr } => {
                if *is_decl {
                    *decl_counts.entry(*dst).or_insert(0) += 1;
                }
                match &expr.kind {
                    MirExprKind::Construct { fields, .. } => {
                        for f in fields {
                            scan_sroa_expr(f, escaped);
                        }
                    }
                    MirExprKind::Local(src) => {
                        if *src != *dst {
                            copy_edges.push((*dst, *src));
                        }
                    }
                    _ => {
                        escaped.insert(*dst);
                        scan_sroa_expr(expr, escaped);
                    }
                }
            }
            MirStmt::PlaceSet { place, val, .. } => {
                if !matches!(place, MirPlace::Local(_)) {
                    mark_place_escaped(place, escaped);
                }
                scan_sroa_expr(val, escaped);
            }
            MirStmt::SliceSet { slice, idx, val, .. } => {
                scan_sroa_expr(slice, escaped);
                scan_sroa_expr(idx, escaped);
                scan_sroa_expr(val, escaped);
            }
            MirStmt::If { cond, then_body, else_body } => {
                scan_sroa_expr(cond, escaped);
                scan_sroa_stmts(then_body, escaped, decl_counts, copy_edges);
                scan_sroa_stmts(else_body, escaped, decl_counts, copy_edges);
            }
            MirStmt::While { cond, step, body } => {
                scan_sroa_expr(cond, escaped);
                scan_sroa_stmts(step, escaped, decl_counts, copy_edges);
                scan_sroa_stmts(body, escaped, decl_counts, copy_edges);
            }
            MirStmt::Match { scrutinee, arms } => {
                scan_sroa_expr(scrutinee, escaped);
                for a in arms {
                    match &a.pattern {
                        MirPattern::EnumVariant { binds, .. } => {
                            for &b in binds {
                                escaped.insert(b);
                            }
                        }
                        MirPattern::Ok(Some(b)) | MirPattern::Err(Some(b)) | MirPattern::Some(Some(b)) => {
                            escaped.insert(*b);
                        }
                        _ => {}
                    }
                    scan_sroa_stmts(&a.body, escaped, decl_counts, copy_edges);
                }
            }
            MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } => {
                scan_sroa_stmts(body, escaped, decl_counts, copy_edges);
            }
            MirStmt::LockScope { mutex, binding, body, .. } => {
                escaped.insert(*binding);
                scan_sroa_expr(mutex, escaped);
                scan_sroa_stmts(body, escaped, decl_counts, copy_edges);
            }
            MirStmt::Spawn { args, .. } => {
                for a in args {
                    scan_sroa_expr(a, escaped);
                }
            }
            MirStmt::Assert { cond, .. } | MirStmt::Expr(cond) => {
                scan_sroa_expr(cond, escaped);
            }
            MirStmt::Return { val: Some(e), .. } => {
                scan_sroa_expr(e, escaped);
            }
            _ => {}
        }
    }
}

fn expr_uses_any(e: &MirExpr, targets: &[usize]) -> bool {
    match &e.kind {
        MirExprKind::Local(id) => targets.contains(id),
        MirExprKind::UnaryOp { expr, .. }
        | MirExprKind::Cast { expr, .. }
        | MirExprKind::FieldGet { base: expr, .. }
        | MirExprKind::SliceLen { slice: expr }
        | MirExprKind::PoolNew { cap: expr, .. }
        | MirExprKind::PoolLen { pool: expr }
        | MirExprKind::PoolCap { pool: expr }
        | MirExprKind::IdIndex { id: expr }
        | MirExprKind::IdGen { id: expr }
        | MirExprKind::Try { expr, .. }
        | MirExprKind::DeepClone(expr) => expr_uses_any(expr, targets),
        MirExprKind::ConstructWrapper { payload: Some(expr), .. } => expr_uses_any(expr, targets),
        MirExprKind::BinOp { lhs, rhs, .. }
        | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
        | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
        | MirExprKind::PoolInsert { pool: lhs, val: rhs }
        | MirExprKind::PoolGet { pool: lhs, id: rhs }
        | MirExprKind::PoolRemove { pool: lhs, id: rhs } => {
            expr_uses_any(lhs, targets) || expr_uses_any(rhs, targets)
        }
        MirExprKind::PoolSet { pool, id, val } => {
            expr_uses_any(pool, targets) || expr_uses_any(id, targets) || expr_uses_any(val, targets)
        }
        MirExprKind::If { cond, then_expr, else_expr } => {
            expr_uses_any(cond, targets) || expr_uses_any(then_expr, targets) || expr_uses_any(else_expr, targets)
        }
        MirExprKind::Construct { fields, .. }
        | MirExprKind::ConstructEnum { fields, .. }
        | MirExprKind::Intrinsic { args: fields, .. }
        | MirExprKind::ListLit(fields)
        | MirExprKind::Interp(fields) => fields.iter().any(|x| expr_uses_any(x, targets)),
        MirExprKind::MapLit(entries) => entries
            .iter()
            .any(|(k, v)| expr_uses_any(k, targets) || expr_uses_any(v, targets)),
        MirExprKind::Call { args, .. } => args.iter().any(|a| expr_uses_any(&a.expr, targets)),
        _ => false,
    }
}

fn rewrite_sroa_expr(e: &mut MirExpr, promoted: &HashMap<usize, Vec<usize>>) {
    if let MirExprKind::FieldGet { base, field_idx, .. } = &e.kind {
        if let MirExprKind::Local(id) = base.kind {
            if let Some(flocs) = promoted.get(&id) {
                e.kind = MirExprKind::Local(flocs[*field_idx]);
                return;
            }
        }
    }
    match &mut e.kind {
        MirExprKind::UnaryOp { expr, .. }
        | MirExprKind::Cast { expr, .. }
        | MirExprKind::FieldGet { base: expr, .. }
        | MirExprKind::SliceLen { slice: expr }
        | MirExprKind::PoolNew { cap: expr, .. }
        | MirExprKind::PoolLen { pool: expr }
        | MirExprKind::PoolCap { pool: expr }
        | MirExprKind::IdIndex { id: expr }
        | MirExprKind::IdGen { id: expr }
        | MirExprKind::Try { expr, .. }
        | MirExprKind::DeepClone(expr) => rewrite_sroa_expr(expr, promoted),
        MirExprKind::ConstructWrapper { payload: Some(expr), .. } => rewrite_sroa_expr(expr, promoted),
        MirExprKind::BinOp { lhs, rhs, .. }
        | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
        | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
        | MirExprKind::PoolInsert { pool: lhs, val: rhs }
        | MirExprKind::PoolGet { pool: lhs, id: rhs }
        | MirExprKind::PoolRemove { pool: lhs, id: rhs } => {
            rewrite_sroa_expr(lhs, promoted);
            rewrite_sroa_expr(rhs, promoted);
        }
        MirExprKind::PoolSet { pool, id, val } => {
            rewrite_sroa_expr(pool, promoted);
            rewrite_sroa_expr(id, promoted);
            rewrite_sroa_expr(val, promoted);
        }
        MirExprKind::If { cond, then_expr, else_expr } => {
            rewrite_sroa_expr(cond, promoted);
            rewrite_sroa_expr(then_expr, promoted);
            rewrite_sroa_expr(else_expr, promoted);
        }
        MirExprKind::Construct { fields, .. }
        | MirExprKind::ConstructEnum { fields, .. }
        | MirExprKind::Intrinsic { args: fields, .. }
        | MirExprKind::ListLit(fields)
        | MirExprKind::Interp(fields) => {
            for f in fields {
                rewrite_sroa_expr(f, promoted);
            }
        }
        MirExprKind::MapLit(entries) => {
            for (k, v) in entries {
                rewrite_sroa_expr(k, promoted);
                rewrite_sroa_expr(v, promoted);
            }
        }
        MirExprKind::Call { args, .. } => {
            for a in args {
                rewrite_sroa_expr(&mut a.expr, promoted);
            }
        }
        _ => {}
    }
}

fn rewrite_sroa_stmts(
    stmts: Vec<MirStmt>,
    f: &mut MirFunc,
    promoted: &HashMap<usize, Vec<usize>>,
    structs: &HashMap<String, MirStruct>,
) -> Vec<MirStmt> {
    let mut out = Vec::with_capacity(stmts.len());
    for s in stmts {
        match s {
            MirStmt::Assign { dst, is_decl, mut expr } => {
                if let Some(dst_fields) = promoted.get(&dst) {
                    match expr.kind {
                        MirExprKind::Construct { mut fields, .. } => {
                            for fe in &mut fields {
                                rewrite_sroa_expr(fe, promoted);
                            }
                            let needs_tmp = !is_decl && fields.iter().any(|fe| expr_uses_any(fe, dst_fields));
                            if needs_tmp {
                                let mut tmps = Vec::with_capacity(fields.len());
                                for fe in fields {
                                    let tid = alloc_caller_local(f, fe.ty.clone());
                                    let fty = fe.ty.clone();
                                    out.push(MirStmt::Assign { dst: tid, is_decl: true, expr: fe });
                                    tmps.push((tid, fty));
                                }
                                for (&df, (tid, fty)) in dst_fields.iter().zip(tmps) {
                                    out.push(MirStmt::Assign {
                                        dst: df,
                                        is_decl: false,
                                        expr: MirExpr { kind: MirExprKind::Local(tid), ty: fty, line: 0 },
                                    });
                                }
                            } else {
                                for (&df, fe) in dst_fields.iter().zip(fields) {
                                    out.push(MirStmt::Assign { dst: df, is_decl, expr: fe });
                                }
                            }
                            continue;
                        }
                        MirExprKind::Local(src) => {
                            if src == dst {
                                continue;
                            }
                            if let Some(src_fields) = promoted.get(&src) {
                                for (&df, &sf) in dst_fields.iter().zip(src_fields) {
                                    let fty = f.locals[sf].ty.clone();
                                    out.push(MirStmt::Assign {
                                        dst: df,
                                        is_decl,
                                        expr: MirExpr { kind: MirExprKind::Local(sf), ty: fty, line: 0 },
                                    });
                                }
                            } else if let Type::Struct(ref sname) = f.locals[src].ty {
                                let sd = &structs[sname];
                                let sty = f.locals[src].ty.clone();
                                for (fi, (&df, (fname, fty))) in dst_fields.iter().zip(&sd.fields).enumerate() {
                                    out.push(MirStmt::Assign {
                                        dst: df,
                                        is_decl,
                                        expr: MirExpr {
                                            kind: MirExprKind::FieldGet {
                                                base: Box::new(MirExpr {
                                                    kind: MirExprKind::Local(src),
                                                    ty: sty.clone(),
                                                    line: 0,
                                                }),
                                                field_idx: fi,
                                                field_name: fname.clone(),
                                            },
                                            ty: fty.clone(),
                                            line: 0,
                                        },
                                    });
                                }
                            }
                            continue;
                        }
                        _ => {}
                    }
                }
                rewrite_sroa_expr(&mut expr, promoted);
                out.push(MirStmt::Assign { dst, is_decl, expr });
            }
            MirStmt::PlaceSet { mut place, mut val } => {
                rewrite_sroa_place(&mut place, promoted);
                rewrite_sroa_expr(&mut val, promoted);
                out.push(match place {
                    MirPlace::Local(dst) => MirStmt::Assign { dst, is_decl: false, expr: val },
                    _ => MirStmt::PlaceSet { place, val },
                });
            }
            MirStmt::SliceSet { mut slice, mut idx, mut val, .. } => {
                rewrite_sroa_expr(&mut slice, promoted);
                rewrite_sroa_expr(&mut idx, promoted);
                rewrite_sroa_expr(&mut val, promoted);
                out.push(MirStmt::SliceSet { check: Check::Runtime, slice, idx, val });
            }
            MirStmt::If { mut cond, then_body, else_body } => {
                rewrite_sroa_expr(&mut cond, promoted);
                let tb = rewrite_sroa_stmts(then_body, f, promoted, structs);
                let eb = rewrite_sroa_stmts(else_body, f, promoted, structs);
                out.push(MirStmt::If { cond, then_body: tb, else_body: eb });
            }
            MirStmt::While { mut cond, step, body } => {
                rewrite_sroa_expr(&mut cond, promoted);
                let nb = rewrite_sroa_stmts(body, f, promoted, structs);
                let ns = rewrite_sroa_stmts(step, f, promoted, structs);
                out.push(MirStmt::While { cond, step: ns, body: nb });
            }
            MirStmt::Match { mut scrutinee, arms } => {
                rewrite_sroa_expr(&mut scrutinee, promoted);
                let narms = arms
                    .into_iter()
                    .map(|a| MirMatchArm {
                        pattern: a.pattern,
                        body: rewrite_sroa_stmts(a.body, f, promoted, structs),
                    })
                    .collect();
                out.push(MirStmt::Match { scrutinee, arms: narms });
            }
            MirStmt::ArenaScope { body } => {
                let nb = rewrite_sroa_stmts(body, f, promoted, structs);
                out.push(MirStmt::ArenaScope { body: nb });
            }
            MirStmt::TaskScope { body } => {
                let nb = rewrite_sroa_stmts(body, f, promoted, structs);
                out.push(MirStmt::TaskScope { body: nb });
            }
            MirStmt::LockScope { mut mutex, binding, is_mut, body } => {
                rewrite_sroa_expr(&mut mutex, promoted);
                let nb = rewrite_sroa_stmts(body, f, promoted, structs);
                out.push(MirStmt::LockScope { mutex, binding, is_mut, body: nb });
            }
            MirStmt::Assert { mut cond, line, text } => {
                rewrite_sroa_expr(&mut cond, promoted);
                out.push(MirStmt::Assert { cond, line, text });
            }
            MirStmt::Expr(mut e) => {
                if let MirExprKind::Intrinsic { ref name, ref args } = e.kind {
                    if name == "consume" && args.len() == 1 {
                        if let MirExprKind::Local(id) = args[0].kind {
                            if promoted.contains_key(&id) {
                                continue;
                            }
                        }
                    }
                }
                rewrite_sroa_expr(&mut e, promoted);
                out.push(MirStmt::Expr(e));
            }
            MirStmt::Return { mut val, unwind_arenas, unwind_scopes, unwind_locks } => {
                if let Some(ref mut e) = val {
                    rewrite_sroa_expr(e, promoted);
                }
                out.push(MirStmt::Return { val, unwind_arenas, unwind_scopes, unwind_locks });
            }
            other => out.push(other),
        }
    }
    out
}

fn sroa_func(f: &mut MirFunc, structs: &HashMap<String, MirStruct>) -> bool {
    if f.extern_c.is_some() {
        return false;
    }
    let mut escaped = HashSet::new();
    let mut decl_counts = HashMap::new();
    let mut copy_edges = Vec::new();
    for l in &f.locals {
        if l.is_param || l.is_mut_param {
            escaped.insert(l.id);
        }
    }
    scan_sroa_stmts(&f.body, &mut escaped, &mut decl_counts, &mut copy_edges);

    let orig_len = f.locals.len();
    let mut candidates = HashSet::new();
    for id in 0..orig_len {
        if escaped.contains(&id) || decl_counts.get(&id).copied().unwrap_or(0) != 1 {
            continue;
        }
        let sname = match &f.locals[id].ty {
            Type::Struct(s) => s.as_str(),
            _ => continue,
        };
        let Some(sd) = structs.get(sname) else {
            continue;
        };
        if sd.fields.is_empty() || !sd.fields.iter().all(|(_, ft)| is_scalar_field_type(ft)) {
            continue;
        }
        candidates.insert(id);
    }

    let mut rev_edges: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut wl: Vec<usize> = Vec::new();
    for &(dst, src) in &copy_edges {
        rev_edges.entry(dst).or_default().push(src);
        if !candidates.contains(&dst) && candidates.remove(&src) {
            wl.push(src);
        }
    }
    while let Some(bad) = wl.pop() {
        if let Some(srcs) = rev_edges.get(&bad) {
            for &src in srcs {
                if candidates.remove(&src) {
                    wl.push(src);
                }
            }
        }
    }

    let mut promoted: HashMap<usize, Vec<usize>> = HashMap::new();
    for id in 0..orig_len {
        if !candidates.contains(&id) {
            continue;
        }
        let sname = match &f.locals[id].ty {
            Type::Struct(s) => s.clone(),
            _ => continue,
        };
        let sd = &structs[&sname];
        let mut flocs = Vec::with_capacity(sd.fields.len());
        for (fname, fty) in &sd.fields {
            let fid = f.locals.len();
            f.locals.push(MirLocal {
                id: fid,
                name: format!("__sroa_{id}_{fname}"),
                ty: fty.clone(),
                is_param: false,
                is_mut_param: false,
            });
            flocs.push(fid);
        }
        promoted.insert(id, flocs);
    }

    if promoted.is_empty() {
        return false;
    }

    let body = std::mem::take(&mut f.body);
    f.body = rewrite_sroa_stmts(body, f, &promoted, structs);
    true
}

fn collect_mutated_stmts(stmts: &[MirStmt], mutated: &mut HashSet<usize>, decl_counts: &mut HashMap<usize, usize>) {
    let empty_preserves: HashSet<String> = HashSet::new();
    let mut unsound: HashSet<usize> = length_unsafe_locals(stmts, &empty_preserves);
    if !unsound.is_empty() {
        let mut edges: Vec<(usize, usize)> = Vec::new();
        collect_flow_edges(stmts, &mut edges);
        loop {
            let mut changed = false;
            for &(a, b) in &edges {
                if unsound.contains(&a) && unsound.insert(b) {
                    changed = true;
                }
                if unsound.contains(&b) && unsound.insert(a) {
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }
    collect_mutated_stmts_raw(stmts, mutated, decl_counts);
    mutated.extend(unsound);
}

fn collect_flow_edges(stmts: &[MirStmt], edges: &mut Vec<(usize, usize)>) {
    fn walk(st: &[MirStmt], edges: &mut Vec<(usize, usize)>) {
        for s in st {
            match s {
                MirStmt::Assign { dst, expr, .. } => {
                    let mut reads = HashSet::new();
                    collect_reads_expr(expr, &mut reads);
                    for r in reads {
                        edges.push((*dst, r));
                    }
                }
                MirStmt::If { then_body, else_body, .. } => {
                    walk(then_body, edges);
                    walk(else_body, edges);
                }
                MirStmt::While { step, body, .. } => {
                    walk(step, edges);
                    walk(body, edges);
                }
                MirStmt::Match { arms, .. } => {
                    for a in arms {
                        walk(&a.body, edges);
                    }
                }
                MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } => walk(body, edges),
                MirStmt::LockScope { body, .. } => walk(body, edges),
                _ => {}
            }
        }
    }
    walk(stmts, edges);
}

fn collect_mutated_stmts_raw(
    stmts: &[MirStmt],
    mutated: &mut HashSet<usize>,
    decl_counts: &mut HashMap<usize, usize>,
) {
    for s in stmts {
        match s {
            MirStmt::Assign { dst, is_decl, expr } => {
                if *is_decl {
                    *decl_counts.entry(*dst).or_insert(0) += 1;
                } else {
                    mutated.insert(*dst);
                }
                collect_mutated_expr(expr, mutated);
            }
            MirStmt::PlaceSet { place, val, .. } => {
                mark_place_escaped(place, mutated);
                collect_mutated_expr(val, mutated);
            }
            MirStmt::SliceSet { slice, idx, val, .. } => {
                collect_mutated_expr(slice, mutated);
                collect_mutated_expr(idx, mutated);
                collect_mutated_expr(val, mutated);
            }
            MirStmt::If { cond, then_body, else_body } => {
                collect_mutated_expr(cond, mutated);
                collect_mutated_stmts(then_body, mutated, decl_counts);
                collect_mutated_stmts(else_body, mutated, decl_counts);
            }
            MirStmt::While { cond, step, body } => {
                collect_mutated_expr(cond, mutated);
                collect_mutated_stmts(step, mutated, decl_counts);
                collect_mutated_stmts(body, mutated, decl_counts);
            }
            MirStmt::Match { scrutinee, arms } => {
                collect_mutated_expr(scrutinee, mutated);
                for a in arms {
                    match &a.pattern {
                        MirPattern::EnumVariant { binds, .. } => {
                            for &b in binds {
                                mutated.insert(b);
                            }
                        }
                        MirPattern::Ok(Some(b)) | MirPattern::Err(Some(b)) | MirPattern::Some(Some(b)) => {
                            mutated.insert(*b);
                        }
                        _ => {}
                    }
                    collect_mutated_stmts(&a.body, mutated, decl_counts);
                }
            }
            MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } => {
                collect_mutated_stmts(body, mutated, decl_counts);
            }
            MirStmt::LockScope { mutex, binding, body, .. } => {
                mutated.insert(*binding);
                collect_mutated_expr(mutex, mutated);
                collect_mutated_stmts(body, mutated, decl_counts);
            }
            MirStmt::Assert { cond, .. } | MirStmt::Expr(cond) => {
                collect_mutated_expr(cond, mutated);
            }
            MirStmt::Return { val: Some(e), .. } => {
                collect_mutated_expr(e, mutated);
            }
            MirStmt::Spawn { args, .. } => {
                for a in args {
                    collect_mutated_expr(a, mutated);
                }
            }
            _ => {}
        }
    }
}

pub fn may_mutate_local(expr: &MirExpr) -> bool {
    if contains_call_or_suspect_intrinsic(expr) {
        return true;
    }
    let mut changed = HashSet::new();
    collect_mutated_expr(expr, &mut changed);
    !changed.is_empty()
}



fn contains_call_or_suspect_intrinsic(e: &MirExpr) -> bool {
    match &e.kind {
        MirExprKind::Call { .. } => true,
        MirExprKind::Intrinsic { name, args } => {
            !is_readonly_intrinsic(name) || args.iter().any(contains_call_or_suspect_intrinsic)
        }
        MirExprKind::UnaryOp { expr, .. }
        | MirExprKind::Cast { expr, .. }
        | MirExprKind::FieldGet { base: expr, .. }
        | MirExprKind::SliceLen { slice: expr }
        | MirExprKind::PoolNew { cap: expr, .. }
        | MirExprKind::PoolLen { pool: expr }
        | MirExprKind::PoolCap { pool: expr }
        | MirExprKind::IdIndex { id: expr }
        | MirExprKind::IdGen { id: expr }
        | MirExprKind::Try { expr, .. }
        | MirExprKind::DeepClone(expr) => contains_call_or_suspect_intrinsic(expr),
        MirExprKind::ConstructWrapper { payload: Some(expr), .. } => contains_call_or_suspect_intrinsic(expr),
        MirExprKind::BinOp { lhs, rhs, .. }
        | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
        | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
        | MirExprKind::PoolInsert { pool: lhs, val: rhs }
        | MirExprKind::PoolGet { pool: lhs, id: rhs }
        | MirExprKind::PoolRemove { pool: lhs, id: rhs } => {
            contains_call_or_suspect_intrinsic(lhs) || contains_call_or_suspect_intrinsic(rhs)
        }
        MirExprKind::PoolSet { pool, id, val } => {
            contains_call_or_suspect_intrinsic(pool)
                || contains_call_or_suspect_intrinsic(id)
                || contains_call_or_suspect_intrinsic(val)
        }
        MirExprKind::If { cond, then_expr, else_expr } => {
            contains_call_or_suspect_intrinsic(cond)
                || contains_call_or_suspect_intrinsic(then_expr)
                || contains_call_or_suspect_intrinsic(else_expr)
        }
        MirExprKind::Construct { fields, .. }
        | MirExprKind::ConstructEnum { fields, .. }
        | MirExprKind::ListLit(fields)
        | MirExprKind::Interp(fields) => fields.iter().any(contains_call_or_suspect_intrinsic),
        MirExprKind::MapLit(entries) => entries
            .iter()
            .any(|(k, v)| contains_call_or_suspect_intrinsic(k) || contains_call_or_suspect_intrinsic(v)),
        _ => false,
    }
}

fn is_readonly_intrinsic(name: &str) -> bool {
    matches!(
        name,
        "is_some"
            | "is_ok"
            | "is_none"
            | "is_err"
            | "len"
            | "str_len"
            | "abs"
            | "min"
            | "max"
            | "sqrt"
            | "floor"
            | "ceil"
            | "round"
            | "pow"
            | "to_string"
            | "str_to_bytes"
            | "bytes_to_str"
            | "list_len"
            | "list_get"
            | "list_copy"
            | "list_slice"
            | "map_len"
            | "map_get"
            | "map_has"
            | "consume"
    )
}

fn mark_place_local(p: &MirPlace, out: &mut HashSet<usize>) {
    match p {
        MirPlace::Local(id) => {
            out.insert(*id);
        }
        MirPlace::Field(base, ..) => mark_place_local(base, out),
        MirPlace::Index(base, ..) => mark_place_local(base, out),
    }
}

fn scan_len_expr(e: &MirExpr, out: &mut HashSet<usize>, preserves: &HashSet<String>) {
    match &e.kind {
        MirExprKind::Intrinsic { name, args } => {
            if !is_readonly_intrinsic(name) {
                collect_reads_expr(e, out);
                return;
            }
            for a in args {
                scan_len_expr(a, out, preserves);
            }
        }
        MirExprKind::Call { args, .. } => {
            collect_reads_expr(e, out);
            for a in args {
                if let Some(p) = &a.mut_place {
                    mark_place_local(p, out);
                }
            }
        }
        MirExprKind::UnaryOp { expr, .. }
        | MirExprKind::Cast { expr, .. }
        | MirExprKind::FieldGet { base: expr, .. }
        | MirExprKind::SliceLen { slice: expr }
        | MirExprKind::PoolNew { cap: expr, .. }
        | MirExprKind::PoolLen { pool: expr }
        | MirExprKind::PoolCap { pool: expr }
        | MirExprKind::IdIndex { id: expr }
        | MirExprKind::IdGen { id: expr }
        | MirExprKind::Try { expr, .. }
        | MirExprKind::DeepClone(expr) => scan_len_expr(expr, out, preserves),
        MirExprKind::ConstructWrapper { payload: Some(expr), .. } => scan_len_expr(expr, out, preserves),
        MirExprKind::BinOp { lhs, rhs, .. }
        | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
        | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
        | MirExprKind::PoolInsert { pool: lhs, val: rhs }
        | MirExprKind::PoolGet { pool: lhs, id: rhs }
        | MirExprKind::PoolRemove { pool: lhs, id: rhs } => {
            scan_len_expr(lhs, out, preserves);
            scan_len_expr(rhs, out, preserves);
        }
        MirExprKind::PoolSet { pool, id, val } => {
            scan_len_expr(pool, out, preserves);
            scan_len_expr(id, out, preserves);
            scan_len_expr(val, out, preserves);
        }
        MirExprKind::If { cond, then_expr, else_expr } => {
            scan_len_expr(cond, out, preserves);
            scan_len_expr(then_expr, out, preserves);
            scan_len_expr(else_expr, out, preserves);
        }
        MirExprKind::Construct { fields, .. }
        | MirExprKind::ConstructEnum { fields, .. }
        | MirExprKind::ListLit(fields)
        | MirExprKind::Interp(fields) => {
            for f in fields {
                scan_len_expr(f, out, preserves);
            }
        }
        MirExprKind::MapLit(entries) => {
            for (k, v) in entries {
                scan_len_expr(k, out, preserves);
                scan_len_expr(v, out, preserves);
            }
        }
        _ => {}
    }
}

fn scan_len_stmts(
    stmts: &[MirStmt],
    out: &mut HashSet<usize>,
    edges: &mut Vec<(usize, usize)>,
    preserves: &HashSet<String>,
) {
    for s in stmts {
        match s {
            MirStmt::Assign { dst, expr, .. } => {
                if let MirExprKind::Local(src) = expr.kind {
                    if !out.contains(dst) {
                        edges.push((*dst, src));
                    }
                }
                scan_len_expr(expr, out, preserves);
            }
            MirStmt::PlaceSet { val, .. } => scan_len_expr(val, out, preserves),
            MirStmt::SliceSet { slice, idx, val, .. } => {
                let mut changed = HashSet::new();
                collect_mutated_expr(slice, &mut changed);
                collect_mutated_expr(idx, &mut changed);
                collect_mutated_expr(val, &mut changed);
                out.extend(changed);
                scan_len_expr(idx, out, preserves);
                scan_len_expr(val, out, preserves);
            }
            MirStmt::If { cond, then_body, else_body } => {
                scan_len_expr(cond, out, preserves);
                scan_len_stmts(then_body, out, edges, preserves);
                scan_len_stmts(else_body, out, edges, preserves);
            }
            MirStmt::While { cond, step, body } => {
                scan_len_expr(cond, out, preserves);
                scan_len_stmts(step, out, edges, preserves);
                scan_len_stmts(body, out, edges, preserves);
            }
            MirStmt::Match { scrutinee, arms } => {
                scan_len_expr(scrutinee, out, preserves);
                for a in arms {
                    scan_len_stmts(&a.body, out, edges, preserves);
                }
            }
            MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } => {
                scan_len_stmts(body, out, edges, preserves);
            }
            MirStmt::LockScope { mutex, binding, body, .. } => {
                out.insert(*binding);
                scan_len_expr(mutex, out, preserves);
                scan_len_stmts(body, out, edges, preserves);
            }
            MirStmt::Spawn { args, .. } => {
                for a in args {
                    if let MirExprKind::Local(id) = a.kind {
                        out.insert(id);
                    }
                    scan_len_expr(a, out, preserves);
                }
            }
            MirStmt::Assert { cond, .. } | MirStmt::Expr(cond) => scan_len_expr(cond, out, preserves),
            MirStmt::Return { val: Some(e), .. } => scan_len_expr(e, out, preserves),
            _ => {}
        }
    }
}

pub(super) fn length_unsafe_locals(stmts: &[MirStmt], preserves: &HashSet<String>) -> HashSet<usize> {
    let mut out = HashSet::new();
    let mut edges: Vec<(usize, usize)> = Vec::new();
    scan_len_stmts(stmts, &mut out, &mut edges, preserves);
    loop {
        let mut changed = false;
        for &(a, b) in &edges {
            if out.contains(&a) && out.insert(b) {
                changed = true;
            }
            if out.contains(&b) && out.insert(a) {
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    out
}

pub fn stage_call_values(args: &[MirCallArg]) -> bool {
    args.iter()
        .any(|arg| may_mutate_local(&arg.expr) || arg.mut_place.is_some())
}

fn collect_mutated_expr(e: &MirExpr, mutated: &mut HashSet<usize>) {
    match &e.kind {
        MirExprKind::Call { args, .. } => {
            for a in args {
                if let Some(ref p) = a.mut_place {
                    mark_place_escaped(p, mutated);
                }
                collect_mutated_expr(&a.expr, mutated);
            }
        }
        MirExprKind::UnaryOp { expr, .. }
        | MirExprKind::Cast { expr, .. }
        | MirExprKind::FieldGet { base: expr, .. }
        | MirExprKind::SliceLen { slice: expr }
        | MirExprKind::PoolNew { cap: expr, .. }
        | MirExprKind::PoolLen { pool: expr }
        | MirExprKind::PoolCap { pool: expr }
        | MirExprKind::IdIndex { id: expr }
        | MirExprKind::IdGen { id: expr }
        | MirExprKind::Try { expr, .. }
        | MirExprKind::DeepClone(expr) => collect_mutated_expr(expr, mutated),
        MirExprKind::ConstructWrapper { payload: Some(expr), .. } => collect_mutated_expr(expr, mutated),
        MirExprKind::BinOp { lhs, rhs, .. }
        | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
        | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
        | MirExprKind::PoolInsert { pool: lhs, val: rhs }
        | MirExprKind::PoolGet { pool: lhs, id: rhs }
        | MirExprKind::PoolRemove { pool: lhs, id: rhs } => {
            collect_mutated_expr(lhs, mutated);
            collect_mutated_expr(rhs, mutated);
        }
        MirExprKind::PoolSet { pool, id, val } => {
            collect_mutated_expr(pool, mutated);
            collect_mutated_expr(id, mutated);
            collect_mutated_expr(val, mutated);
        }
        MirExprKind::If { cond, then_expr, else_expr } => {
            collect_mutated_expr(cond, mutated);
            collect_mutated_expr(then_expr, mutated);
            collect_mutated_expr(else_expr, mutated);
        }
        MirExprKind::Construct { fields, .. }
        | MirExprKind::ConstructEnum { fields, .. }
        | MirExprKind::Intrinsic { args: fields, .. }
        | MirExprKind::ListLit(fields)
        | MirExprKind::Interp(fields) => {
            for f in fields {
                collect_mutated_expr(f, mutated);
            }
        }
        MirExprKind::MapLit(entries) => {
            for (k, v) in entries {
                collect_mutated_expr(k, mutated);
                collect_mutated_expr(v, mutated);
            }
        }
        _ => {}
    }
}

fn collect_const_copies(
    stmts: &[MirStmt],
    mutated: &HashSet<usize>,
    decl_counts: &HashMap<usize, usize>,
    locals: &[MirLocal],
    env: &mut HashMap<usize, MirExpr>,
) {
    for s in stmts {
        match s {
            MirStmt::Assign { dst, is_decl: true, expr } => {
                if !mutated.contains(dst) && decl_counts.get(dst).copied().unwrap_or(0) == 1 {
                    match &expr.kind {
                        MirExprKind::ConstInt(_) | MirExprKind::ConstFloat(_) | MirExprKind::ConstBool(_) => {
                            if expr.ty == locals[*dst].ty {
                                env.insert(*dst, expr.clone());
                            }
                        }
                        MirExprKind::Local(src) => {
                            if !mutated.contains(src) && locals[*src].ty == locals[*dst].ty {
                                env.insert(*dst, expr.clone());
                            }
                        }
                        _ => {}
                    }
                }
            }
            MirStmt::If { then_body, else_body, .. } => {
                collect_const_copies(then_body, mutated, decl_counts, locals, env);
                collect_const_copies(else_body, mutated, decl_counts, locals, env);
            }
            MirStmt::While { step, body, .. } => {
                collect_const_copies(body, mutated, decl_counts, locals, env);
                collect_const_copies(step, mutated, decl_counts, locals, env);
            }
            MirStmt::Match { arms, .. } => {
                for a in arms {
                    collect_const_copies(&a.body, mutated, decl_counts, locals, env);
                }
            }
            MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } | MirStmt::LockScope { body, .. } => {
                collect_const_copies(body, mutated, decl_counts, locals, env);
            }
            _ => {}
        }
    }
}

fn fold_int_binop(op: BinOp, a: i128, b: i128, ty: &Type) -> Option<MirExprKind> {
    let (lo, hi) = ty.int_bounds()?;
    let in_range = |v: i128| v >= lo && v <= hi;
    match op {
        BinOp::Add => {
            let v = a.checked_add(b)?;
            if in_range(v) { Some(MirExprKind::ConstInt(v)) } else { None }
        }
        BinOp::Sub => {
            let v = a.checked_sub(b)?;
            if in_range(v) { Some(MirExprKind::ConstInt(v)) } else { None }
        }
        BinOp::Mul => {
            let v = a.checked_mul(b)?;
            if in_range(v) { Some(MirExprKind::ConstInt(v)) } else { None }
        }
        BinOp::Div => {
            if b == 0 || (a == lo && b == -1) {
                return None;
            }
            let v = a / b;
            if in_range(v) { Some(MirExprKind::ConstInt(v)) } else { None }
        }
        BinOp::Mod => {
            if b == 0 || (a == lo && b == -1) {
                return None;
            }
            let v = a % b;
            if in_range(v) { Some(MirExprKind::ConstInt(v)) } else { None }
        }
        BinOp::BitAnd => {
            let v = match ty {
                Type::I8 => ((a as i8) & (b as i8)) as i128,
                Type::I16 => ((a as i16) & (b as i16)) as i128,
                Type::I32 => ((a as i32) & (b as i32)) as i128,
                Type::I64 => ((a as i64) & (b as i64)) as i128,
                Type::U8 => ((a as u8) & (b as u8)) as i128,
                Type::U16 => ((a as u16) & (b as u16)) as i128,
                Type::U32 => ((a as u32) & (b as u32)) as i128,
                Type::U64 => ((a as u64) & (b as u64)) as i128,
                _ => return None,
            };
            Some(MirExprKind::ConstInt(v))
        }
        BinOp::BitOr => {
            let v = match ty {
                Type::I8 => ((a as i8) | (b as i8)) as i128,
                Type::I16 => ((a as i16) | (b as i16)) as i128,
                Type::I32 => ((a as i32) | (b as i32)) as i128,
                Type::I64 => ((a as i64) | (b as i64)) as i128,
                Type::U8 => ((a as u8) | (b as u8)) as i128,
                Type::U16 => ((a as u16) | (b as u16)) as i128,
                Type::U32 => ((a as u32) | (b as u32)) as i128,
                Type::U64 => ((a as u64) | (b as u64)) as i128,
                _ => return None,
            };
            Some(MirExprKind::ConstInt(v))
        }
        BinOp::BitXor => {
            let v = match ty {
                Type::I8 => ((a as i8) ^ (b as i8)) as i128,
                Type::I16 => ((a as i16) ^ (b as i16)) as i128,
                Type::I32 => ((a as i32) ^ (b as i32)) as i128,
                Type::I64 => ((a as i64) ^ (b as i64)) as i128,
                Type::U8 => ((a as u8) ^ (b as u8)) as i128,
                Type::U16 => ((a as u16) ^ (b as u16)) as i128,
                Type::U32 => ((a as u32) ^ (b as u32)) as i128,
                Type::U64 => ((a as u64) ^ (b as u64)) as i128,
                _ => return None,
            };
            Some(MirExprKind::ConstInt(v))
        }
        BinOp::Shl => {
            let w = ty.int_bit_width()? as i128;
            if b < 0 || b >= w {
                return None;
            }
            let sh = b as u32;
            let v = match ty {
                Type::I8 => (a as i8).wrapping_shl(sh) as i128,
                Type::I16 => (a as i16).wrapping_shl(sh) as i128,
                Type::I32 => (a as i32).wrapping_shl(sh) as i128,
                Type::I64 => (a as i64).wrapping_shl(sh) as i128,
                Type::U8 => (a as u8).wrapping_shl(sh) as i128,
                Type::U16 => (a as u16).wrapping_shl(sh) as i128,
                Type::U32 => (a as u32).wrapping_shl(sh) as i128,
                Type::U64 => (a as u64).wrapping_shl(sh) as i128,
                _ => return None,
            };
            Some(MirExprKind::ConstInt(v))
        }
        BinOp::Shr => {
            let w = ty.int_bit_width()? as i128;
            if b < 0 || b >= w {
                return None;
            }
            let sh = b as u32;
            let v = match ty {
                Type::I8 => (a as i8).wrapping_shr(sh) as i128,
                Type::I16 => (a as i16).wrapping_shr(sh) as i128,
                Type::I32 => (a as i32).wrapping_shr(sh) as i128,
                Type::I64 => (a as i64).wrapping_shr(sh) as i128,
                Type::U8 => (a as u8).wrapping_shr(sh) as i128,
                Type::U16 => (a as u16).wrapping_shr(sh) as i128,
                Type::U32 => (a as u32).wrapping_shr(sh) as i128,
                Type::U64 => (a as u64).wrapping_shr(sh) as i128,
                _ => return None,
            };
            Some(MirExprKind::ConstInt(v))
        }
        BinOp::Eq => Some(MirExprKind::ConstBool(a == b)),
        BinOp::Ne => Some(MirExprKind::ConstBool(a != b)),
        BinOp::Lt => Some(MirExprKind::ConstBool(a < b)),
        BinOp::Le => Some(MirExprKind::ConstBool(a <= b)),
        BinOp::Gt => Some(MirExprKind::ConstBool(a > b)),
        BinOp::Ge => Some(MirExprKind::ConstBool(a >= b)),
        _ => None,
    }
}

fn simplify_expr(e: &mut MirExpr, env: &HashMap<usize, MirExpr>, changed: &mut bool) {
    if let MirExprKind::Local(id) = e.kind {
        if let Some(rep) = env.get(&id) {
            if rep.ty == e.ty {
                let line = e.line;
                *e = rep.clone();
                if line > 0 {
                    e.line = line;
                }
                *changed = true;
                return;
            }
        }
    }
    match &mut e.kind {
        MirExprKind::UnaryOp { op, expr } => {
            simplify_expr(expr, env, changed);
            match (*op, &expr.kind) {
                (UnOp::Not, MirExprKind::ConstBool(b)) => {
                    e.kind = MirExprKind::ConstBool(!*b);
                    *changed = true;
                }
                (UnOp::Neg, MirExprKind::ConstInt(n)) => {
                    if let Some((lo, hi)) = e.ty.int_bounds() {
                        if let Some(v) = n.checked_neg() {
                            if v >= lo && v <= hi {
                                e.kind = MirExprKind::ConstInt(v);
                                *changed = true;
                            }
                        }
                    }
                }
                (UnOp::Neg, MirExprKind::ConstFloat(x)) => {
                    e.kind = MirExprKind::ConstFloat(-*x);
                    *changed = true;
                }
                _ => {}
            }
        }
        MirExprKind::Cast { expr, to } => {
            simplify_expr(expr, env, changed);
            if expr.ty == *to {
                let inner = expr.as_ref().clone();
                *e = inner;
                *changed = true;
                return;
            }
            if let MirExprKind::ConstInt(n) = expr.kind {
                if let Some((lo, hi)) = to.int_bounds() {
                    if n >= lo && n <= hi {
                        e.kind = MirExprKind::ConstInt(n);
                        *changed = true;
                    }
                }
            }
        }
        MirExprKind::BinOp { op, lhs, rhs, .. } => {
            simplify_expr(lhs, env, changed);
            simplify_expr(rhs, env, changed);
            match (&lhs.kind, &rhs.kind) {
                (MirExprKind::ConstInt(a), MirExprKind::ConstInt(b)) => {
                    let fold_ty = if e.ty.is_int() { &e.ty } else { &lhs.ty };
                    if let Some(k) = fold_int_binop(*op, *a, *b, fold_ty) {
                        e.kind = k;
                        *changed = true;
                        return;
                    }
                }
                (MirExprKind::ConstBool(a), MirExprKind::ConstBool(b)) => {
                    let res = match op {
                        BinOp::And => Some(*a && *b),
                        BinOp::Or => Some(*a || *b),
                        BinOp::Implies => Some(!*a || *b),
                        BinOp::Eq => Some(*a == *b),
                        BinOp::Ne => Some(*a != *b),
                        _ => None,
                    };
                    if let Some(v) = res {
                        e.kind = MirExprKind::ConstBool(v);
                        *changed = true;
                        return;
                    }
                }
                (MirExprKind::ConstFloat(a), MirExprKind::ConstFloat(b)) if e.ty == Type::F64 => {
                    let res = match op {
                        BinOp::Add => Some(MirExprKind::ConstFloat(a + b)),
                        BinOp::Sub => Some(MirExprKind::ConstFloat(a - b)),
                        BinOp::Mul => Some(MirExprKind::ConstFloat(a * b)),
                        BinOp::Div if *b != 0.0 => Some(MirExprKind::ConstFloat(a / b)),
                        _ => None,
                    };
                    if let Some(MirExprKind::ConstFloat(v)) = res {
                        if v.is_finite() {
                            e.kind = MirExprKind::ConstFloat(v);
                            *changed = true;
                            return;
                        }
                    }
                }
                _ => {}
            }
            if e.ty.is_int() {
                match (*op, &lhs.kind, &rhs.kind) {
                    (BinOp::Add, _, MirExprKind::ConstInt(0))
                    | (BinOp::Sub, _, MirExprKind::ConstInt(0))
                    | (BinOp::Mul, _, MirExprKind::ConstInt(1))
                    | (BinOp::Div, _, MirExprKind::ConstInt(1)) => {
                        let inner = lhs.as_ref().clone();
                        *e = inner;
                        *changed = true;
                    }
                    (BinOp::Add, MirExprKind::ConstInt(0), _)
                    | (BinOp::Mul, MirExprKind::ConstInt(1), _) => {
                        let inner = rhs.as_ref().clone();
                        *e = inner;
                        *changed = true;
                    }
                    _ => {}
                }
            }
        }
        MirExprKind::FieldGet { base, .. }
        | MirExprKind::SliceLen { slice: base }
        | MirExprKind::PoolNew { cap: base, .. }
        | MirExprKind::PoolLen { pool: base }
        | MirExprKind::PoolCap { pool: base }
        | MirExprKind::IdIndex { id: base }
        | MirExprKind::IdGen { id: base }
        | MirExprKind::Try { expr: base, .. }
        | MirExprKind::DeepClone(base) => simplify_expr(base, env, changed),
        MirExprKind::ConstructWrapper { payload: Some(expr), .. } => simplify_expr(expr, env, changed),
        MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
        | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
        | MirExprKind::PoolInsert { pool: lhs, val: rhs }
        | MirExprKind::PoolGet { pool: lhs, id: rhs }
        | MirExprKind::PoolRemove { pool: lhs, id: rhs } => {
            simplify_expr(lhs, env, changed);
            simplify_expr(rhs, env, changed);
        }
        MirExprKind::PoolSet { pool, id, val } => {
            simplify_expr(pool, env, changed);
            simplify_expr(id, env, changed);
            simplify_expr(val, env, changed);
        }
        MirExprKind::If { cond, then_expr, else_expr } => {
            simplify_expr(cond, env, changed);
            simplify_expr(then_expr, env, changed);
            simplify_expr(else_expr, env, changed);
            if let MirExprKind::ConstBool(b) = cond.kind {
                *e = if b { (**then_expr).clone() } else { (**else_expr).clone() };
                *changed = true;
            }
        }
        MirExprKind::Intrinsic { name, args } => {
            for f in args.iter_mut() {
                simplify_expr(f, env, changed);
            }
            if args.len() == 2 && matches!(name.as_str(), "min" | "max") {
                if let (MirExprKind::ConstInt(a), MirExprKind::ConstInt(b)) = (&args[0].kind, &args[1].kind) {
                    let v = if name == "min" { (*a).min(*b) } else { (*a).max(*b) };
                    e.kind = MirExprKind::ConstInt(v);
                    *changed = true;
                }
            }
        }
        MirExprKind::Construct { fields, .. }
        | MirExprKind::ConstructEnum { fields, .. }
        | MirExprKind::ListLit(fields)
        | MirExprKind::Interp(fields) => {
            for f in fields {
                simplify_expr(f, env, changed);
            }
        }
        MirExprKind::MapLit(entries) => {
            for (k, v) in entries {
                simplify_expr(k, env, changed);
                simplify_expr(v, env, changed);
            }
        }
        MirExprKind::Call { args, .. } => {
            for a in args {
                if a.mut_place.is_none() {
                    simplify_expr(&mut a.expr, env, changed);
                }
            }
        }
        _ => {}
    }
}

fn simplify_stmts(stmts: Vec<MirStmt>, env: &HashMap<usize, MirExpr>, changed: &mut bool) -> Vec<MirStmt> {
    let mut out = Vec::with_capacity(stmts.len());
    for s in stmts {
        match s {
            MirStmt::Assign { dst, is_decl, mut expr } => {
                simplify_expr(&mut expr, env, changed);
                out.push(MirStmt::Assign { dst, is_decl, expr });
            }
            MirStmt::PlaceSet { mut place, mut val } => {
                simplify_place(&mut place, env, changed);
                simplify_expr(&mut val, env, changed);
                out.push(MirStmt::PlaceSet { place, val });
            }
            MirStmt::SliceSet { mut slice, mut idx, mut val, .. } => {
                simplify_expr(&mut slice, env, changed);
                simplify_expr(&mut idx, env, changed);
                simplify_expr(&mut val, env, changed);
                out.push(MirStmt::SliceSet { check: Check::Runtime, slice, idx, val });
            }
            MirStmt::If { mut cond, then_body, else_body } => {
                simplify_expr(&mut cond, env, changed);
                let tb = simplify_stmts(then_body, env, changed);
                let eb = simplify_stmts(else_body, env, changed);
                match cond.kind {
                    MirExprKind::ConstBool(true) => {
                        *changed = true;
                        out.extend(tb);
                    }
                    MirExprKind::ConstBool(false) => {
                        *changed = true;
                        out.extend(eb);
                    }
                    _ => out.push(MirStmt::If { cond, then_body: tb, else_body: eb }),
                }
            }
            MirStmt::While { mut cond, step, body } => {
                simplify_expr(&mut cond, env, changed);
                let nb = simplify_stmts(body, env, changed);
                let ns = simplify_stmts(step, env, changed);
                out.push(MirStmt::While { cond, step: ns, body: nb });
            }
            MirStmt::Match { mut scrutinee, arms } => {
                simplify_expr(&mut scrutinee, env, changed);
                let narms = arms
                    .into_iter()
                    .map(|a| MirMatchArm {
                        pattern: a.pattern,
                        body: simplify_stmts(a.body, env, changed),
                    })
                    .collect();
                out.push(MirStmt::Match { scrutinee, arms: narms });
            }
            MirStmt::ArenaScope { body } => {
                out.push(MirStmt::ArenaScope { body: simplify_stmts(body, env, changed) });
            }
            MirStmt::TaskScope { body } => {
                out.push(MirStmt::TaskScope { body: simplify_stmts(body, env, changed) });
            }
            MirStmt::LockScope { mut mutex, binding, is_mut, body } => {
                simplify_expr(&mut mutex, env, changed);
                out.push(MirStmt::LockScope {
                    mutex,
                    binding,
                    is_mut,
                    body: simplify_stmts(body, env, changed),
                });
            }
            MirStmt::Assert { mut cond, line, text } => {
                simplify_expr(&mut cond, env, changed);
                if matches!(cond.kind, MirExprKind::ConstBool(true)) {
                    *changed = true;
                } else {
                    out.push(MirStmt::Assert { cond, line, text });
                }
            }
            MirStmt::Return { mut val, unwind_arenas, unwind_scopes, unwind_locks } => {
                if let Some(ref mut e) = val {
                    simplify_expr(e, env, changed);
                }
                out.push(MirStmt::Return { val, unwind_arenas, unwind_scopes, unwind_locks });
            }
            MirStmt::Expr(mut e) => {
                simplify_expr(&mut e, env, changed);
                out.push(MirStmt::Expr(e));
            }
            other => out.push(other),
        }
    }
    out
}

fn simplify_func(f: &mut MirFunc) -> bool {
    if f.extern_c.is_some() {
        return false;
    }
    let mut mutated = HashSet::new();
    let mut decl_counts = HashMap::new();
    for l in &f.locals {
        if l.is_mut_param {
            mutated.insert(l.id);
        }
    }
    collect_mutated_stmts(&f.body, &mut mutated, &mut decl_counts);
    let mut env = HashMap::new();
    collect_const_copies(&f.body, &mutated, &decl_counts, &f.locals, &mut env);

    let mut changed = false;
    let body = std::mem::take(&mut f.body);
    f.body = simplify_stmts(body, &env, &mut changed);
    changed
}

fn collect_reads_expr(e: &MirExpr, reads: &mut HashSet<usize>) {
    match &e.kind {
        MirExprKind::Local(id) => {
            reads.insert(*id);
        }
        MirExprKind::UnaryOp { expr, .. }
        | MirExprKind::Cast { expr, .. }
        | MirExprKind::FieldGet { base: expr, .. }
        | MirExprKind::SliceLen { slice: expr }
        | MirExprKind::PoolNew { cap: expr, .. }
        | MirExprKind::PoolLen { pool: expr }
        | MirExprKind::PoolCap { pool: expr }
        | MirExprKind::IdIndex { id: expr }
        | MirExprKind::IdGen { id: expr }
        | MirExprKind::Try { expr, .. }
        | MirExprKind::DeepClone(expr) => collect_reads_expr(expr, reads),
        MirExprKind::ConstructWrapper { payload: Some(expr), .. } => collect_reads_expr(expr, reads),
        MirExprKind::BinOp { lhs, rhs, .. }
        | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
        | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
        | MirExprKind::PoolInsert { pool: lhs, val: rhs }
        | MirExprKind::PoolGet { pool: lhs, id: rhs }
        | MirExprKind::PoolRemove { pool: lhs, id: rhs } => {
            collect_reads_expr(lhs, reads);
            collect_reads_expr(rhs, reads);
        }
        MirExprKind::PoolSet { pool, id, val } => {
            collect_reads_expr(pool, reads);
            collect_reads_expr(id, reads);
            collect_reads_expr(val, reads);
        }
        MirExprKind::If { cond, then_expr, else_expr } => {
            collect_reads_expr(cond, reads);
            collect_reads_expr(then_expr, reads);
            collect_reads_expr(else_expr, reads);
        }
        MirExprKind::Construct { fields, .. }
        | MirExprKind::ConstructEnum { fields, .. }
        | MirExprKind::Intrinsic { args: fields, .. }
        | MirExprKind::ListLit(fields)
        | MirExprKind::Interp(fields) => {
            for f in fields {
                collect_reads_expr(f, reads);
            }
        }
        MirExprKind::MapLit(entries) => {
            for (k, v) in entries {
                collect_reads_expr(k, reads);
                collect_reads_expr(v, reads);
            }
        }
        MirExprKind::Call { args, .. } => {
            for a in args {
                collect_reads_expr(&a.expr, reads);
                if let Some(ref p) = a.mut_place {
                    mark_place_escaped(p, reads);
                }
            }
        }
        _ => {}
    }
}

fn collect_reads_stmts(stmts: &[MirStmt], reads: &mut HashSet<usize>) {
    for s in stmts {
        match s {
            MirStmt::Assign { expr, .. } | MirStmt::Expr(expr) | MirStmt::Assert { cond: expr, .. } => {
                collect_reads_expr(expr, reads);
            }
            MirStmt::PlaceSet { place, val, .. } => {
                collect_reads_place(place, reads);
                collect_reads_expr(val, reads);
            }
            MirStmt::SliceSet { slice, idx, val, .. } => {
                collect_reads_expr(slice, reads);
                collect_reads_expr(idx, reads);
                collect_reads_expr(val, reads);
            }
            MirStmt::If { cond, then_body, else_body } => {
                collect_reads_expr(cond, reads);
                collect_reads_stmts(then_body, reads);
                collect_reads_stmts(else_body, reads);
            }
            MirStmt::While { cond, step, body } => {
                collect_reads_expr(cond, reads);
                collect_reads_stmts(step, reads);
                collect_reads_stmts(body, reads);
            }
            MirStmt::Match { scrutinee, arms } => {
                collect_reads_expr(scrutinee, reads);
                for a in arms {
                    collect_reads_stmts(&a.body, reads);
                }
            }
            MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } => {
                collect_reads_stmts(body, reads);
            }
            MirStmt::LockScope { mutex, binding, body, .. } => {
                reads.insert(*binding);
                collect_reads_expr(mutex, reads);
                collect_reads_stmts(body, reads);
            }
            MirStmt::Return { val: Some(e), .. } => collect_reads_expr(e, reads),
            MirStmt::Spawn { args, .. } => {
                for a in args {
                    collect_reads_expr(a, reads);
                }
            }
            _ => {}
        }
    }
}

fn collect_kept_non_decl_assigns(
    stmts: &[MirStmt],
    reads: &HashSet<usize>,
    locals: &[MirLocal],
    out: &mut HashSet<usize>,
) {
    for s in stmts {
        match s {
            MirStmt::Assign { dst, is_decl: false, expr } => {
                let will_drop = !locals[*dst].is_param
                    && !locals[*dst].is_mut_param
                    && !reads.contains(dst)
                    && is_pure_local_or_const(expr);
                if !will_drop {
                    out.insert(*dst);
                }
            }
            MirStmt::If { then_body, else_body, .. } => {
                collect_kept_non_decl_assigns(then_body, reads, locals, out);
                collect_kept_non_decl_assigns(else_body, reads, locals, out);
            }
            MirStmt::While { step, body, .. } => {
                collect_kept_non_decl_assigns(step, reads, locals, out);
                collect_kept_non_decl_assigns(body, reads, locals, out);
            }
            MirStmt::Match { arms, .. } => {
                for a in arms {
                    collect_kept_non_decl_assigns(&a.body, reads, locals, out);
                }
            }
            MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } | MirStmt::LockScope { body, .. } => {
                collect_kept_non_decl_assigns(body, reads, locals, out);
            }
            _ => {}
        }
    }
}

fn drop_dead_stmts(
    stmts: Vec<MirStmt>,
    reads: &HashSet<usize>,
    kept_non_decl: &HashSet<usize>,
    locals: &[MirLocal],
    changed: &mut bool,
) -> Vec<MirStmt> {
    let mut out = Vec::with_capacity(stmts.len());
    for s in stmts {
        match s {
            MirStmt::Assign { dst, is_decl, expr } => {
                if !locals[dst].is_param
                    && !locals[dst].is_mut_param
                    && !reads.contains(&dst)
                    && is_pure_local_or_const(&expr)
                    && (!is_decl || !kept_non_decl.contains(&dst))
                {
                    *changed = true;
                    continue;
                }
                out.push(MirStmt::Assign { dst, is_decl, expr });
            }
            MirStmt::If { cond, then_body, else_body } => {
                out.push(MirStmt::If {
                    cond,
                    then_body: drop_dead_stmts(then_body, reads, kept_non_decl, locals, changed),
                    else_body: drop_dead_stmts(else_body, reads, kept_non_decl, locals, changed),
                });
            }
            MirStmt::While { cond, step, body } => {
                out.push(MirStmt::While {
                    cond,
                    step: drop_dead_stmts(step, reads, kept_non_decl, locals, changed),
                    body: drop_dead_stmts(body, reads, kept_non_decl, locals, changed),
                });
            }
            MirStmt::Match { scrutinee, arms } => {
                out.push(MirStmt::Match {
                    scrutinee,
                    arms: arms
                        .into_iter()
                        .map(|a| MirMatchArm {
                            pattern: a.pattern,
                            body: drop_dead_stmts(a.body, reads, kept_non_decl, locals, changed),
                        })
                        .collect(),
                });
            }
            MirStmt::ArenaScope { body } => {
                out.push(MirStmt::ArenaScope {
                    body: drop_dead_stmts(body, reads, kept_non_decl, locals, changed),
                });
            }
            MirStmt::TaskScope { body } => {
                out.push(MirStmt::TaskScope {
                    body: drop_dead_stmts(body, reads, kept_non_decl, locals, changed),
                });
            }
            MirStmt::LockScope { mutex, binding, is_mut, body } => {
                out.push(MirStmt::LockScope {
                    mutex,
                    binding,
                    is_mut,
                    body: drop_dead_stmts(body, reads, kept_non_decl, locals, changed),
                });
            }
            other => out.push(other),
        }
    }
    out
}

fn eliminate_dead_assigns(f: &mut MirFunc) -> bool {
    if f.extern_c.is_some() {
        return false;
    }
    let mut reads = HashSet::new();
    collect_reads_stmts(&f.body, &mut reads);
    let mut kept_non_decl = HashSet::new();
    collect_kept_non_decl_assigns(&f.body, &reads, &f.locals, &mut kept_non_decl);
    let mut changed = false;
    let body = std::mem::take(&mut f.body);
    f.body = drop_dead_stmts(body, &reads, &kept_non_decl, &f.locals, &mut changed);
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(id: usize, ty: Type) -> MirLocal {
        MirLocal { id, name: format!("v{id}"), ty, is_param: false, is_mut_param: false }
    }

    fn local_expr(id: usize, ty: Type) -> MirExpr {
        MirExpr { kind: MirExprKind::Local(id), ty, line: 0 }
    }

    fn call_expr(name: &str, args: Vec<MirExpr>, ty: Type) -> MirExpr {
        MirExpr {
            kind: MirExprKind::Call {
                func: name.to_string(),
                args: args.into_iter().map(|expr| MirCallArg { expr, mut_place: None }).collect(),
            },
            ty,
            line: 0,
        }
    }

    fn chain_program(n: usize) -> MirProgram {
        let mut funcs = Vec::with_capacity(n);
        for i in 0..n {
            let name = format!("f{i}");
            let callee = format!("f{}", i + 1);
            let body = if i + 1 < n {
                vec![MirStmt::Return {
                    val: Some(call_expr(&callee, vec![local_expr(0, Type::I64)], Type::I64)),
                    unwind_arenas: 0,
                    unwind_scopes: 0,
                    unwind_locks: Vec::new(),
                }]
            } else {
                vec![MirStmt::Return {
                    val: Some(local_expr(0, Type::I64)),
                    unwind_arenas: 0,
                    unwind_scopes: 0,
                    unwind_locks: Vec::new(),
                }]
            };
            funcs.push(MirFunc {
                source_file: Some("scale.mg".to_string()),
                line: i + 1,
                name,
                is_priv: false,
                extern_c: None,
                params: vec![MirParam { access: crate::ast::ParamAccess::Legacy, local: 0, name: "x".to_string(), is_mut: false, ty: Type::I64 }],
                ret: Type::I64,
                locals: vec![local(0, Type::I64)],
                growing_elements: Vec::new(),
                body,
                needs: Vec::new(),
            });
        }
        MirProgram { uses_systems: false, structs: Vec::new(), enums: Vec::new(), funcs, tests: Vec::new(), fuzzes: Vec::new() }
    }

    fn step_expr_mutated(e: &MirExpr, steps: &mut u64) {
        *steps += 1;
        match &e.kind {
            MirExprKind::BinOp { lhs, rhs, .. }
            | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
            | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
            | MirExprKind::PoolInsert { pool: lhs, val: rhs }
            | MirExprKind::PoolGet { pool: lhs, id: rhs }
            | MirExprKind::PoolRemove { pool: lhs, id: rhs } => {
                step_expr_mutated(lhs, steps);
                step_expr_mutated(rhs, steps);
            }
            MirExprKind::PoolSet { pool, id, val } => {
                step_expr_mutated(pool, steps);
                step_expr_mutated(id, steps);
                step_expr_mutated(val, steps);
            }
            MirExprKind::If { cond, then_expr, else_expr } => {
                step_expr_mutated(cond, steps);
                step_expr_mutated(then_expr, steps);
                step_expr_mutated(else_expr, steps);
            }
            MirExprKind::Call { args, .. } => {
                for a in args {
                    step_expr_mutated(&a.expr, steps);
                }
            }
            _ => {}
        }
    }

    fn step_stmts_mutated(stmts: &[MirStmt], steps: &mut u64) {
        for s in stmts {
            *steps += 1;
            match s {
                MirStmt::Assign { expr, .. } | MirStmt::Expr(expr) | MirStmt::Assert { cond: expr, .. } => {
                    step_expr_mutated(expr, steps)
                }
                MirStmt::If { cond, then_body, else_body } => {
                    step_expr_mutated(cond, steps);
                    step_stmts_mutated(then_body, steps);
                    step_stmts_mutated(else_body, steps);
                }
                MirStmt::While { step, body, .. } => {
                    step_stmts_mutated(step, steps);
                    step_stmts_mutated(body, steps);
                }
                MirStmt::Match { arms, .. } => {
                    for a in arms {
                        step_stmts_mutated(&a.body, steps);
                    }
                }
                MirStmt::Return { val: Some(e), .. } => step_expr_mutated(e, steps),
                _ => {}
            }
        }
    }

    fn program_steps(prog: &MirProgram) -> u64 {
        let mut steps = 0u64;
        for f in &prog.funcs {
            step_stmts_mutated(&f.body, &mut steps);
        }
        steps
    }

    #[test]
    fn inliner_scales_linearly_in_function_count() {
        let small = chain_program(50);
        let large = chain_program(500);
        let mut small_out = small.clone();
        let mut large_out = large.clone();
        let mut small_steps = 0u64;
        let mut large_steps = 0u64;
        inline_program_counted(&mut small_out, &mut small_steps);
        inline_program_counted(&mut large_out, &mut large_steps);
        let mut ref_mir = small.clone();
        optimize(&mut ref_mir);
        assert_eq!(small_out.funcs.len(), 50);
        assert_eq!(large_out.funcs.len(), 500);
        assert!(small_out.funcs[0].body.len() > small.funcs[0].body.len());
        assert!(ref_mir.funcs[0].body.len() <= small_out.funcs[0].body.len());
        let mut calls_before = HashSet::new();
        collect_calls_stmts(&small.funcs[0].body, &mut calls_before);
        let mut calls_after = HashSet::new();
        collect_calls_stmts(&small_out.funcs[0].body, &mut calls_after);
        assert!(calls_before.contains("f1"));
        assert!(!calls_after.contains("f1"), "inliner failed to eliminate call to f1");
        assert!(small_steps > 0 && large_steps > 0);
        assert!(
            large_steps <= small_steps * 15,
            "quadratic inliner regression: steps(50)={small_steps}, steps(500)={large_steps}"
        );
        let small_total = program_steps(&small) + small_steps;
        let large_total = program_steps(&large) + large_steps;
        assert!(
            large_total <= small_total * 15,
            "quadratic inliner regression: total(50)={small_total}, total(500)={large_total}"
        );
    }
}
