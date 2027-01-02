mod display;
mod json_codec;
mod loops;
mod rc;
mod simd;
mod vendor;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use crate::ast::{BinOp, Type, UnOp};
use crate::mir::*;
use crate::check::Command as CommandOp;

#[derive(Debug, Clone, Default)]
pub struct LinkConfig {
    pub libs: Vec<String>,
    pub lib_dirs: Vec<String>,
}

pub struct CBuildInfo {
    pub entry_fn: String,
    pub counted_fn: Option<String>,
    pub binary_bytes: u64,
    pub emit_ms: f64,
    pub clang_ms: f64,
    pub proved_count: usize,
    pub total_native_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum CType {
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    F32,
    F64,
    Bool,
    Void,
    Str,
    StrBuf,
    File,
    Context,
    Id,
    Idx,
    Struct(String),
    ArenaRef(Box<CType>),
    Enum(String),
    Slice(Box<CType>),
    Array(Box<CType>, usize),
    View,
    Option(Box<CType>),
    Result(Box<CType>, Box<CType>),
    Pool(Box<CType>),
    Table(Box<CType>),
    Map(Box<CType>, Box<CType>),
    Set(Box<CType>),
    Chan(Box<CType>),
    Mutex(Box<CType>),
}

impl CType {
    fn from_mir(ty: &Type) -> Self {
        match ty {
            Type::I8 => CType::I8,
            Type::I16 => CType::I16,
            Type::I32 => CType::I32,
            Type::I64 => CType::I64,
            Type::U8 => CType::U8,
            Type::U16 => CType::U16,
            Type::U32 => CType::U32,
            Type::U64 => CType::U64,
            Type::F32 => CType::F32,
            Type::F64 => CType::F64,
            Type::Bool => CType::Bool,
            Type::Void => CType::Void,
            Type::Str => CType::Str,
            Type::StrBuf => CType::StrBuf,
            Type::File => CType::File,
            Type::Context => CType::Context,
            Type::Id(_) => CType::Id,
            Type::Idx(_) => CType::Idx,
            Type::Struct(s) => CType::Struct(s.clone()),
            Type::ArenaRef(inner) => CType::ArenaRef(Box::new(CType::from_mir(inner))),
            Type::Enum(s) => CType::Enum(s.clone()),
            Type::Result(ok, err) => CType::Result(Box::new(CType::from_mir(ok)), Box::new(CType::from_mir(err))),
            Type::BytesView | Type::StrView => CType::View,
            Type::Simd(kind) => simd::storage(*kind),
            Type::Mask(32) => CType::U32,
            Type::Mask(16) => CType::U16,
            Type::Mask(_) => CType::U8,
            Type::Array(inner, n) => CType::Array(Box::new(CType::from_mir(inner)), *n),
            Type::List(inner) => CType::Slice(Box::new(CType::from_mir(inner))),
            Type::Option(inner) => CType::Option(Box::new(CType::from_mir(inner))),
            Type::Pool(inner) => CType::Pool(Box::new(CType::from_mir(inner))),
            Type::Table(inner) => CType::Table(Box::new(CType::from_mir(inner))),
            Type::Map(k, v) => CType::Map(Box::new(CType::from_mir(k)), Box::new(CType::from_mir(v))),
            Type::Set(k) => CType::Set(Box::new(CType::from_mir(k))),
            Type::Chan(inner) => CType::Chan(Box::new(CType::from_mir(inner))),
            Type::Mutex(inner) => CType::Mutex(Box::new(CType::from_mir(inner))),
            _ => CType::I64,
        }
    }

    fn is_float(&self) -> bool {
        matches!(self, CType::F32 | CType::F64)
    }

    fn is_scalar_zero_cmp(&self) -> bool {
        matches!(
            self,
            CType::I8
                | CType::I16
                | CType::I32
                | CType::I64
                | CType::U8
                | CType::U16
                | CType::U32
                | CType::U64
                | CType::Bool
                | CType::Idx
        )
    }

    fn mangle(&self) -> String {
        match self {
            CType::I8 => "i8".into(),
            CType::I16 => "i16".into(),
            CType::I32 => "i32".into(),
            CType::I64 => "i64".into(),
            CType::U8 => "u8".into(),
            CType::U16 => "u16".into(),
            CType::U32 => "u32".into(),
            CType::U64 => "u64".into(),
            CType::F32 => "f32".into(),
            CType::F64 => "f64".into(),
            CType::Bool => "bool".into(),
            CType::Void => "void".into(),
            CType::Str => "str".into(),
            CType::StrBuf => "strbuf".into(),
            CType::File => "file".into(),
            CType::Context => "context".into(),
            CType::Id => "id".into(),
            CType::Idx => "idx".into(),
            CType::Struct(s) => format!("s_{s}"),
            CType::ArenaRef(inner) => format!("arena_ref_{}", inner.mangle()),
            CType::Enum(s) => format!("e_{s}"),
            CType::Result(ok, err) => {
                let name = ok.mangle();
                format!("res_{}_{name}_{}", name.len(), err.mangle())
            }
            CType::Array(inner, n) => format!("arr_{n}_{}", inner.mangle()),
            CType::View => "view".into(),
            CType::Slice(inner) => format!("sl_{}", inner.mangle()),
            CType::Option(inner) => format!("opt_{}", inner.mangle()),
            CType::Pool(inner) => format!("pool_{}", inner.mangle()),
            CType::Table(inner) => format!("table_{}", inner.mangle()),
            CType::Map(k, v) => format!("map_{}_{}", k.mangle(), v.mangle()),
            CType::Set(k) => format!("set_{}", k.mangle()),
            CType::Chan(inner) => format!("chan_{}", inner.mangle()),
            CType::Mutex(inner) => format!("mutex_{}", inner.mangle()),
        }
    }

    fn suffix(&self) -> &'static str {
        match self {
            CType::I8 => "i8",
            CType::I16 => "i16",
            CType::I32 => "32",
            CType::I64 => "",
            CType::U8 => "u8",
            CType::U16 => "u16",
            CType::U32 => "u32",
            CType::U64 => "u64",
            CType::F32 => "f32",
            CType::F64 => "f64",
            _ => "",
        }
    }

    fn c_decl(&self) -> String {
        match self {
            CType::I8 => "int8_t".into(),
            CType::I16 => "int16_t".into(),
            CType::I32 => "int32_t".into(),
            CType::I64 => "int64_t".into(),
            CType::U8 => "uint8_t".into(),
            CType::U16 => "uint16_t".into(),
            CType::U32 => "uint32_t".into(),
            CType::U64 => "uint64_t".into(),
            CType::F32 => "float".into(),
            CType::F64 => "double".into(),
            CType::Bool => "bool".into(),
            CType::Void => "uint8_t".into(),
            CType::Str => "mg_str".into(),
            CType::StrBuf => "mg_strbuf *".into(),
            CType::File => "uint64_t".into(),
            CType::Context => "mg_context *".into(),
            CType::Id => "mg_id".into(),
            CType::Idx => "uint32_t".into(),
            CType::Struct(s) => format!("mg_s_{s}"),
            CType::ArenaRef(inner) => format!("{} *", inner.c_decl()),
            CType::Enum(s) => format!("mg_e_{s}"),
            CType::Result(..) => format!("mg_{}", self.mangle()),
            CType::Array(..) => format!("mg_{}", self.mangle()),
            CType::View => "mg_view".into(),
            CType::Slice(inner) => format!("mg_slice_{}", inner.mangle()),
            CType::Option(inner) if matches!(**inner, CType::ArenaRef(_)) => inner.c_decl(),
            CType::Option(inner) => format!("mg_opt_{}", inner.mangle()),
            CType::Pool(inner) => format!("mg_pool_{} *", inner.mangle()),
            CType::Table(inner) => format!("mg_table_{} *", inner.mangle()),
            CType::Map(k, v) => format!("mg_map_{}_{} *", k.mangle(), v.mangle()),
            CType::Set(k) => format!("mg_set_{} *", k.mangle()),
            CType::Chan(inner) => format!("mg_chan_{} *", inner.mangle()),
            CType::Mutex(inner) => format!("mg_mutex_{} *", inner.mangle()),
        }
    }

    fn zero_expr(&self) -> String {
        match self {
            CType::I8 => "INT8_C(0)".into(),
            CType::I16 => "INT16_C(0)".into(),
            CType::I32 => "INT32_C(0)".into(),
            CType::I64 => "INT64_C(0)".into(),
            CType::U8 => "UINT8_C(0)".into(),
            CType::U16 => "UINT16_C(0)".into(),
            CType::U32 => "UINT32_C(0)".into(),
            CType::U64 => "UINT64_C(0)".into(),
            CType::F32 => "0.0f".into(),
            CType::F64 => "0.0".into(),
            CType::Bool => "false".into(),
            CType::Void => "UINT8_C(0)".into(),
            CType::Str => "((mg_str){ UINT64_C(0), .u.h = { \"\", NULL } })".into(),
            CType::StrBuf | CType::ArenaRef(_) => "NULL".into(),
            CType::File => "UINT64_C(0)".into(),
            CType::Context => "NULL".into(),
            CType::Id => "UINT64_C(0)".into(),
            CType::Idx => "UINT32_C(0)".into(),
            CType::Struct(_) | CType::Enum(_) | CType::Result(..) | CType::Array(..) | CType::View => format!("({}){{ 0 }}", self.c_decl()),
            CType::Slice(inner) => format!("(mg_slice_{}){{0}}", inner.mangle()),
            CType::Option(inner) if matches!(**inner, CType::ArenaRef(_)) => "NULL".into(),
            CType::Option(inner) => format!("(mg_opt_{}){{ false, {} }}", inner.mangle(), inner.zero_expr()),
            CType::Pool(_) | CType::Table(_) | CType::Map(_, _) | CType::Set(_) | CType::Chan(_) | CType::Mutex(_) => "NULL".into(),
        }
    }
}

pub fn accepts_count(f: &MirFunc) -> bool {
    f.params.len() == 1 && f.params[0].ty == Type::I64 && !f.params[0].is_mut
}

fn find_entries<'a>(
    mir: &'a MirProgram,
    codegen: &Codegen<'a>,
) -> Result<(&'a MirFunc, Option<&'a MirFunc>), String> {
    let lookup = |name: &str| {
        mir.funcs.iter().find(|f| {
            f.name == name && f.extern_c.is_none() && codegen.eligible.contains(name)
                && (f.ret == Type::I64 || (name == "main" && f.ret == Type::Void))
                && (f.params.is_empty() || accepts_count(f))
        })
    };
    let benchmarks = ["bench_ledger", "bench_pathfind", "bench_game_pool", "bench_binary_trees"];
    let default = lookup("main")
        .or_else(|| lookup("entry"))
        .or_else(|| benchmarks.iter().find_map(|name| lookup(name)))
        .ok_or_else(|| {
            let Some(f) = mir.funcs.iter().find(|f| f.name == "main") else {
                return "no eligible native entry function found (expected `main`, `entry`, or `bench_*`)".to_string();
            };
            if !codegen.eligible.contains("main") {
                format!("[native_unsupported] {}", codegen.explain(mir, f))
            } else {
                "[native_entry] `main` must take no arguments or one i64 count and return void or i64".into()
            }
        })?;
    let counted = benchmarks.iter().filter_map(|name| lookup(name)).find(|f| accepts_count(f))
        .or_else(|| accepts_count(default).then_some(default));
    Ok((default, counted))
}

fn emit_entry_call(c: &mut String, f: &MirFunc, arg: &str) {
    let name = &f.name;
    if f.ret == Type::Void {
        let _ = writeln!(c, "    mg_fn_{name}({arg});");
    } else {
        let _ = writeln!(c, "    if (printf(\"%lld\\n\", (long long)mg_fn_{name}({arg})) < 0) mg_panic(\"stdout write failed\");");
    }
    c.push_str("    mg_flush_stdout_checked();\n");
    c.push_str("    return 0;\n");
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

#[derive(Default)]
struct CFunctionUses<'a> {
    calls: HashSet<&'a str>,
    borrowed_strings: HashSet<usize>,
}

fn collect_calls_expr<'a>(e: &'a MirExpr, out: &mut CFunctionUses<'a>) {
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
        | MirExprKind::DeepClone(expr) => {
            collect_calls_expr(expr, out);
        }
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
        | MirExprKind::ListLit(fields)
        | MirExprKind::Interp(fields) => {
            for f in fields {
                collect_calls_expr(f, out);
            }
        }
        MirExprKind::Intrinsic { name, args } => {
            if name == "str_view" && let MirExprKind::Local(id) = args[0].kind {
                out.borrowed_strings.insert(id);
            }
            for arg in args {
                collect_calls_expr(arg, out);
            }
        }
        MirExprKind::Call { func, args } => {
            out.calls.insert(func.as_str());
            for a in args {
                collect_calls_expr(&a.expr, out);
            }
        }
        _ => {}
    }
}

fn collect_calls_place<'a>(place: &'a MirPlace, out: &mut CFunctionUses<'a>) {
    match place {
        MirPlace::Local(_) => {}
        MirPlace::Field(base, ..) => collect_calls_place(base, out),
        MirPlace::Index(base, idx, ..) => {
            collect_calls_place(base, out);
            collect_calls_expr(idx, out);
        }
    }
}

fn collect_calls_stmts<'a>(stmts: &'a [MirStmt], out: &mut CFunctionUses<'a>) {
    for s in stmts {
        match s {
            MirStmt::Assign { expr, .. } | MirStmt::Expr(expr) | MirStmt::Assert { cond: expr, .. } => {
                collect_calls_expr(expr, out);
            }
            MirStmt::PlaceSet { place, val, .. } => {
                collect_calls_place(place, out);
                collect_calls_expr(val, out);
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
                out.calls.insert(func.as_str());
                for a in args {
                    collect_calls_expr(a, out);
                }
            }
            MirStmt::Return { val: Some(e), .. } => collect_calls_expr(e, out),
            _ => {}
        }
    }
}

fn can_reach<'a>(
    target: &'a str,
    curr: &'a str,
    graph: &HashMap<&'a str, HashSet<&'a str>>,
    visited: &mut HashSet<&'a str>,
) -> bool {
    let Some(edges) = graph.get(curr) else { return false };
    for &next in edges {
        if next == target {
            return true;
        }
        if visited.insert(next) && can_reach(target, next, graph, visited) {
            return true;
        }
    }
    false
}

fn compute_inline_hints(mir: &MirProgram, eligible: &HashSet<&str>) -> HashSet<String> {
    let mut graph: HashMap<&str, HashSet<&str>> = HashMap::new();
    for f in &mir.funcs {
        if !eligible.contains(f.name.as_str()) {
            continue;
        }
        let mut uses = CFunctionUses::default();
        collect_calls_stmts(&f.body, &mut uses);
        uses.calls.retain(|c| eligible.contains(c));
        graph.insert(f.name.as_str(), uses.calls);
    }
    let mut hints = HashSet::new();
    for f in &mir.funcs {
        if !eligible.contains(f.name.as_str()) || stmt_count(&f.body) > 40 {
            continue;
        }
        let mut visited = HashSet::new();
        if !can_reach(f.name.as_str(), f.name.as_str(), &graph, &mut visited) {
            hints.insert(f.name.clone());
        }
    }
    hints
}

fn collect_compound_types_from_type(ty: &Type, out: &mut BTreeSet<CType>) {
    match ty {
        Type::Simd(kind) => {
            out.insert(simd::storage(*kind));
        }
        Type::Array(inner, _) => {
            collect_compound_types_from_type(inner, out);
            out.insert(CType::from_mir(ty));
        }
        Type::List(inner) => {
            collect_compound_types_from_type(inner, out);
            out.insert(CType::Slice(Box::new(CType::from_mir(inner))));
        }
        Type::Result(ok, err) => {
            collect_compound_types_from_type(ok, out);
            collect_compound_types_from_type(err, out);
            out.insert(CType::from_mir(ty));
        }
        Type::Option(inner) => {
            collect_compound_types_from_type(inner, out);
            out.insert(CType::Option(Box::new(CType::from_mir(inner))));
        }
        Type::Pool(inner) => {
            collect_compound_types_from_type(inner, out);
            out.insert(CType::Option(Box::new(CType::Id)));
            out.insert(CType::Option(Box::new(CType::from_mir(inner))));
            out.insert(CType::Pool(Box::new(CType::from_mir(inner))));
        }
        Type::Table(inner) => {
            if *inner.as_ref() != Type::Unknown {
                collect_compound_types_from_type(inner, out);
                out.insert(CType::Table(Box::new(CType::from_mir(inner))));
            }
        }
        Type::Idx(inner) => {
            if *inner.as_ref() != Type::Unknown {
                collect_compound_types_from_type(inner, out);
            }
        }
        Type::Map(k, v) => {
            if *k.as_ref() != Type::Unknown && *v.as_ref() != Type::Unknown {
                collect_compound_types_from_type(k, out);
                collect_compound_types_from_type(v, out);
                let ck = CType::from_mir(k);
                let cv = CType::from_mir(v);
                out.insert(CType::Slice(Box::new(ck.clone())));
                out.insert(CType::Slice(Box::new(cv.clone())));
                out.insert(CType::Option(Box::new(cv.clone())));
                out.insert(CType::Map(Box::new(ck), Box::new(cv)));
            }
        }
        Type::Set(k) => {
            if *k.as_ref() != Type::Unknown {
                collect_compound_types_from_type(k, out);
                let ck = CType::from_mir(k);
                out.insert(CType::Slice(Box::new(ck.clone())));
                out.insert(CType::Set(Box::new(ck)));
            }
        }
        Type::Chan(inner) => {
            if *inner.as_ref() != Type::Unknown {
                collect_compound_types_from_type(inner, out);
                out.insert(CType::Chan(Box::new(CType::from_mir(inner))));
            }
        }
        Type::Mutex(inner) => {
            if *inner.as_ref() != Type::Unknown {
                collect_compound_types_from_type(inner, out);
                out.insert(CType::Mutex(Box::new(CType::from_mir(inner))));
            }
        }
        _ => {}
    }
}

fn collect_compound_types_expr(e: &MirExpr, out: &mut BTreeSet<CType>, bounded: &mut BTreeSet<CType>) {
    collect_compound_types_from_type(&e.ty, out);
    match &e.kind {
        MirExprKind::Intrinsic { name, args } if name == "arena_list" => {
            if let Type::List(elem) = &e.ty {
                bounded.insert(CType::from_mir(elem));
            }
            for arg in args {
                collect_compound_types_expr(arg, out, bounded);
            }
        }
        MirExprKind::Lambda { pre, body, .. } => {
            collect_compound_types_stmts(pre, out, bounded);
            collect_compound_types_expr(body, out, bounded);
        }
        MirExprKind::UnaryOp { expr, .. }
        | MirExprKind::Cast { expr, .. }
        | MirExprKind::FieldGet { base: expr, .. }
        | MirExprKind::SliceLen { slice: expr }
        | MirExprKind::PoolLen { pool: expr }
        | MirExprKind::PoolCap { pool: expr }
        | MirExprKind::IdIndex { id: expr }
        | MirExprKind::IdGen { id: expr }
        | MirExprKind::Try { expr, .. }
        | MirExprKind::DeepClone(expr) => collect_compound_types_expr(expr, out, bounded),
        MirExprKind::PoolNew { cap, elem_ty } => {
            collect_compound_types_expr(cap, out, bounded);
            collect_compound_types_from_type(&Type::Pool(Box::new(elem_ty.clone())), out);
        }
        MirExprKind::ConstructWrapper { payload: Some(expr), .. } => collect_compound_types_expr(expr, out, bounded),
        MirExprKind::BinOp { lhs, rhs, .. }
        | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
        | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
        | MirExprKind::PoolInsert { pool: lhs, val: rhs }
        | MirExprKind::PoolGet { pool: lhs, id: rhs }
        | MirExprKind::PoolRemove { pool: lhs, id: rhs } => {
            collect_compound_types_expr(lhs, out, bounded);
            collect_compound_types_expr(rhs, out, bounded);
        }
        MirExprKind::PoolSet { pool, id, val } => {
            collect_compound_types_expr(pool, out, bounded);
            collect_compound_types_expr(id, out, bounded);
            collect_compound_types_expr(val, out, bounded);
        }
        MirExprKind::If { cond, then_expr, else_expr } => {
            collect_compound_types_expr(cond, out, bounded);
            collect_compound_types_expr(then_expr, out, bounded);
            collect_compound_types_expr(else_expr, out, bounded);
        }
        MirExprKind::Construct { fields, .. }
        | MirExprKind::ConstructEnum { fields, .. }
        | MirExprKind::Intrinsic { args: fields, .. }
        | MirExprKind::ListLit(fields)
        | MirExprKind::Interp(fields) => {
            for f in fields {
                collect_compound_types_expr(f, out, bounded);
            }
        }
        MirExprKind::MapLit(entries) => {
            for (k, v) in entries {
                collect_compound_types_expr(k, out, bounded);
                collect_compound_types_expr(v, out, bounded);
            }
        }
        MirExprKind::Call { args, .. } => {
            for a in args {
                collect_compound_types_expr(&a.expr, out, bounded);
            }
        }
        _ => {}
    }
}

fn collect_compound_types_place(place: &MirPlace, out: &mut BTreeSet<CType>, bounded: &mut BTreeSet<CType>) {
    match place {
        MirPlace::Local(_) => {}
        MirPlace::Field(base, ..) => collect_compound_types_place(base, out, bounded),
        MirPlace::Index(base, idx, elem_ty, _) => {
            collect_compound_types_place(base, out, bounded);
            collect_compound_types_expr(idx, out, bounded);
            collect_compound_types_from_type(&Type::List(Box::new(elem_ty.clone())), out);
        }
    }
}

fn collect_compound_types_stmts(stmts: &[MirStmt], out: &mut BTreeSet<CType>, bounded: &mut BTreeSet<CType>) {
    for s in stmts {
        match s {
            MirStmt::Assign { expr, .. }
            | MirStmt::Expr(expr)
            | MirStmt::Assert { cond: expr, .. } => collect_compound_types_expr(expr, out, bounded),
            MirStmt::PlaceSet { place, val, .. } => {
                collect_compound_types_place(place, out, bounded);
                collect_compound_types_expr(val, out, bounded);
            }
            MirStmt::SliceSet { slice, idx, val, .. } => {
                collect_compound_types_expr(slice, out, bounded);
                collect_compound_types_expr(idx, out, bounded);
                collect_compound_types_expr(val, out, bounded);
            }
            MirStmt::If { cond, then_body, else_body } => {
                collect_compound_types_expr(cond, out, bounded);
                collect_compound_types_stmts(then_body, out, bounded);
                collect_compound_types_stmts(else_body, out, bounded);
            }
            MirStmt::While { cond, step, body } => {
                collect_compound_types_expr(cond, out, bounded);
                collect_compound_types_stmts(step, out, bounded);
                collect_compound_types_stmts(body, out, bounded);
            }
            MirStmt::Match { scrutinee, arms } => {
                collect_compound_types_expr(scrutinee, out, bounded);
                for a in arms {
                    collect_compound_types_stmts(&a.body, out, bounded);
                }
            }
            MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } => collect_compound_types_stmts(body, out, bounded),
            MirStmt::LockScope { mutex, body, .. } => {
                collect_compound_types_expr(mutex, out, bounded);
                collect_compound_types_stmts(body, out, bounded);
            }
            MirStmt::Spawn { args, .. } => {
                for a in args {
                    collect_compound_types_expr(a, out, bounded);
                }
            }
            MirStmt::Return { val: Some(e), .. } => collect_compound_types_expr(e, out, bounded),
            _ => {}
        }
    }
}

fn collect_all_compound_types(
    mir: &MirProgram,
    eligible: &HashSet<&str>,
    structs: &HashMap<&str, &MirStruct>,
    enums: &HashMap<&str, &MirEnum>,
    bounded: &mut BTreeSet<CType>,
) -> Vec<CType> {
    let mut set = BTreeSet::new();
    for sd in structs.values() {
        for (_, ft) in &sd.fields {
            collect_compound_types_from_type(ft, &mut set);
        }
    }
    for ed in enums.values() {
        for (_, fields) in &ed.variants {
            for ft in fields {
                collect_compound_types_from_type(ft, &mut set);
            }
        }
    }
    for f in &mir.funcs {
        if !eligible.contains(f.name.as_str()) {
            continue;
        }
        collect_compound_types_from_type(&f.ret, &mut set);
        for l in &f.locals {
            collect_compound_types_from_type(&l.ty, &mut set);
        }
        collect_compound_types_stmts(&f.body, &mut set, bounded);
    }
    set.into_iter().collect()
}

fn fmt_typed_int(n: i128, ty: &CType) -> String {
    match ty {
        CType::I8 => format!("((int8_t)({n}))"),
        CType::I16 => format!("((int16_t)({n}))"),
        CType::I32 => {
            if n == i32::MIN as i128 {
                "INT32_MIN".into()
            } else {
                format!("INT32_C({n})")
            }
        }
        CType::I64 => {
            if n == i64::MIN as i128 {
                "INT64_MIN".into()
            } else {
                format!("INT64_C({n})")
            }
        }
        CType::U8 => format!("((uint8_t)({n}u))"),
        CType::U16 => format!("((uint16_t)({n}u))"),
        CType::U32 => format!("UINT32_C({n})"),
        CType::U64 => format!("UINT64_C({n})"),
        _ => format!("INT64_C({n})"),
    }
}

fn fmt_c_float(x: f64, is_f32: bool) -> String {
    let s = if is_f32 { format!("{:?}", x as f32) } else { format!("{x:?}") };
    if matches!(s.as_str(), "inf" | "-inf") {
        let sign = if x.is_sign_negative() { "-" } else { "" };
        let suffix = if is_f32 { "f" } else { "" };
        return format!("{sign}__builtin_inf{suffix}()");
    }
    let base = if s.contains('.') || s.contains('e') || s.contains('E') {
        s
    } else {
        format!("{s}.0")
    };
    if is_f32 {
        format!("{base}f")
    } else {
        base
    }
}

#[derive(Clone)]
struct PmapSite<'a> {
    id: usize,
    expr_ptr: *const MirExpr,
    elem: CType,
    ret: CType,
    callee: Option<String>,
    captures: Vec<(usize, Type, CType)>,
    lambda: Option<&'a MirExpr>,
    source_file: Option<String>,
}

struct CEmitCtx<'a> {
    commands: RefCell<BTreeSet<CommandOp>>,
    displayed: RefCell<BTreeSet<CType>>,
    json_encoded: RefCell<BTreeSet<CType>>,
    json_decoded: RefCell<BTreeSet<CType>>,
    uses_net: Cell<bool>,
    uses_json: Cell<bool>,
    uses_utf8: Cell<bool>,
    uses_crypto: Cell<bool>,
    uses_sysops: Cell<bool>,
    uses_telemetry: Cell<bool>,
    uses_simd: Cell<bool>,
    growing: BTreeSet<CType>,
    heap_slices: BTreeSet<CType>,
    managed_structs: HashSet<String>,
    managed_enums: HashSet<String>,
    borrowed_structs: HashSet<&'a str>,
    exclusive_params: HashMap<(&'a str, usize), CType>,
    moves: RefCell<rc::Moves>,
    single_threaded_release: bool,
    small_slices: bool,
    loop_access: RefCell<Option<loops::Access>>,
    raw_float_simd: Cell<bool>,
    defer_simd_locals: RefCell<HashMap<usize, String>>,
    pmap_sites: HashMap<*const MirExpr, usize>,
    func_file: HashMap<&'a str, String>,
    structs: &'a HashMap<&'a str, &'a MirStruct>,
    enums: &'a HashMap<&'a str, &'a MirEnum>,
    funcs: &'a HashMap<&'a str, &'a MirFunc>,
}

fn exclusive_view(param: &crate::mir::MirParam) -> bool {
    param.access == crate::ast::ParamAccess::NoaliasReadonly && param.ty == Type::BytesView
}

fn exclusive_element(param: &crate::mir::MirParam) -> Option<CType> {
    if matches!(param.access, crate::ast::ParamAccess::NoaliasReadonly | crate::ast::ParamAccess::NoaliasMut) {
        if let Type::List(elem) = &param.ty
            && (elem.is_numeric() || **elem == Type::Bool)
        {
            return Some(CType::from_mir(elem));
        }
        if exclusive_view(param) {
            return Some(CType::U8);
        }
    }
    None
}

fn exclusive_expr_ok(
    e: &MirExpr,
    local: usize,
    access: crate::ast::ParamAccess,
    is_view: bool,
    funcs: &HashMap<&str, &MirFunc>,
    active: &HashMap<(&str, usize), CType>,
) -> bool {
    let sub = |x: &MirExpr| exclusive_expr_ok(x, local, access, is_view, funcs, active);
    match &e.kind {
        MirExprKind::Local(id) => *id != local,
        MirExprKind::SliceGet { slice, idx, .. } => {
            (matches!(slice.kind, MirExprKind::Local(id) if id == local) || sub(slice)) && sub(idx)
        }
        MirExprKind::SliceLen { slice } => {
            matches!(slice.kind, MirExprKind::Local(id) if id == local) || sub(slice)
        }
        MirExprKind::Intrinsic { name, args } => {
            let allow_idx: Option<usize> = match name.as_str() {
                "simd_load" | "simd_load_window" => Some(0),
                "simd_store" | "simd_store_window" if access == crate::ast::ParamAccess::NoaliasMut => Some(1),
                "view_len" | "view_get" | "view_slice" | "view_prefix" | "view_suffix"
                | "view_find_byte" | "view_parse_i64" | "view_to_utf8" | "view_to_owned" if is_view => Some(0),
                _ => None,
            };
            args.iter().enumerate().all(|(i, a)| {
                (allow_idx == Some(i) && matches!(a.kind, MirExprKind::Local(id) if id == local)) || sub(a)
            })
        }
        MirExprKind::Call { func, args } => {
            let callee = funcs.get(func.as_str()).copied();
            args.iter().enumerate().all(|(i, a)| {
                let forwarded = matches!(a.expr.kind, MirExprKind::Local(id) if id == local)
                    && callee.and_then(|cf| cf.params.get(i)).is_some_and(|cp| {
                        active.contains_key(&(func.as_str(), cp.local))
                            && !(access == crate::ast::ParamAccess::NoaliasReadonly
                                && cp.access == crate::ast::ParamAccess::NoaliasMut)
                    });
                forwarded || (a.mut_place.as_ref().is_none_or(|p| !exclusive_place_mentions(p, local)) && sub(&a.expr))
            })
        }
        MirExprKind::UnaryOp { expr, .. }
        | MirExprKind::Cast { expr, .. }
        | MirExprKind::FieldGet { base: expr, .. }
        | MirExprKind::PoolNew { cap: expr, .. }
        | MirExprKind::PoolLen { pool: expr }
        | MirExprKind::PoolCap { pool: expr }
        | MirExprKind::IdIndex { id: expr }
        | MirExprKind::IdGen { id: expr }
        | MirExprKind::Try { expr, .. }
        | MirExprKind::DeepClone(expr) => sub(expr),
        MirExprKind::ConstructWrapper { payload: Some(expr), .. } => sub(expr),
        MirExprKind::BinOp { lhs, rhs, .. }
        | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
        | MirExprKind::PoolInsert { pool: lhs, val: rhs }
        | MirExprKind::PoolGet { pool: lhs, id: rhs }
        | MirExprKind::PoolRemove { pool: lhs, id: rhs } => sub(lhs) && sub(rhs),
        MirExprKind::PoolSet { pool, id, val } => sub(pool) && sub(id) && sub(val),
        MirExprKind::If { cond, then_expr, else_expr } => sub(cond) && sub(then_expr) && sub(else_expr),
        MirExprKind::Construct { fields, .. }
        | MirExprKind::ConstructEnum { fields, .. }
        | MirExprKind::ListLit(fields)
        | MirExprKind::Interp(fields) => fields.iter().all(sub),
        MirExprKind::MapLit(entries) => entries.iter().all(|(k, v)| sub(k) && sub(v)),
        _ => true,
    }
}

fn exclusive_place_mentions(place: &MirPlace, local: usize) -> bool {
    match place {
        MirPlace::Local(id) => *id == local,
        MirPlace::Field(base, ..) | MirPlace::Index(base, ..) => exclusive_place_mentions(base, local),
    }
}

fn exclusive_stmts_ok(
    stmts: &[MirStmt],
    local: usize,
    access: crate::ast::ParamAccess,
    is_view: bool,
    funcs: &HashMap<&str, &MirFunc>,
    active: &HashMap<(&str, usize), CType>,
) -> bool {
    let sub = |x: &MirExpr| exclusive_expr_ok(x, local, access, is_view, funcs, active);
    let block = |body: &[MirStmt]| exclusive_stmts_ok(body, local, access, is_view, funcs, active);
    stmts.iter().all(|s| match s {
        MirStmt::Assign { dst, expr, .. } => *dst != local && sub(expr),
        MirStmt::PlaceSet { place, val } => {
            !exclusive_place_mentions(place, local) && sub(val)
        }
        MirStmt::SliceSet { slice, idx, val, .. } => {
            let allow_slice = access == crate::ast::ParamAccess::NoaliasMut
                && matches!(slice.kind, MirExprKind::Local(id) if id == local);
            (allow_slice || sub(slice)) && sub(idx) && sub(val)
        }
        MirStmt::Expr(expr) | MirStmt::Assert { cond: expr, .. } | MirStmt::Return { val: Some(expr), .. } => sub(expr),
        MirStmt::If { cond, then_body, else_body } => sub(cond) && block(then_body) && block(else_body),
        MirStmt::While { cond, step, body } => sub(cond) && block(step) && block(body),
        MirStmt::Match { scrutinee, arms } => sub(scrutinee) && arms.iter().all(|a| block(&a.body)),
        MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } => block(body),
        MirStmt::LockScope { mutex, body, .. } => sub(mutex) && block(body),
        MirStmt::Spawn { args, .. } => args.iter().all(sub),
        MirStmt::Break { .. } | MirStmt::Continue { .. } | MirStmt::Return { val: None, .. } => true,
    })
}

fn collect_exclusive_params<'a>(
    mir: &'a MirProgram,
    eligible: &HashSet<&str>,
    funcs: &HashMap<&'a str, &'a MirFunc>,
) -> HashMap<(&'a str, usize), CType> {
    let mut active: HashMap<(&'a str, usize), CType> = HashMap::new();
    for f in &mir.funcs {
        if !eligible.contains(f.name.as_str()) || f.extern_c.is_some() {
            continue;
        }
        for p in &f.params {
            if let Some(elem) = exclusive_element(p) {
                active.insert((f.name.as_str(), p.local), elem);
            }
        }
    }
    loop {
        let mut drop_keys = Vec::new();
        for &(fname, local) in active.keys() {
            let f = funcs[fname];
            let p = f.params.iter().find(|p| p.local == local).expect("param");
            if !exclusive_stmts_ok(&f.body, local, p.access, exclusive_view(p), funcs, &active) {
                drop_keys.push((fname, local));
            }
        }
        if drop_keys.is_empty() {
            return active;
        }
        for k in drop_keys {
            active.remove(&k);
        }
    }
}

fn is_nullable_option(ty: &CType) -> bool {
    matches!(ty, CType::Option(inner) if matches!(**inner, CType::ArenaRef(_)))
}

impl CEmitCtx<'_> {
    fn borrows_struct(&self, f: &MirFunc, id: usize) -> bool {
        self.borrowed_structs.contains(f.name.as_str())
            && f.locals[id].is_param
            && matches!(f.locals[id].ty, Type::Struct(_))
    }

    fn exclusive_param(&self, f: &MirFunc, id: usize) -> Option<CType> {
        self.exclusive_params.get(&(f.name.as_str(), id)).cloned()
    }

    pub(super) fn is_mut_ptr_local(&self, f: &MirFunc, id: usize) -> bool {
        is_mut_param_local(f, id) && !self.exclusive_params.contains_key(&(f.name.as_str(), id))
    }

    fn local_value(&self, f: &MirFunc, id: usize) -> String {
        if self.is_mut_ptr_local(f, id) || self.borrows_struct(f, id) {
            format!("(*mg_l_{id})")
        } else {
            format!("mg_l_{id}")
        }
    }

    fn file_sym(&self, f: &MirFunc) -> &str {
        self.func_file.get(f.name.as_str()).map(String::as_str).unwrap_or("\"<unknown>\"")
    }

    fn view(&self, elem: &CType, value: &str) -> String {
        if self.growing.contains(elem) { format!("(*({value}).shared)") } else { value.to_string() }
    }

    fn exclusive_args(&self, elem: &CType, is_view: bool, value: &str) -> String {
        if !is_view && self.growing.contains(elem) {
            format!("(({value}).shared ? ({value}).shared->data : NULL), (({value}).shared ? ({value}).shared->len : 0)")
        } else {
            format!("({value}).data, ({value}).len")
        }
    }

    fn slice(&self, elem: &CType, data: &str, len: &str, arena: bool) -> String {
        self.slice_at(elem, data, len, arena, "\"<runtime>\"", "INT64_C(0)")
    }

    fn slice_at(&self, elem: &CType, data: &str, len: &str, arena: bool, file: &str, line: &str) -> String {
        let m = elem.mangle();
        if self.growing.contains(elem) {
            format!("mg_list_{m}_new({data}, {len}, {arena}, {file}, {line})")
        } else if self.heap_slices.contains(elem) {
            format!("(mg_slice_{m}){{ {data}, {len}, NULL }}")
        } else {
            format!("(mg_slice_{m}){{ {data}, {len} }}")
        }
    }

    fn needs_rc(&self, ty: &CType) -> bool {
        rc::ty_needs_rc(ty, &self.managed_structs, &self.managed_enums, &self.heap_slices)
    }

    fn retain(&self, ty: &CType, expr: &str) -> String {
        if self.needs_rc(ty) {
            format!("mg_retain_{}({expr})", ty.mangle())
        } else {
            expr.to_string()
        }
    }

    fn release_stmt(&self, ty: &CType, expr: &str) -> String {
        if self.needs_rc(ty) {
            format!("mg_release_{}({expr}); ", ty.mangle())
        } else {
            String::new()
        }
    }

    fn drop_attr(&self, ty: &CType) -> String {
        if self.needs_rc(ty) {
            format!(" __attribute__((cleanup(mg_drop_{})))", ty.mangle())
        } else {
            String::new()
        }
    }
}

fn is_mut_param_local(f: &MirFunc, id: usize) -> bool {
    f.locals.get(id).is_some_and(|l| l.is_mut_param)
}

fn place_mir_type(place: &MirPlace, f: &MirFunc, structs: &HashMap<&str, &MirStruct>) -> Type {
    match place {
        MirPlace::Local(id) => f.locals[*id].ty.clone(),
        MirPlace::Field(base, fidx, _) => {
            let base_ty = place_mir_type(base, f, structs);
            let struct_ty = match &base_ty {
                Type::ArenaRef(inner) => inner.as_ref(),
                ty => ty,
            };
            if let Type::Struct(sname) = struct_ty {
                if let Some(sd) = structs.get(sname.as_str()) {
                    return sd.fields[*fidx].1.clone();
                }
            }
            Type::Unknown
        }
        MirPlace::Index(_, _, elem_ty, _) => elem_ty.clone(),
    }
}

fn emit_place_lval(place: &MirPlace, f: &MirFunc, ctx: &CEmitCtx, next_id: &mut usize) -> String {
    match place {
        MirPlace::Local(id) => ctx.local_value(f, *id),
        MirPlace::Field(base, _, fname) => match base.as_ref() {
            _ if matches!(place_mir_type(base, f, &ctx.structs), Type::ArenaRef(_)) => {
                format!("({})->mg_f_{fname}", emit_place_lval(base, f, ctx, next_id))
            }
            MirPlace::Local(id) if ctx.is_mut_ptr_local(f, *id) || ctx.borrows_struct(f, *id) => {
                format!("mg_l_{id}->mg_f_{fname}")
            }
            _ => format!("({}).mg_f_{fname}", emit_place_lval(base, f, ctx, next_id)),
        },
        MirPlace::Index(base, idx, elem_ty, check) => {
            let b = emit_place_lval(base, f, ctx, next_id);
            let (is, _) = emit_expr(idx, f, ctx, next_id);
            let m = CType::from_mir(elem_ty).mangle();
            let file = ctx.file_sym(f);
            let line = idx.line;
            let base_ty = place_mir_type(base, f, &ctx.structs);
            if let Type::Array(_, n) = base_ty {
                let offset = checked_index(&is, &n.to_string(), file, line, *check);
                return format!("({b}).data[{offset}]");
            }
            let helper = if matches!(base_ty, Type::Table(_)) {
                "mg_table_elem_ptr"
            } else {
                "mg_slice_elem_ptr"
            };
            format!("(*{helper}_{m}({b}, (int64_t)({is}), {file}, INT64_C({line})))")
        }
    }
}

fn emit_place_addr(place: &MirPlace, f: &MirFunc, ctx: &CEmitCtx, next_id: &mut usize) -> String {
    match place {
        MirPlace::Local(id) if ctx.is_mut_ptr_local(f, *id) => format!("mg_l_{id}"),
        _ => format!("&({})", emit_place_lval(place, f, ctx, next_id)),
    }
}

fn checked_index(index: &str, len: &str, file: &str, line: usize, check: Check) -> String {
    if check == Check::Proven {
        format!("({index})")
    } else {
        format!("mg_checked_index((int64_t)({index}), ({len}), {file}, INT64_C({line}))")
    }
}

fn as_place(expr: &MirExpr) -> Option<MirPlace> {
    match &expr.kind {
        MirExprKind::Local(id) => Some(MirPlace::Local(*id)),
        MirExprKind::FieldGet { base, field_idx, field_name } => {
            Some(MirPlace::Field(Box::new(as_place(base)?), *field_idx, field_name.clone()))
        }
        MirExprKind::SliceGet { slice, idx, check } => {
            let mut idx = idx.clone();
            idx.line = expr.line;
            Some(MirPlace::Index(Box::new(as_place(slice)?), idx, expr.ty.clone(), *check))
        }
        _ => None,
    }
}

fn fmt_c_cstr(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    out.push('"');
    for &b in s.as_bytes() {
        match b {
            b'\\' => out.push_str("\\\\"),
            b'"' => out.push_str("\\\""),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            0x20..=0x7e => out.push(b as char),
            _ => {
                let _ = write!(out, "\\{:03o}", b);
            }
        }
    }
    out.push('"');
    out
}

fn fmt_c_str_lit(s: &str) -> String {
    format!("((mg_str){{ UINT64_C({}), .u.h = {{ {}, NULL }} }})", s.len(), fmt_c_cstr(s))
}

fn emit_borrowed(
    e: &MirExpr,
    f: &MirFunc,
    ctx: &CEmitCtx,
    init: &mut String,
    next_id: &mut usize,
    force_stage: bool,
) -> (String, CType) {
    if let MirExprKind::ConstStr(s) = &e.kind {
        return (fmt_c_str_lit(s), CType::Str);
    }
    let cty = CType::from_mir(&e.ty);
    if !ctx.needs_rc(&cty) {
        let (val, ty) = emit_expr(e, f, ctx, next_id);
        if force_stage {
            let id = *next_id;
            *next_id += 1;
            let _ = write!(init, "{} mg_t_{id} = ({val}); ", ty.c_decl());
            return (format!("mg_t_{id}"), ty);
        }
        return (val, ty);
    }
    if !force_stage && rc::is_pure_place(e) {
        return (rc::emit_pure_place_lval(e, f, ctx), cty);
    }
    let (val, ty) = emit_expr(e, f, ctx, next_id);
    let id = *next_id;
    *next_id += 1;
    let _ = write!(init, "{} mg_t_{id}{} = ({val}); ", ty.c_decl(), ctx.drop_attr(&ty));
    (format!("mg_t_{id}"), ty)
}

fn emit_to_str_expr(expr: &MirExpr, f: &MirFunc, ctx: &CEmitCtx, next_id: &mut usize) -> String {
    let cty = CType::from_mir(&expr.ty);
    match cty {
        CType::Str => emit_expr(expr, f, ctx, next_id).0,
        CType::I8 | CType::I16 | CType::I32 | CType::I64 => {
            let (expr_s, _) = emit_expr(expr, f, ctx, next_id);
            format!("mg_i64_to_str((int64_t)({expr_s}))")
        }
        CType::U8 | CType::U16 | CType::U32 | CType::U64 => {
            let (expr_s, _) = emit_expr(expr, f, ctx, next_id);
            format!("mg_u64_to_str((uint64_t)({expr_s}))")
        }
        CType::F32 | CType::F64 => {
            let (expr_s, _) = emit_expr(expr, f, ctx, next_id);
            format!("mg_float_to_str((double)({expr_s}), {})", cty == CType::F32)
        }
        CType::Bool => {
            let (expr_s, _) = emit_expr(expr, f, ctx, next_id);
            format!("(({expr_s}) ? {} : {})", fmt_c_str_lit("true"), fmt_c_str_lit("false"))
        }
        CType::StrBuf => {
            let mut init = String::new();
            let (sb, _) = emit_borrowed(expr, f, ctx, &mut init, next_id, false);
            sequence(init, format!("mg_strbuf_to_str({sb})"))
        }
        _ => {
            let id = *next_id;
            *next_id += 1;
            let buf = format!("mg_text_{id}");
            let mut init = format!("mg_strbuf {buf} __attribute__((cleanup(mg_strbuf_drop_inline))) = {{0}}; ");
            let (val, ty) = emit_borrowed(expr, f, ctx, &mut init, next_id, false);
            init.push_str(&display::append(ctx, &ty, &val, &buf));
            sequence(init, format!("mg_strbuf_take_str(&{buf})"))
        }
    }
}

fn sequence(init: String, value: String) -> String {
    if init.is_empty() { value } else { format!("__extension__ ({{ {init}{value}; }})") }
}

fn emit_command(
    op: CommandOp,
    name: &str,
    args: &[MirExpr],
    f: &MirFunc,
    ctx: &CEmitCtx,
    next_id: &mut usize,
) -> (String, CType) {
    ctx.commands.borrow_mut().insert(op);
    if op == CommandOp::Exit {
        let (status, _) = emit_expr(&args[0], f, ctx, next_id);
        return (format!("(mg_flush_stdout_checked(), exit((int)({status})))"), CType::Void);
    }
    let id = *next_id;
    *next_id += 1;
    let ty = CType::from_mir(&op.result());
    let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
    if op == CommandOp::Args {
        let empty = ctx.slice(&CType::Str, "NULL", "0", false);
        let _ = write!(init, "if (mg_argc == 0) {{ mg_reply_{id}.is_ok = true; mg_reply_{id}.val = {empty}; }} else {{ ");
        if ctx.growing.contains(&CType::Str) {
            let _ = write!(
                init,
                "mg_str *mg_items_{id} = (mg_str *)calloc((size_t)mg_argc, sizeof(mg_str)); if (__builtin_expect(!mg_items_{id}, 0)) mg_panic(\"out of memory\"); const char *mg_err_{id} = mg_cli_args_fill(mg_items_{id}); if (mg_err_{id}) {{ free(mg_items_{id}); mg_reply_{id}.is_ok = false; mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); }} else {{ mg_reply_{id}.is_ok = true; mg_reply_{id}.val = mg_list_str_new(mg_items_{id}, mg_argc, false, \"<runtime>\", INT64_C(0)); }} "
            );
        } else {
            let _ = write!(
                init,
                "mg_slhdr_str *mg_hdr_{id} = mg_slhdr_str_alloc(mg_argc); const char *mg_err_{id} = mg_cli_args_fill(mg_hdr_{id}->data); if (mg_err_{id}) {{ mg_slhdr_str_free(mg_hdr_{id}); mg_reply_{id}.is_ok = false; mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); }} else {{ mg_reply_{id}.is_ok = true; mg_reply_{id}.val = (mg_slice_str){{ mg_hdr_{id}->data, mg_argc, mg_hdr_{id} }}; }} "
            );
        }
        init.push_str("} ");
        return (sequence(init, format!("mg_reply_{id}")), ty);
    }
    if op == CommandOp::StdinReadLine {
        let _ = write!(
            init,
            "mg_str mg_line_{id} = mg_str_from_static(\"\", 0); bool mg_has_{id} = false; const char *mg_err_{id} = mg_cli_stdin_read_line(&mg_line_{id}, &mg_has_{id}); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) {{ mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); }} else {{ mg_reply_{id}.val.is_some = mg_has_{id}; mg_reply_{id}.val.val = mg_line_{id}; }} "
        );
        return (sequence(init, format!("mg_reply_{id}")), ty);
    }
    let mut call = format!("mg_cli_{name}(");
    for arg in args {
        let (s, _) = emit_borrowed(arg, f, ctx, &mut init, next_id, true);
        let _ = write!(call, "{s}, ");
    }
    let _ = write!(call, "&mg_reply_{id}.val)");
    let _ = write!(
        init,
        "const char *mg_err_{id} = {call}; mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); "
    );
    (sequence(init, format!("mg_reply_{id}")), ty)
}

fn emit_str_concat_pair(
    lhs: &MirExpr,
    rhs: &MirExpr,
    f: &MirFunc,
    ctx: &CEmitCtx,
    next_id: &mut usize,
) -> String {
    let take_lhs = !rc::is_pure_place(lhs) && !matches!(lhs.kind, MirExprKind::ConstStr(_));
    if take_lhs {
        let id = *next_id;
        *next_id += 1;
        let (ls, _) = emit_expr(lhs, f, ctx, next_id);
        let mut init = format!("mg_str mg_cl_{id} __attribute__((cleanup(mg_drop_str))) = ({ls}); ");
        let (rs, _) = emit_borrowed(rhs, f, ctx, &mut init, next_id, false);
        let _ = write!(init, "mg_str mg_cr_{id} = mg_cl_{id}; mg_cl_{id} = {}; ", CType::Str.zero_expr());
        return sequence(init, format!("mg_str_concat_take_lhs(mg_cr_{id}, {rs})"));
    }
    let mut init = String::new();
    let stage_lhs = crate::mir_opt::may_mutate_local(rhs);
    let (ls, _) = emit_borrowed(lhs, f, ctx, &mut init, next_id, stage_lhs);
    let (rs, _) = emit_borrowed(rhs, f, ctx, &mut init, next_id, false);
    sequence(init, format!("mg_str_concat({ls}, {rs})"))
}

fn emit_expr(e: &MirExpr, f: &MirFunc, ctx: &CEmitCtx, next_id: &mut usize) -> (String, CType) {
    let (s, ty) = emit_raw_expr(e, f, ctx, next_id);
    if e.is_void_call() {
        (format!("((void)({s}), UINT8_C(0))"), ty)
    } else {
        (s, ty)
    }
}

fn slice_args(e: &MirExpr) -> Option<(&MirExpr, &MirExpr, &MirExpr)> {
    if let MirExprKind::Intrinsic { name, args } = &e.kind
        && name == "str_slice"
        && args.len() == 3
    {
        return Some((&args[0], &args[1], &args[2]));
    }
    None
}

fn emit_raw_expr(
    e: &MirExpr,
    f: &MirFunc,
    ctx: &CEmitCtx,
    next_id: &mut usize,
) -> (String, CType) {
    match &e.kind {
        MirExprKind::ConstInt(n) => {
            let cty = CType::from_mir(&e.ty);
            (fmt_typed_int(*n, &cty), cty)
        }
        MirExprKind::ConstFloat(x) => {
            let cty = CType::from_mir(&e.ty);
            (fmt_c_float(*x, cty == CType::F32), cty)
        }
        MirExprKind::ConstBool(b) => (if *b { "true".into() } else { "false".into() }, CType::Bool),
        MirExprKind::Zero => {
            let cty = CType::from_mir(&e.ty);
            (cty.zero_expr(), cty)
        }
        MirExprKind::ConstStr(s) => (fmt_c_str_lit(s), CType::Str),
        MirExprKind::Interp(parts) => {
            let id = *next_id;
            *next_id += 1;
            let buf = format!("mg_text_{id}");
            let mut init = format!("mg_strbuf {buf} __attribute__((cleanup(mg_strbuf_drop_inline))) = {{0}}; ");
            for part in parts {
                let mut part_init = String::new();
                let (value, ty) = emit_borrowed(part, f, ctx, &mut part_init, next_id, false);
                let disp = display::append(ctx, &ty, &value, &buf);
                if part_init.is_empty() {
                    init.push_str(&disp);
                } else {
                    let _ = write!(init, "{{ {part_init}{disp}}} ");
                }
            }
            (sequence(init, format!("mg_strbuf_take_str(&{buf})")), CType::Str)
        }
        MirExprKind::ListLit(items) => {
            if let Type::Array(..) = e.ty {
                let ty = CType::from_mir(&e.ty);
                let mut init = String::new();
                let vals: Vec<_> = items.iter().map(|item| emit_borrowed(item, f, ctx, &mut init, next_id, true).0).collect();
                return (sequence(init, format!("({}){{ .data = {{ {} }} }}", ty.c_decl(), vals.join(", "))), ty);
            }
            let Type::List(ref elem_ty) = e.ty else {
                return ("(mg_slice_i64){ 0 }".into(), CType::Slice(Box::new(CType::I64)));
            };
            let ecty = CType::from_mir(elem_ty);
            let decl = ecty.c_decl();
            let m = ecty.mangle();
            let n = items.len();
            if n == 0 {
                return (ctx.slice(&ecty, "NULL", "0", false), CType::Slice(Box::new(ecty)));
            }
            let id = *next_id;
            *next_id += 1;
            let any_try = items.iter().any(rc::expr_has_try);
            let mut body = String::from("__extension__ ({ ");
            let elem_vals: Vec<String> = if any_try {
                let mut vars = Vec::with_capacity(n);
                for (i, it) in items.iter().enumerate() {
                    let (is, _) = emit_expr(it, f, ctx, next_id);
                    let v = format!("mg_li_{id}_{i}");
                    let _ = write!(body, "{decl} {v}{} = ({is}); ", ctx.drop_attr(&ecty));
                    vars.push(v);
                }
                vars
            } else {
                Vec::new()
            };
            if ctx.growing.contains(&ecty) {
                let _ = write!(
                    body,
                    "{decl} *_d_{id} = ({decl} *)malloc((size_t){n} * sizeof({decl})); if (__builtin_expect(!_d_{id}, 0)) mg_panic(\"out of memory\"); "
                );
                if any_try {
                    for (i, v) in elem_vals.iter().enumerate() {
                        let _ = write!(body, "_d_{id}[{i}] = {v}; ");
                        if ctx.needs_rc(&ecty) {
                            let _ = write!(body, "{v} = {}; ", ecty.zero_expr());
                        }
                    }
                } else {
                    for (i, it) in items.iter().enumerate() {
                        let (is, _) = emit_expr(it, f, ctx, next_id);
                        let _ = write!(body, "_d_{id}[{i}] = ({is}); ");
                    }
                }
                let _ = write!(body, "mg_list_{m}_new(_d_{id}, INT64_C({n}), false, \"<runtime>\", INT64_C(0)); }})");
            } else {
                if let Some(local) = ctx.moves.borrow().reserved_lists.get(&(e as *const MirExpr)) {
                    let _ = write!(body, "mg_slhdr_{m} *_h_{id} = mg_reserved_{local}; if (!_h_{id}) _h_{id} = mg_slhdr_{m}_alloc(INT64_C({n})); ");
                } else {
                    let _ = write!(body, "mg_slhdr_{m} *_h_{id} = mg_slhdr_{m}_alloc(INT64_C({n})); ");
                }
                if any_try {
                    for (i, v) in elem_vals.iter().enumerate() {
                        let _ = write!(body, "_h_{id}->data[{i}] = {v}; ");
                        if ctx.needs_rc(&ecty) {
                            let _ = write!(body, "{v} = {}; ", ecty.zero_expr());
                        }
                    }
                } else {
                    for (i, it) in items.iter().enumerate() {
                        let (is, _) = emit_expr(it, f, ctx, next_id);
                        let _ = write!(body, "_h_{id}->data[{i}] = ({is}); ");
                    }
                }
                let _ = write!(body, "(mg_slice_{m}){{ _h_{id}->data, INT64_C({n}), _h_{id} }}; }})");
            }
            (body, CType::Slice(Box::new(ecty)))
        }
        MirExprKind::MapLit(entries) => {
            let mcty = CType::from_mir(&e.ty);
            let CType::Map(ref k, ref v) = mcty else {
                return ("NULL".into(), mcty);
            };
            let km = k.mangle();
            let vm = v.mangle();
            let id = *next_id;
            *next_id += 1;
            let mut body = format!(
                "__extension__ ({{ mg_map_{km}_{vm} *_m_{id} __attribute__((cleanup(mg_drop_map_{km}_{vm}))) = mg_map_new_{km}_{vm}(); "
            );
            for (ke, ve) in entries {
                let mut einit = String::new();
                let stage_k = crate::mir_opt::may_mutate_local(ve);
                let (ks, _) = emit_borrowed(ke, f, ctx, &mut einit, next_id, stage_k);
                let (vs, _) = emit_borrowed(ve, f, ctx, &mut einit, next_id, false);
                if einit.is_empty() {
                    let _ = write!(body, "mg_map_set_{km}_{vm}(_m_{id}, {ks}, {vs}); ");
                } else {
                    let _ = write!(body, "{{ {einit}mg_map_set_{km}_{vm}(_m_{id}, {ks}, {vs}); }} ");
                }
            }
            let _ = write!(body, "mg_map_{km}_{vm} *_res_{id} = _m_{id}; _m_{id} = NULL; _res_{id}; }})");
            (body, mcty)
        }
        MirExprKind::Local(id) => {
            let cty = CType::from_mir(&f.locals[*id].ty);
            let lval = ctx.local_value(f, *id);
            if let Some(&needs_reset) = ctx.moves.borrow().reads.get(&(e as *const MirExpr)) {
                if !needs_reset {
                    return (lval, cty);
                }
                let temp = *next_id;
                *next_id += 1;
                let value = format!("mg_move_{temp}");
                let init = format!("{} {value} = {lval}; {lval} = {}; ", cty.c_decl(), cty.zero_expr());
                return (sequence(init, value), cty);
            }
            (ctx.retain(&cty, &lval), cty)
        }
        MirExprKind::FieldGet { base, field_name, .. } => {
            let out_ty = CType::from_mir(&e.ty);
            if rc::is_pure_place(e) {
                let access = rc::emit_pure_place_lval(e, f, ctx);
                return (ctx.retain(&out_ty, &access), out_ty);
            }
            let mut init = String::new();
            let (bs, _) = emit_borrowed(base, f, ctx, &mut init, next_id, false);
            let access = if matches!(base.ty, Type::ArenaRef(_)) { "->" } else { "." };
            let val = ctx.retain(&out_ty, &format!("({bs}){access}mg_f_{field_name}"));
            (sequence(init, val), out_ty)
        }
        MirExprKind::SliceAlloc { len, init: init_expr, elem_ty } => {
            let mut init = String::new();
            let stage_len = crate::mir_opt::may_mutate_local(init_expr);
            let (ls, _) = emit_borrowed(len, f, ctx, &mut init, next_id, stage_len);
            let (is, _) = emit_borrowed(init_expr, f, ctx, &mut init, next_id, false);
            let ecty = CType::from_mir(elem_ty);
            let m = ecty.mangle();
            let file = ctx.file_sym(f);
            let line = e.line;
            (sequence(init, format!("mg_arena_slice_{m}((int64_t)({ls}), {is}, {file}, INT64_C({line}))")), CType::Slice(Box::new(ecty)))
        }
        MirExprKind::SliceLen { slice } => {
            let mut init = String::new();
            let (ss, sty) = emit_borrowed(slice, f, ctx, &mut init, next_id, false);
            let len_expr = match sty {
                CType::Str => format!("mg_str_len({ss})"),
                CType::Map(_, _) | CType::Set(_) => format!("(int64_t)(({ss})->len)"),
                CType::StrBuf | CType::Table(_) => format!("(({ss})->len)"),
                CType::Slice(elem) => format!("({}).len", ctx.view(&elem, &ss)),
                _ => format!("({ss}).len"),
            };
            (sequence(init, len_expr), CType::I64)
        }
        MirExprKind::SliceGet { slice, idx, check } => {
            let ecty = CType::from_mir(&e.ty);
            let m = ecty.mangle();
            let mut init = String::new();
            if let Some(access) = ctx.loop_access.borrow().as_ref().filter(|access| access.matches(slice, idx)) {
                let i = ctx.local_value(f, access.index);
                return (format!("{}[{i}]", access.data), ecty);
            }
            let idx_mutates = crate::mir_opt::may_mutate_local(idx);
            let stage_slice = idx_mutates
                || (ctx.growing.contains(&ecty) && !ctx.single_threaded_release)
                || (slice.ty.is_view() && !rc::is_pure_place(slice));
            let (ss, sty) = emit_borrowed(slice, f, ctx, &mut init, next_id, stage_slice);
            let (is, _) = emit_expr(idx, f, ctx, next_id);
            let file = ctx.file_sym(f);
            let line = e.line;
            let access = if let CType::Array(_, n) = sty {
                let offset = checked_index(&is, &n.to_string(), file, line, *check);
                format!("({ss}).data[{offset}]")
            } else if sty == CType::View {
                let offset = checked_index(&is, &format!("({ss}).len"), file, line, *check);
                format!("({ss}).data[{offset}]")
            } else if matches!(sty, CType::Table(_)) {
                format!("mg_table_get_{m}({ss}, (int64_t)({is}), {file}, INT64_C({line}))")
            } else if *check == Check::Proven && !idx_mutates {
                ctx.retain(&ecty, &format!("({}).data[({is})]", ctx.view(&ecty, &ss)))
            } else {
                format!("mg_slice_get_{m}({ss}, (int64_t)({is}), {file}, INT64_C({line}))")
            };
            (sequence(init, access), ecty)
        }
        MirExprKind::PoolNew { cap, elem_ty } => {
            let (cs, _) = emit_expr(cap, f, ctx, next_id);
            let ecty = CType::from_mir(elem_ty);
            let m = ecty.mangle();
            let file = ctx.file_sym(f);
            let line = e.line;
            (format!("mg_pool_new_{m}((int64_t)({cs}), {file}, INT64_C({line}))"), CType::Pool(Box::new(ecty)))
        }
        MirExprKind::PoolInsert { pool, val } => {
            let mut init = String::new();
            let stage_p = crate::mir_opt::may_mutate_local(val);
            let (ps, pty) = emit_borrowed(pool, f, ctx, &mut init, next_id, stage_p);
            let (vs, _) = emit_borrowed(val, f, ctx, &mut init, next_id, false);
            let CType::Pool(ecty) = pty else { panic!("expected pool type") };
            let m = ecty.mangle();
            (sequence(init, format!("mg_pool_insert_{m}({ps}, {vs})")), CType::Option(Box::new(CType::Id)))
        }
        MirExprKind::PoolGet { pool, id } => {
            let mut init = String::new();
            let stage_p = crate::mir_opt::may_mutate_local(id);
            let (ps, pty) = emit_borrowed(pool, f, ctx, &mut init, next_id, stage_p);
            let (is, _) = emit_expr(id, f, ctx, next_id);
            let CType::Pool(ecty) = pty else { panic!("expected pool type") };
            let m = ecty.mangle();
            (sequence(init, format!("mg_pool_get_{m}({ps}, {is})")), CType::Option(ecty))
        }
        MirExprKind::PoolSet { pool, id, val } => {
            let mut init = String::new();
            let stage_p = crate::mir_opt::may_mutate_local(id) || crate::mir_opt::may_mutate_local(val);
            let stage_i = crate::mir_opt::may_mutate_local(val);
            let (ps, pty) = emit_borrowed(pool, f, ctx, &mut init, next_id, stage_p);
            let (is, _) = emit_borrowed(id, f, ctx, &mut init, next_id, stage_i);
            let (vs, _) = emit_borrowed(val, f, ctx, &mut init, next_id, false);
            let CType::Pool(ecty) = pty else { panic!("expected pool type") };
            let m = ecty.mangle();
            (sequence(init, format!("mg_pool_set_{m}({ps}, {is}, {vs})")), CType::Bool)
        }
        MirExprKind::If { cond, then_expr, else_expr } => {
            let (cs, _) = emit_expr(cond, f, ctx, next_id);
            let (ts, _) = emit_expr(then_expr, f, ctx, next_id);
            let (es, _) = emit_expr(else_expr, f, ctx, next_id);
            let ty = CType::from_mir(&e.ty);
            if ty == CType::Void {
                (format!("__extension__ ({{ if ((bool)({cs})) {{ (void)({ts}); }} else {{ (void)({es}); }} UINT8_C(0); }})"), CType::Void)
            } else {
                let id = *next_id;
                *next_id += 1;
                let decl = ty.c_decl();
                (format!("__extension__ ({{ {decl} mg_if_v_{id}; if ((bool)({cs})) {{ mg_if_v_{id} = ({ts}); }} else {{ mg_if_v_{id} = ({es}); }} mg_if_v_{id}; }})"), ty)
            }
        }
        MirExprKind::PoolRemove { pool, id } => {
            let mut init = String::new();
            let stage_p = crate::mir_opt::may_mutate_local(id);
            let (ps, pty) = emit_borrowed(pool, f, ctx, &mut init, next_id, stage_p);
            let (is, _) = emit_expr(id, f, ctx, next_id);
            let CType::Pool(ecty) = pty else { panic!("expected pool type") };
            let m = ecty.mangle();
            (sequence(init, format!("mg_pool_remove_{m}({ps}, {is})")), CType::Option(ecty))
        }
        MirExprKind::PoolLen { pool } => {
            let mut init = String::new();
            let (ps, _) = emit_borrowed(pool, f, ctx, &mut init, next_id, false);
            (sequence(init, format!("(int64_t)(({ps})->len)")), CType::I64)
        }
        MirExprKind::PoolCap { pool } => {
            let mut init = String::new();
            let (ps, _) = emit_borrowed(pool, f, ctx, &mut init, next_id, false);
            (sequence(init, format!("(int64_t)(({ps})->cap)")), CType::I64)
        }
        MirExprKind::IdIndex { id } => {
            let (is, _) = emit_expr(id, f, ctx, next_id);
            (format!("(int64_t)((uint32_t)(({is}) & UINT64_C(0xFFFFFFFF)))"), CType::I64)
        }
        MirExprKind::IdGen { id } => {
            let (is, _) = emit_expr(id, f, ctx, next_id);
            (format!("(int64_t)((uint32_t)(({is}) >> 32))"), CType::I64)
        }
        MirExprKind::ConstructEnum { variant_idx, fields, .. } => {
            let Type::Enum(ename) = &e.ty else {
                return (format!("UINT32_C({variant_idx})"), CType::from_mir(&e.ty));
            };
            let ed = ctx.enums[ename.as_str()];
            if !ed.has_payload() {
                return (format!("UINT32_C({variant_idx})"), CType::Enum(ename.clone()));
            }
            if fields.is_empty() {
                return (
                    format!("(mg_e_{ename}){{ .tag = UINT32_C({variant_idx}) }}"),
                    CType::Enum(ename.clone()),
                );
            }
            let stage = fields.iter().any(rc::expr_has_try)
                || (fields.len() > 1 && fields.iter().skip(1).any(crate::mir_opt::may_mutate_local));
            if stage {
                let id = *next_id;
                *next_id += 1;
                let mut init = String::new();
                let mut vars = Vec::with_capacity(fields.len());
                let variant_types = &ed.variants[*variant_idx].1;
                for (i, (ft, fe)) in variant_types.iter().zip(fields).enumerate() {
                    let fcty = CType::from_mir(ft);
                    let (vs, _) = emit_expr(fe, f, ctx, next_id);
                    let v = format!("mg_ef_{id}_{i}");
                    let _ = write!(init, "{} {v}{} = ({vs}); ", fcty.c_decl(), ctx.drop_attr(&fcty));
                    vars.push((fcty, v));
                }
                let _ = write!(init, "mg_e_{ename} mg_ce_{id} = {{ .tag = UINT32_C({variant_idx}), .u.v{variant_idx} = {{ ");
                for (i, (_, v)) in vars.iter().enumerate() {
                    if i > 0 {
                        init.push_str(", ");
                    }
                    let _ = write!(init, ".f{i} = {v}");
                }
                init.push_str(" } }; ");
                for (fcty, v) in &vars {
                    if ctx.needs_rc(fcty) {
                        let _ = write!(init, "{v} = {}; ", fcty.zero_expr());
                    }
                }
                return (sequence(init, format!("mg_ce_{id}")), CType::Enum(ename.clone()));
            }
            let mut parts = Vec::with_capacity(fields.len());
            for (i, fe) in fields.iter().enumerate() {
                let (vs, _) = emit_expr(fe, f, ctx, next_id);
                parts.push(format!(".f{i} = {vs}"));
            }
            (
                format!(
                    "(mg_e_{ename}){{ .tag = UINT32_C({variant_idx}), .u.v{variant_idx} = {{ {} }} }}",
                    parts.join(", ")
                ),
                CType::Enum(ename.clone()),
            )
        }
        MirExprKind::ConstructWrapper { kind, payload } => {
            let ty = CType::from_mir(&e.ty);
            let decl = ty.c_decl();
            let Some(payload) = payload else {
                if *kind == WrapperKind::Ok {
                    return (format!("({decl}){{ .is_ok = true, .val = UINT8_C(0) }}"), ty);
                }
                return (ty.zero_expr(), ty);
            };
            let (value, _) = emit_expr(payload, f, ctx, next_id);
            let init = match kind {
                WrapperKind::Some if is_nullable_option(&ty) => return (format!("({value})"), ty),
                WrapperKind::Some => format!("true, {value}"),
                WrapperKind::Ok => format!(".is_ok = true, .val = {value}"),
                WrapperKind::Err => format!(".is_ok = false, .err = {value}"),
                WrapperKind::None => unreachable!(),
            };
            (format!("({decl}){{ {init} }}"), ty)
        }
        MirExprKind::Try { expr: inner, check, .. } => {
            let (value, ty) = emit_expr(inner, f, ctx, next_id);
            let payload = CType::from_mir(&e.ty);
            let id = *next_id;
            *next_id += 1;
            let decl = ty.c_decl();
            let niche = is_nullable_option(&ty);
            if *check == Check::Proven {
                let extract = if niche { format!("_mg_t_{id}") } else { format!("_mg_t_{id}.val") };
                return (sequence(format!("{decl} _mg_t_{id} = ({value}); "), extract), payload);
            }
            let ret = CType::from_mir(&f.ret);
            let (tag, failure) = match &ty {
                CType::Option(_) if niche => ("", ret.zero_expr()),
                CType::Option(_) => ("is_some", ret.zero_expr()),
                CType::Result(..) => ("is_ok", format!("({}){{ .is_ok = false, .err = _mg_t_{id}.err }}", ret.c_decl())),
                _ => unreachable!(),
            };
            let cond = if niche { format!("_mg_t_{id}") } else { format!("_mg_t_{id}.{tag}") };
            let extract = if niche { format!("_mg_t_{id}") } else { format!("_mg_t_{id}.val") };
            let init = format!("{decl} _mg_t_{id} = ({value}); if (!{cond}) {{ return {failure}; }} ");
            (sequence(init, extract), payload)
        }
        MirExprKind::DeepClone(inner) => {
            let mut init = String::new();
            let (iv, it) = emit_borrowed(inner, f, ctx, &mut init, next_id, false);
            let m = it.mangle();
            (sequence(init, format!("mg_deep_clone_{m}({iv})")), it)
        }
        MirExprKind::UnaryOp { op, expr } => {
            let (is, ity) = emit_expr(expr, f, ctx, next_id);
            match op {
                UnOp::Neg => {
                    if ity.is_float() {
                        (format!("(-({is}))"), ity)
                    } else {
                        let sfx = ity.suffix();
                        let file = ctx.file_sym(f);
                        let line = e.line;
                        (format!("mg_neg{sfx}_chk({is}, {file}, INT64_C({line}))"), ity)
                    }
                }
                UnOp::Not => (format!("(!({is}))"), CType::Bool),
            }
        }
        MirExprKind::Cast { expr, to } => {
            let target = CType::from_mir(to);
            let (a, _) = emit_expr(expr, f, ctx, next_id);
            if expr.ty.is_float() && to.is_int() {
                (format!("mg_float_to_{}({a})", target.mangle()), target)
            } else {
                (format!("(({})({a}))", target.c_decl()), target)
            }
        }
        MirExprKind::BinOp { op, lhs, rhs, check } => {
            let lty_pre = CType::from_mir(&lhs.ty);
            if *op == BinOp::Add && lty_pre == CType::Str {
                return (emit_str_concat_pair(lhs, rhs, f, ctx, next_id), CType::Str);
            }
            if matches!(op, BinOp::Eq | BinOp::Ne) {
                let mut init = String::new();
                let stage_lhs = crate::mir_opt::may_mutate_local(rhs);
                let (ls, lty) = emit_borrowed(lhs, f, ctx, &mut init, next_id, stage_lhs);
                let (rs, _) = emit_borrowed(rhs, f, ctx, &mut init, next_id, false);
                let eq = emit_val_eq_expr(&lty, &ls, &rs);
                let res = if *op == BinOp::Eq { eq } else { format!("(!{eq})") };
                return (sequence(init, res), CType::Bool);
            }
            let (mut ls, lty) = emit_expr(lhs, f, ctx, next_id);
            let (rs, _) = emit_expr(rhs, f, ctx, next_id);
            let snapshot = !matches!(op, BinOp::And | BinOp::Or | BinOp::Implies)
                && crate::mir_opt::may_mutate_local(rhs);
            let init = if snapshot {
                let id = *next_id;
                *next_id += 1;
                let init = format!("{} mg_left_{id} = ({ls}); ", lty.c_decl());
                ls = format!("mg_left_{id}");
                init
            } else {
                String::new()
            };
            let file = ctx.file_sym(f);
            let line = e.line;
            let (expr, ty) = match op {
                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
                    let (name, symbol) = match op {
                        BinOp::Add => ("add", "+"),
                        BinOp::Sub => ("sub", "-"),
                        BinOp::Mul => ("mul", "*"),
                        BinOp::Div => ("div", "/"),
                        BinOp::Mod => ("mod", "%"),
                        _ => unreachable!(),
                    };
                    if *check == Check::FoldedRemainder
                        && let MirExprKind::ConstInt(divisor) = rhs.kind
                    {
                        let shift = ((divisor as u64) + 1).trailing_zeros();
                        let id = *next_id;
                        *next_id += 1;
                        let input = format!("mg_rem_input_{id}");
                        let folded = format!("mg_rem_folded_{id}");
                        let result = format!("mg_rem_result_{id}");
                        let reduce = format!(
                            "int64_t {input} = ({ls}); int64_t {result}; if ({input} >= 0) {{ uint64_t {folded} = ((uint64_t){input} & UINT64_C({divisor})) + ((uint64_t){input} >> {shift}); {result} = (int64_t)({folded} < UINT64_C({divisor}) ? {folded} : {folded} - UINT64_C({divisor})); }} else {{ {result} = {input} % INT64_C({divisor}); }} "
                        );
                        (sequence(reduce, result), lty)
                    } else if lty.is_float() {
                        (format!("(({ls}) {symbol} ({rs}))"), lty)
                    } else if *check == Check::Proven || ctx.loop_access.borrow().as_ref()
                        .is_some_and(|access| access.unchecked_adds.contains(&(e as *const MirExpr)))
                    {
                        (format!("(({})(({ls}) {symbol} ({rs})))", lty.c_decl()), lty)
                    } else {
                        let sfx = lty.suffix();
                        let guard = if *check == Check::NonZero { "nz" } else { "chk" };
                        (format!("mg_{name}{sfx}_{guard}({ls}, {rs}, {file}, INT64_C({line}))"), lty)
                    }
                }
                BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor => {
                    let sfx = lty.suffix();
                    let name = match op {
                        BinOp::BitAnd => "band",
                        BinOp::BitOr => "bor",
                        BinOp::BitXor => "bxor",
                        _ => unreachable!(),
                    };
                    (format!("mg_{name}{sfx}({ls}, {rs})"), lty)
                }
                BinOp::Shl => {
                    let sfx = lty.suffix();
                    (format!("mg_shl{sfx}_chk({ls}, {rs}, {file}, INT64_C({line}))"), lty)
                }
                BinOp::Shr => {
                    let sfx = lty.suffix();
                    (format!("mg_shr{sfx}_chk({ls}, {rs}, {file}, INT64_C({line}))"), lty)
                }
                BinOp::Lt => (format!("(({ls}) < ({rs}))"), CType::Bool),
                BinOp::Le => (format!("(({ls}) <= ({rs}))"), CType::Bool),
                BinOp::Gt => (format!("(({ls}) > ({rs}))"), CType::Bool),
                BinOp::Ge => (format!("(({ls}) >= ({rs}))"), CType::Bool),
                BinOp::And => (format!("(({ls}) && ({rs}))"), CType::Bool),
                BinOp::Or => (format!("(({ls}) || ({rs}))"), CType::Bool),
                BinOp::Implies => (format!("((!({ls})) || ({rs}))"), CType::Bool),
                BinOp::Eq | BinOp::Ne => unreachable!(),
            };
            (sequence(init, expr), ty)
        }
        MirExprKind::Construct { struct_name, fields } => {
            let sd = ctx.structs[struct_name.as_str()];
            if sd.fields.is_empty() {
                return (format!("(mg_s_{struct_name}){{ 0 }}"), CType::Struct(struct_name.clone()));
            }
            let any_try = fields.iter().any(rc::expr_has_try);
            if any_try {
                let id = *next_id;
                *next_id += 1;
                let mut init = String::new();
                let mut vars = Vec::with_capacity(sd.fields.len());
                for (i, ((fname, ft), fe)) in sd.fields.iter().zip(fields).enumerate() {
                    let fcty = CType::from_mir(ft);
                    let (vs, _) = emit_expr(fe, f, ctx, next_id);
                    let v = format!("mg_cf_{id}_{i}");
                    let _ = write!(init, "{} {v}{} = ({vs}); ", fcty.c_decl(), ctx.drop_attr(&fcty));
                    vars.push((fname, fcty, v));
                }
                let _ = write!(init, "mg_s_{struct_name} mg_cs_{id} = {{ ");
                for (i, (fname, _, v)) in vars.iter().enumerate() {
                    if i > 0 {
                        init.push_str(", ");
                    }
                    let _ = write!(init, ".mg_f_{fname} = {v}");
                }
                init.push_str(" }; ");
                for (_, fcty, v) in &vars {
                    if ctx.needs_rc(fcty) {
                        let _ = write!(init, "{v} = {}; ", fcty.zero_expr());
                    }
                }
                return (sequence(init, format!("mg_cs_{id}")), CType::Struct(struct_name.clone()));
            }
            let mut parts = Vec::with_capacity(sd.fields.len());
            for ((fname, _), fe) in sd.fields.iter().zip(fields) {
                let (vs, _) = emit_expr(fe, f, ctx, next_id);
                parts.push(format!(".mg_f_{fname} = {vs}"));
            }
            (
                format!("(mg_s_{struct_name}){{ {} }}", parts.join(", ")),
                CType::Struct(struct_name.clone()),
            )
        }
        MirExprKind::Call { func, args } => {
            let callee = ctx.funcs[func.as_str()];
            let mut arg_strs = Vec::with_capacity(args.len());
            let has_mut = callee.params.iter().any(|p| p.is_mut);
            let stage = has_mut || callee.params.iter().any(|p| ctx.exclusive_param(callee, p.local).is_some()) || crate::mir_opt::stage_call_values(args);
            let mut init = String::new();
            for (p, a) in callee.params.iter().zip(args) {
                if let Some(elem) = ctx.exclusive_param(callee, p.local) {
                    let (value, _) = emit_borrowed(&a.expr, f, ctx, &mut init, next_id, stage);
                    arg_strs.push(ctx.exclusive_args(&elem, exclusive_view(p), &value));
                } else if p.is_mut {
                    let place = a.mut_place.as_ref().expect("mut param must have place");
                    arg_strs.push(emit_place_addr(place, f, ctx, next_id));
                } else if ctx.borrows_struct(callee, p.local) {
                    let addr = if !stage && rc::is_borrowable_place(&a.expr) {
                        let place = as_place(&a.expr).expect("borrowable place");
                        emit_place_addr(&place, f, ctx, next_id)
                    } else {
                        let (value, _) = emit_borrowed(&a.expr, f, ctx, &mut init, next_id, true);
                        format!("&{value}")
                    };
                    arg_strs.push(addr);
                } else {
                    let (value, _) = emit_borrowed(&a.expr, f, ctx, &mut init, next_id, stage);
                    arg_strs.push(value);
                }
            }
            (
                sequence(init, format!("mg_fn_{func}({})", arg_strs.join(", "))),
                CType::from_mir(&callee.ret),
            )
        }
        MirExprKind::Intrinsic { name, args } => match name.as_str() {
            name if name.starts_with("simd_") => simd::emit(e, name, args, f, ctx, next_id),
            "array_len" => {
                let Type::Array(_, n) = args[0].ty else { unreachable!() };
                let (val, _) = emit_expr(&args[0], f, ctx, next_id);
                (format!("((void)({val}), INT64_C({n}))"), CType::I64)
            }
            "array_repeat" => {
                let ty = CType::from_mir(&e.ty);
                let CType::Array(ref element, n) = ty else { unreachable!() };
                let (seed, _) = emit_expr(&args[0], f, ctx, next_id);
                let decl = ty.c_decl();
                let elem = element.c_decl();
                (sequence(
                    format!("{elem} mg_seed = ({seed}); {decl} mg_arr; for (size_t mg_i = 0; mg_i < {n}; ++mg_i) mg_arr.data[mg_i] = mg_seed; "),
                    "mg_arr".into(),
                ), ty)
            }
            "bytes_view" => {
                let mut init = String::new();
                let (bytes, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let span = ctx.view(&CType::U8, &bytes);
                (sequence(init, format!("(mg_view){{ ({span}).data, ({span}).len }}")), CType::View)
            }
            "str_view" => {
                let owner = &args[0];
                if let MirExprKind::ConstStr(s) = &owner.kind {
                    (format!("(mg_view){{ (const uint8_t *){}, INT64_C({}) }}", fmt_c_cstr(s), s.len()), CType::View)
                } else {
                    let place = as_place(owner).expect("string view owner needs a stable address");
                    let address = emit_place_addr(&place, f, ctx, next_id);
                    (sequence(format!("const mg_str *mg_owner = {address}; "),
                        "(mg_view){ (const uint8_t *)mg_str_ptr(mg_owner), mg_str_len(*mg_owner) }".into()), CType::View)
                }
            }
            "view_len" | "view_slice" | "text_view_slice" | "view_find_byte" | "view_starts_with"
            | "view_ends_with" | "view_split_once" | "text_view_split_once" | "view_parse_i64"
            | "view_utf8" | "view_to_owned" | "text_view_to_owned" => {
                let ty = CType::from_mir(&e.ty);
                let mut init = String::new();
                let vals: Vec<_> = args.iter().map(|a| emit_borrowed(a, f, ctx, &mut init, next_id, true).0).collect();
                let v = &vals[0];
                let result = match name.as_str() {
                    "view_len" => format!("{v}.len"),
                    "view_slice" | "text_view_slice" => {
                        let text = if name == "text_view_slice" { "true" } else { "false" };
                        let file = ctx.file_sym(f);
                        let line = e.line;
                        format!("mg_view_slice({v}, {}, {}, {text}, {file}, INT64_C({line}))", vals[1], vals[2])
                    }
                    "view_find_byte" => format!("mg_view_find_byte({v}, {}, {})", vals[1], vals[2]),
                    "view_starts_with" | "view_ends_with" => format!("mg_{name}({v}, {})", vals[1]),
                    "view_split_once" | "text_view_split_once" => {
                        let b = &vals[1];
                        let decl = ty.c_decl();
                        let index = if name == "text_view_split_once" {
                            format!("{b} < 128 ? mg_view_find_byte({v}, {b}, 0) : -1")
                        } else {
                            format!("mg_view_find_byte({v}, {b}, 0)")
                        };
                        let _ = write!(init, "int64_t mg_split = {index}; {decl} mg_pair = {{0}}; if (mg_split >= 0) {{ mg_pair.is_some = true; mg_pair.val.mg_f_0 = (mg_view){{ {v}.data, mg_split }}; mg_pair.val.mg_f_1 = (mg_view){{ {v}.data + mg_split + 1, {v}.len - mg_split - 1 }}; }} ");
                        "mg_pair".into()
                    }
                    "view_parse_i64" => {
                        let decl = ty.c_decl();
                        let _ = write!(init, "{decl} mg_number = {{0}}; mg_number.is_some = mg_view_parse_i64({v}, &mg_number.val); ");
                        "mg_number".into()
                    }
                    "view_utf8" => {
                        ctx.uses_utf8.set(true);
                        format!("({}){{ mg_valid_utf8((const char *){v}.data, (size_t){v}.len), {v} }}", ty.c_decl())
                    }
                    "text_view_to_owned" => format!("mg_str_from_bytes((const char *){v}.data, {v}.len)"),
                    "view_to_owned" => {
                        let bytes = ctx.slice(&CType::U8, "mg_bytes", &format!("{v}.len"), false);
                        if ctx.growing.contains(&CType::U8) {
                            let _ = write!(init, "uint8_t *mg_bytes = {v}.len ? malloc((size_t){v}.len) : NULL; if ({v}.len && !mg_bytes) mg_panic(\"out of memory\"); if ({v}.len) memcpy(mg_bytes, {v}.data, (size_t){v}.len); ");
                            bytes
                        } else {
                            let _ = write!(init, "mg_slhdr_u8 *mg_owner = mg_slhdr_u8_alloc({v}.len); if ({v}.len) memcpy(mg_owner->data, {v}.data, (size_t){v}.len); ");
                            format!("(mg_slice_u8){{ mg_owner->data, {v}.len, mg_owner }}")
                        }
                    }
                    _ => unreachable!(),
                };
                (sequence(init, result), ty)
            }
            "wrapping_add" | "wrapping_sub" | "wrapping_mul" => {
                let (a, aty) = emit_expr(&args[0], f, ctx, next_id);
                let (b, _) = emit_expr(&args[1], f, ctx, next_id);
                let op = match name.as_str() {
                    "wrapping_add" => "+",
                    "wrapping_sub" => "-",
                    _ => "*",
                };
                let (unsigned, cast_back) = match aty {
                    CType::I8 => ("uint8_t", "int8_t"),
                    CType::U8 => ("uint8_t", "uint8_t"),
                    CType::I32 => ("uint32_t", "int32_t"),
                    CType::U32 => ("uint32_t", "uint32_t"),
                    CType::I64 => ("uint64_t", "int64_t"),
                    CType::U64 => ("uint64_t", "uint64_t"),
                    _ => ("uint64_t", "int64_t"),
                };
                (format!("(({cast_back})(({unsigned})({a}) {op} ({unsigned})({b})))"), aty)
            }
            "min" => {
                let (a, aty) = emit_expr(&args[0], f, ctx, next_id);
                let (b, _) = emit_expr(&args[1], f, ctx, next_id);
                let sfx = aty.suffix();
                (format!("mg_min{sfx}({a}, {b})"), aty)
            }
            "max" => {
                let (a, aty) = emit_expr(&args[0], f, ctx, next_id);
                let (b, _) = emit_expr(&args[1], f, ctx, next_id);
                let sfx = aty.suffix();
                (format!("mg_max{sfx}({a}, {b})"), aty)
            }
            "clamp" => {
                let (x, aty) = emit_expr(&args[0], f, ctx, next_id);
                let (lo, _) = emit_expr(&args[1], f, ctx, next_id);
                let (hi, _) = emit_expr(&args[2], f, ctx, next_id);
                let sfx = aty.suffix();
                (format!("mg_min{sfx}(mg_max{sfx}({x}, {lo}), {hi})"), aty)
            }
            "sin" => {
                let (a, _) = emit_expr(&args[0], f, ctx, next_id);
                (format!("sin({a})"), CType::F64)
            }
            "cos" => {
                let (a, _) = emit_expr(&args[0], f, ctx, next_id);
                (format!("cos({a})"), CType::F64)
            }
            "sqrt" => {
                let (a, aty) = emit_expr(&args[0], f, ctx, next_id);
                if aty == CType::F32 {
                    (format!("__builtin_sqrtf({a})"), CType::F32)
                } else {
                    (format!("__builtin_sqrt({a})"), CType::F64)
                }
            }
            "abs" => {
                let (a, aty) = emit_expr(&args[0], f, ctx, next_id);
                match aty {
                    CType::F32 => (format!("__builtin_fabsf({a})"), CType::F32),
                    CType::F64 => (format!("__builtin_fabs({a})"), CType::F64),
                    _ => {
                        let sfx = aty.suffix();
                        let file = ctx.file_sym(f);
                        let line = e.line;
                        (format!("mg_abs{sfx}({a}, {file}, INT64_C({line}))"), aty)
                    }
                }
            }
            "fma" => {
                let (a, aty) = emit_expr(&args[0], f, ctx, next_id);
                let (b, _) = emit_expr(&args[1], f, ctx, next_id);
                let (c, _) = emit_expr(&args[2], f, ctx, next_id);
                let id = *next_id;
                *next_id += 1;
                if aty == CType::F32 {
                    (
                        format!(
                            "__extension__ ({{ float mg_fm_{id} = fmaf({a}, {b}, {c}); if (mg_fm_{id} != mg_fm_{id}) {{ uint32_t mg_qn_{id} = UINT32_C(0x7fc00000); memcpy(&mg_fm_{id}, &mg_qn_{id}, 4); }} mg_fm_{id}; }})"
                        ),
                        CType::F32,
                    )
                } else {
                    (
                        format!(
                            "__extension__ ({{ double mg_fm_{id} = fma({a}, {b}, {c}); if (mg_fm_{id} != mg_fm_{id}) {{ uint64_t mg_qn_{id} = UINT64_C(0x7ff8000000000000); memcpy(&mg_fm_{id}, &mg_qn_{id}, 8); }} mg_fm_{id}; }})"
                        ),
                        CType::F64,
                    )
                }
            }
            "print" | "host_log" => {
                let id = *next_id;
                *next_id += 1;
                let buf = format!("mg_text_{id}");
                let mut init = format!("mg_strbuf {buf} __attribute__((cleanup(mg_strbuf_drop_inline))) = {{0}}; ");
                let mut render = String::new();
                for (i, arg) in args.iter().enumerate() {
                    let (var, ty) = emit_borrowed(arg, f, ctx, &mut init, next_id, true);
                    if i > 0 {
                        let _ = write!(render, "mg_strbuf_push_byte(&{buf}, 32); ");
                    }
                    render.push_str(&display::append(ctx, &ty, &var, &buf));
                }
                init.push_str(&render);
                (sequence(init, format!("mg_println_strbuf(&{buf})")), CType::Void)
            }
            "clock_us" => ("mg_clock_us()".into(), CType::I64),
            "sched_workers" => ("mg_sched_workers()".into(), CType::I64),
            "parallel_map_with" => {
                let site_id = ctx.pmap_sites[&(e as *const MirExpr)];
                let Type::List(ref elem_mir) = args[0].ty else { unreachable!() };
                let Type::List(ref ret_mir) = e.ty else { unreachable!() };
                let elem = CType::from_mir(elem_mir);
                let ret = CType::from_mir(ret_mir);
                let em = elem.mangle();
                let rm = ret.mangle();
                let edecl = elem.c_decl();
                let rdecl = ret.c_decl();
                let id = *next_id;
                *next_id += 1;
                let mut init = String::new();
                let (xs, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (ws, _) = emit_expr(&args[1], f, ctx, next_id);
                let _ = write!(init, "int64_t mg_pw_{id} = (int64_t)({ws}); ");
                let mut cap_vals = Vec::new();
                if let MirExprKind::Lambda { captures, .. } = &args[2].kind {
                    for (cap_local, cap_ty) in captures {
                        let cap_cty = CType::from_mir(cap_ty);
                        let lval = ctx.local_value(f, *cap_local);
                        if ctx.needs_rc(&cap_cty) {
                            let cid = *next_id;
                            *next_id += 1;
                            let retained = ctx.retain(&cap_cty, &lval);
                            let _ = write!(
                                init,
                                "{} mg_pcv_{cid}{} = {retained}; ",
                                cap_cty.c_decl(),
                                ctx.drop_attr(&cap_cty)
                            );
                            cap_vals.push(format!("mg_pcv_{cid}"));
                        } else {
                            cap_vals.push(lval);
                        }
                    }
                }
                let _ = write!(init, "if (mg_pw_{id} < INT64_C(1)) mg_panic(\"workers must be >= 1\"); ");
                if ctx.growing.contains(&elem) {
                    let _ = write!(
                        init,
                        "mg_list_{em} *mg_pl_{id} = ({xs}).shared; int64_t mg_pn_{id} = mg_pl_{id} ? mg_pl_{id}->len : INT64_C(0); {edecl} const *mg_pd_{id} = mg_pl_{id} ? mg_pl_{id}->data : NULL; "
                    );
                } else {
                    let _ = write!(
                        init,
                        "int64_t mg_pn_{id} = ({xs}).len; {edecl} const *mg_pd_{id} = ({xs}).data; "
                    );
                }
                let file = ctx.file_sym(f);
                let line = e.line;
                if ctx.growing.contains(&ret) {
                    let _ = write!(
                        init,
                        "{rdecl} *mg_pod_{id} = mg_pn_{id} > 0 ? ({rdecl} *)calloc((size_t)mg_pn_{id}, sizeof({rdecl})) : NULL; if (mg_pn_{id} > 0 && !mg_pod_{id}) mg_panic(\"out of memory\"); mg_slice_{rm} mg_pout_{id} = mg_list_{rm}_new(mg_pod_{id}, mg_pn_{id}, false, {file}, INT64_C({line})); "
                    );
                } else {
                    let _ = write!(
                        init,
                        "mg_slhdr_{rm} *mg_ph_{id} = mg_pn_{id} > 0 ? mg_slhdr_{rm}_alloc(mg_pn_{id}) : NULL; {rdecl} *mg_pod_{id} = mg_ph_{id} ? mg_ph_{id}->data : NULL; mg_slice_{rm} mg_pout_{id} = (mg_slice_{rm}){{ mg_pod_{id}, mg_pn_{id}, mg_ph_{id} }}; "
                    );
                }
                let mut ctx_fields = format!("INT64_C(0), mg_pn_{id}, mg_pd_{id}, mg_pod_{id}");
                for cv in &cap_vals {
                    let _ = write!(ctx_fields, ", {cv}");
                }
                let _ = write!(
                    init,
                    "if (mg_pn_{id} > 0) {{ mg_pmap_ctx_{site_id} mg_pc_{id} = {{ {ctx_fields} }}; int64_t mg_pt_{id} = mg_pw_{id} < mg_pn_{id} ? mg_pw_{id} : mg_pn_{id}; if (mg_pt_{id} > INT64_C(256)) mg_pt_{id} = INT64_C(256); if (mg_pt_{id} <= INT64_C(1)) {{ mg_pmap_worker_{site_id}(&mg_pc_{id}); }} else {{ pthread_t mg_tids_{id}[256]; int64_t mg_spawned_{id} = INT64_C(0); for (int64_t mg_ti_{id} = INT64_C(1); mg_ti_{id} < mg_pt_{id}; ++mg_ti_{id}) {{ if (pthread_create(&mg_tids_{id}[mg_spawned_{id}], NULL, mg_pmap_worker_{site_id}, &mg_pc_{id}) == 0) ++mg_spawned_{id}; }} mg_pmap_worker_{site_id}(&mg_pc_{id}); for (int64_t mg_ti_{id} = INT64_C(0); mg_ti_{id} < mg_spawned_{id}; ++mg_ti_{id}) pthread_join(mg_tids_{id}[mg_ti_{id}], NULL); }} }} "
                );
                (sequence(init, format!("mg_pout_{id}")), CType::Slice(Box::new(ret)))
            }
            "runtime_stats" => {
                ctx.uses_telemetry.set(true);
                ("mg_runtime_stats_json()".into(), CType::Str)
            }
            "now_ms" => ("mg_now_ms()".into(), CType::I64),
            "sleep_ms" => {
                let (ms, _) = emit_expr(&args[0], f, ctx, next_id);
                (format!("mg_sleep_ms((int64_t)({ms}))"), CType::Void)
            }
            "signal_should_stop" => {
                ctx.uses_sysops.set(true);
                ("mg_signal_should_stop()".into(), CType::Bool)
            }
            "chan" => {
                let cty = CType::from_mir(&e.ty);
                let (cap, _) = emit_expr(&args[0], f, ctx, next_id);
                if let CType::Chan(ref elem) = cty {
                    let file = ctx.file_sym(f);
                    let line = e.line;
                    (format!("mg_chan_new_{}((int64_t)({cap}), {file}, INT64_C({line}))", elem.mangle()), cty)
                } else {
                    ("NULL".into(), cty)
                }
            }
            "mutex_new" => {
                let cty = CType::from_mir(&e.ty);
                if let CType::Mutex(ref elem) = cty {
                    let file = ctx.file_sym(f);
                    let line = e.line;
                    let m = elem.mangle();
                    if let MirExprKind::DeepClone(inner) = &args[0].kind {
                        let id = *next_id;
                        *next_id += 1;
                        let val = emit_expr(inner, f, ctx, next_id).0;
                        let decl = elem.c_decl();
                        let release = ctx.release_stmt(elem, &format!("mg_original_{id}"));
                        let init = format!(
                            "{decl} mg_payload_{id} = ({val}); if (!mg_transferable_{m}(mg_payload_{id})) {{ {decl} mg_original_{id} = mg_payload_{id}; mg_payload_{id} = mg_deep_clone_{m}(mg_original_{id}); {release}}} "
                        );
                        (sequence(init, format!("mg_mutex_new_{m}(mg_payload_{id}, {file}, INT64_C({line}))")), cty)
                    } else {
                        let val = emit_expr(&args[0], f, ctx, next_id).0;
                        (format!("mg_mutex_new_{m}({val}, {file}, INT64_C({line}))"), cty)
                    }
                } else {
                    ("NULL".into(), cty)
                }
            }
            "send" | "http_dispatch_request" => {
                let mut init = String::new();
                let stage_ch = crate::mir_opt::may_mutate_local(&args[1]);
                let (ch, chty) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, stage_ch);
                let owned = name == "http_dispatch_request";
                let val = if owned {
                    emit_expr(&args[1], f, ctx, next_id).0
                } else {
                    emit_borrowed(&args[1], f, ctx, &mut init, next_id, false).0
                };
                let CType::Chan(elem) = chty else { panic!("expected chan type") };
                let api = if owned { "send_fresh" } else { "send" };
                (sequence(init, format!("mg_chan_{api}_{}({ch}, {val})", elem.mangle())), CType::Void)
            }
            "recv" => {
                let mut init = String::new();
                let (ch, chty) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let CType::Chan(elem) = chty else { panic!("expected chan type") };
                let em = elem.mangle();
                (sequence(init, format!("mg_chan_recv_{em}({ch})")), *elem)
            }
            "recv_timeout" => {
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let niche = is_nullable_option(&ty);
                let mut init = if niche {
                    format!("{} mg_rt_{id} = NULL; ", ty.c_decl())
                } else {
                    format!("{} mg_rt_{id} = {{ 0 }}; ", ty.c_decl())
                };
                let stage_ch = crate::mir_opt::may_mutate_local(&args[1]);
                let (ch, chty) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, stage_ch);
                let (tms, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                let CType::Chan(elem) = chty else { panic!("expected chan type") };
                let em = elem.mangle();
                if niche {
                    let _ = write!(
                        init,
                        "if (!mg_chan_recv_timeout_{em}({ch}, (int64_t)({tms}), &mg_rt_{id})) mg_rt_{id} = NULL; "
                    );
                } else {
                    let _ = write!(
                        init,
                        "mg_rt_{id}.is_some = mg_chan_recv_timeout_{em}({ch}, (int64_t)({tms}), &mg_rt_{id}.val); "
                    );
                }
                (sequence(init, format!("mg_rt_{id}")), ty)
            }
            "fmt_f64" => {
                let (x, _) = emit_expr(&args[0], f, ctx, next_id);
                let (p, _) = emit_expr(&args[1], f, ctx, next_id);
                (format!("mg_fmt_f64((double)({x}), (int64_t)({p}))"), CType::Str)
            }
            "to_str" | "int_to_str" => (emit_to_str_expr(&args[0], f, ctx, next_id), CType::Str),
            "str_byte_at" => {
                let mut init = String::new();
                let stage_s = crate::mir_opt::may_mutate_local(&args[1]);
                let (s, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, stage_s);
                let (i, _) = emit_expr(&args[1], f, ctx, next_id);
                (sequence(init, format!("mg_str_byte_at({s}, (int64_t)({i}))")), CType::I64)
            }
            "str_find_byte" => {
                let mut init = String::new();
                let stage_s = crate::mir_opt::may_mutate_local(&args[1]) || crate::mir_opt::may_mutate_local(&args[2]);
                let stage_b = crate::mir_opt::may_mutate_local(&args[2]);
                let (s, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, stage_s);
                let (b, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, stage_b);
                let (st, _) = emit_expr(&args[2], f, ctx, next_id);
                (sequence(init, format!("mg_str_find_byte({s}, (int64_t)({b}), (int64_t)({st}))")), CType::I64)
            }
            "str_slice" => {
                let mut init = String::new();
                let stage_s = crate::mir_opt::may_mutate_local(&args[1]) || crate::mir_opt::may_mutate_local(&args[2]);
                let stage_a = crate::mir_opt::may_mutate_local(&args[2]);
                let (s, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, stage_s);
                let (a, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, stage_a);
                let (b, _) = emit_expr(&args[2], f, ctx, next_id);
                (sequence(init, format!("mg_str_slice({s}, (int64_t)({a}), (int64_t)({b}))")), CType::Str)
            }
            "str_starts_with" => {
                let mut init = String::new();
                let stage_s = crate::mir_opt::may_mutate_local(&args[1]);
                let (s, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, stage_s);
                let (p, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                (sequence(init, format!("mg_str_starts_with({s}, {p})")), CType::Bool)
            }
            "str_find" | "str_compare" => {
                let mut init = String::new();
                let stage_s = crate::mir_opt::may_mutate_local(&args[1]);
                let (s, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, stage_s);
                let (n, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                (sequence(init, format!("mg_{name}({s}, {n})")), CType::I64)
            }
            "str_trim" => {
                let mut init = String::new();
                let (s, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                (sequence(init, format!("mg_str_trim({s})")), CType::Str)
            }
            "str_to_lower" | "str_to_upper" => {
                let mut init = String::new();
                let (s, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                (sequence(init, format!("mg_{name}({s})")), CType::Str)
            }
            "str_replace" => {
                let mut init = String::new();
                let stage_s = crate::mir_opt::may_mutate_local(&args[1]) || crate::mir_opt::may_mutate_local(&args[2]);
                let stage_f = crate::mir_opt::may_mutate_local(&args[2]);
                let (s, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, stage_s);
                let (from, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, stage_f);
                let (to, _) = emit_borrowed(&args[2], f, ctx, &mut init, next_id, false);
                (sequence(init, format!("mg_str_replace({s}, {from}, {to})")), CType::Str)
            }
            "str_repeat" => {
                let mut init = String::new();
                let stage_s = crate::mir_opt::may_mutate_local(&args[1]);
                let (s, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, stage_s);
                let (n, _) = emit_expr(&args[1], f, ctx, next_id);
                (sequence(init, format!("mg_str_repeat({s}, (int64_t)({n}))")), CType::Str)
            }
            "str_concat" => (emit_str_concat_pair(&args[0], &args[1], f, ctx, next_id), CType::Str),
            "parse_i64" => {
                if let Some((s, a, b)) = slice_args(&args[0]) {
                    let mut init = String::new();
                    let stage_s = crate::mir_opt::may_mutate_local(a) || crate::mir_opt::may_mutate_local(b);
                    let stage_a = crate::mir_opt::may_mutate_local(b);
                    let (sv, _) = emit_borrowed(s, f, ctx, &mut init, next_id, stage_s);
                    let (av, _) = emit_borrowed(a, f, ctx, &mut init, next_id, stage_a);
                    let (bv, _) = emit_expr(b, f, ctx, next_id);
                    let file = ctx.file_sym(f);
                    let line = e.line;
                    return (
                        sequence(
                            init,
                            format!("mg_str_slice_parse_i64({sv}, (int64_t)({av}), (int64_t)({bv}), {file}, INT64_C({line}))"),
                        ),
                        CType::I64,
                    );
                }
                let mut init = String::new();
                let (s, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                (sequence(init, format!("mg_parse_i64({s})")), CType::I64)
            }
            "str_parse_f64" => {
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_pf_{id} = {{ 0 }}; ", ty.c_decl());
                let (s, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let _ = write!(init, "mg_pf_{id}.is_some = mg_parse_f64_raw({s}, &mg_pf_{id}.val); ");
                (sequence(init, format!("mg_pf_{id}")), ty)
            }
            "strbuf_new" => {
                let (c, _) = emit_expr(&args[0], f, ctx, next_id);
                (format!("mg_strbuf_new((int64_t)({c}))"), CType::StrBuf)
            }
            "strbuf_push" => {
                let mut init = String::new();
                let stage_sb = crate::mir_opt::may_mutate_local(&args[1]);
                let (sb, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, stage_sb);
                let (s, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                (sequence(init, format!("mg_strbuf_push({sb}, {s})")), CType::Void)
            }
            "strbuf_push_i64" => {
                let mut init = String::new();
                let stage_sb = crate::mir_opt::may_mutate_local(&args[1]);
                let (sb, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, stage_sb);
                let (n, _) = emit_expr(&args[1], f, ctx, next_id);
                (sequence(init, format!("mg_strbuf_push_i64({sb}, (int64_t)({n}))")), CType::Void)
            }
            "strbuf_push_byte" => {
                let mut init = String::new();
                let stage_sb = crate::mir_opt::may_mutate_local(&args[1]);
                let (sb, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, stage_sb);
                let (b, _) = emit_expr(&args[1], f, ctx, next_id);
                (sequence(init, format!("mg_strbuf_push_byte({sb}, (uint8_t)({b}))")), CType::Void)
            }
            "strbuf_to_str" => {
                let mut init = String::new();
                let (sb, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                (sequence(init, format!("mg_strbuf_to_str({sb})")), CType::Str)
            }
            "map_new" => {
                let mcty = CType::from_mir(&e.ty);
                if let CType::Map(ref k, ref v) = mcty {
                    (format!("mg_map_new_{}_{}()", k.mangle(), v.mangle()), mcty)
                } else {
                    ("NULL".into(), mcty)
                }
            }
            "map_reserve" | "map_capacity" => {
                let mut init = String::new();
                let stage_map = args.get(1).is_some_and(crate::mir_opt::may_mutate_local);
                let (map, mt) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, stage_map);
                let CType::Map(k, v) = mt else { unreachable!() };
                let km = k.mangle();
                let vm = v.mangle();
                if name == "map_reserve" {
                    let (total, _) = emit_expr(&args[1], f, ctx, next_id);
                    let id = *next_id;
                    *next_id += 1;
                    let ret = CType::from_mir(&e.ty);
                    let decl = ret.c_decl();
                    let _ = write!(init, "const char *mg_err_{id} = mg_map_reserve_{km}_{vm}({map}, {total}); ");
                    let result = format!(
                        "(mg_err_{id} ? ({decl}){{ .is_ok = false, .err = mg_str_from_cstr(mg_err_{id}) }} : ({decl}){{ .is_ok = true, .val = true }})"
                    );
                    (sequence(init, result), ret)
                } else {
                    (sequence(init, format!("((int64_t)mg_map_capacity_{km}_{vm}({map}))")), CType::I64)
                }
            }
            "map_set" => {
                let mut init = String::new();
                let stage_m = crate::mir_opt::may_mutate_local(&args[1]) || crate::mir_opt::may_mutate_local(&args[2]);
                let stage_k = crate::mir_opt::may_mutate_local(&args[2]);
                let (ms, mty) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, stage_m);
                let (ks, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, stage_k);
                let (vs, _) = emit_borrowed(&args[2], f, ctx, &mut init, next_id, false);
                let CType::Map(k, v) = mty else { panic!("expected map in map_set") };
                (sequence(init, format!("mg_map_set_{}_{}({ms}, {ks}, {vs})", k.mangle(), v.mangle())), CType::Void)
            }
            "map_add" => {
                let mut init = String::new();
                let stage_m = crate::mir_opt::may_mutate_local(&args[1]) || crate::mir_opt::may_mutate_local(&args[2]);
                let stage_k = crate::mir_opt::may_mutate_local(&args[2]);
                if let Some((s, a, b)) = slice_args(&args[1]) {
                    let (ms, mty) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                    let CType::Map(k, v) = mty else { panic!("expected map in map_add") };
                    if *k == CType::Str && v.is_scalar_zero_cmp() && *v != CType::Bool {
                        let stage_s = crate::mir_opt::may_mutate_local(a) || crate::mir_opt::may_mutate_local(b);
                        let stage_a = crate::mir_opt::may_mutate_local(b);
                        let (sv, _) = emit_borrowed(s, f, ctx, &mut init, next_id, stage_s);
                        let (av, _) = emit_borrowed(a, f, ctx, &mut init, next_id, stage_a);
                        let (bv, _) = emit_expr(b, f, ctx, next_id);
                        let (ds, _) = emit_expr(&args[2], f, ctx, next_id);
                        let file = ctx.file_sym(f);
                        let line = e.line;
                        let vm = v.mangle();
                        return (
                            sequence(
                                init,
                                format!(
                                    "mg_map_add_span_str_{vm}({ms}, {sv}, (int64_t)({av}), (int64_t)({bv}), {ds}, {file}, INT64_C({line}))"
                                ),
                            ),
                            CType::Void,
                        );
                    }
                    let (ks, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, stage_k);
                    let (ds, _) = emit_expr(&args[2], f, ctx, next_id);
                    let file = ctx.file_sym(f);
                    let line = e.line;
                    return (
                        sequence(
                            init,
                            format!(
                                "mg_map_add_{}_{}({ms}, {ks}, {ds}, {file}, INT64_C({line}))",
                                k.mangle(),
                                v.mangle()
                            ),
                        ),
                        CType::Void,
                    );
                }
                let (ms, mty) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, stage_m);
                let (ks, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, stage_k);
                let (ds, _) = emit_expr(&args[2], f, ctx, next_id);
                let CType::Map(k, v) = mty else { panic!("expected map in map_add") };
                let file = ctx.file_sym(f);
                let line = e.line;
                (sequence(init, format!("mg_map_add_{}_{}({ms}, {ks}, {ds}, {file}, INT64_C({line}))", k.mangle(), v.mangle())), CType::Void)
            }
            "map_get" => {
                let mut init = String::new();
                let stage_m = crate::mir_opt::may_mutate_local(&args[1]);
                if let Some((s, a, b)) = slice_args(&args[1]) {
                    let (ms, mty) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                    let CType::Map(k, v) = mty else { panic!("expected map in map_get") };
                    if *k == CType::Str {
                        let stage_s = crate::mir_opt::may_mutate_local(a) || crate::mir_opt::may_mutate_local(b);
                        let stage_a = crate::mir_opt::may_mutate_local(b);
                        let (sv, _) = emit_borrowed(s, f, ctx, &mut init, next_id, stage_s);
                        let (av, _) = emit_borrowed(a, f, ctx, &mut init, next_id, stage_a);
                        let (bv, _) = emit_expr(b, f, ctx, next_id);
                        let vm = v.mangle();
                        let ret_ty = CType::Option(v.clone());
                        return (
                            sequence(
                                init,
                                format!("mg_map_get_span_str_{vm}({ms}, {sv}, (int64_t)({av}), (int64_t)({bv}))"),
                            ),
                            ret_ty,
                        );
                    }
                    let (ks, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                    let ret_ty = CType::Option(v.clone());
                    return (
                        sequence(init, format!("mg_map_get_{}_{}({ms}, {ks})", k.mangle(), v.mangle())),
                        ret_ty,
                    );
                }
                let (ms, mty) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, stage_m);
                let (ks, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                let CType::Map(k, v) = mty else { panic!("expected map in map_get") };
                let ret_ty = CType::Option(v.clone());
                (sequence(init, format!("mg_map_get_{}_{}({ms}, {ks})", k.mangle(), v.mangle())), ret_ty)
            }
            "map_contains" => {
                let mut init = String::new();
                let stage_m = crate::mir_opt::may_mutate_local(&args[1]);
                let (ms, mty) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, stage_m);
                let (ks, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                let CType::Map(k, v) = mty else { panic!("expected map in map_contains") };
                (sequence(init, format!("mg_map_contains_{}_{}({ms}, {ks})", k.mangle(), v.mangle())), CType::Bool)
            }
            "map_remove" => {
                let mut init = String::new();
                let stage_m = crate::mir_opt::may_mutate_local(&args[1]);
                let (ms, mty) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, stage_m);
                let (ks, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                let CType::Map(k, v) = mty else { panic!("expected map in map_remove") };
                (sequence(init, format!("mg_map_remove_{}_{}({ms}, {ks})", k.mangle(), v.mangle())), CType::Void)
            }
            "arena_object" => {
                let file = ctx.file_sym(f);
                let line = e.line;
                let ty = CType::from_mir(&e.ty);
                let (value, payload) = emit_expr(&args[0], f, ctx, next_id);
                let decl = payload.c_decl();
                let id = *next_id;
                *next_id += 1;
                let init = format!("{decl} mg_av_{id} = {value}; {decl} *mg_ap_{id} = mg_arena_bump(sizeof({decl}), _Alignof({decl}), {file}, INT64_C({line})); *mg_ap_{id} = mg_av_{id}; ");
                (sequence(init, format!("mg_ap_{id}")), ty)
            }
            "arena_list" => {
                let file = ctx.file_sym(f);
                let line = e.line;
                let ty = CType::from_mir(&e.ty);
                let CType::Slice(elem) = &ty else { panic!("expected slice in arena_list") };
                let (cap, _) = emit_expr(&args[0], f, ctx, next_id);
                let m = elem.mangle();
                (format!("mg_list_{m}_bounded({cap}, {file}, INT64_C({line}))"), ty)
            }
            "list_push" => {
                let mut init = String::new();
                let stage_list = !ctx.single_threaded_release || crate::mir_opt::may_mutate_local(&args[1]);
                let (list, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, stage_list);
                let (item, ty) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                let m = ty.mangle();
                let bounded = matches!(args[0].kind, MirExprKind::Local(id) if ctx.moves.borrow().bounded_lists.contains(&id));
                let push_fn = if bounded {
                    format!("mg_list_{m}_push_bounded")
                } else {
                    format!("mg_list_{m}_push")
                };
                (sequence(init, format!("{push_fn}({list}, {item})")), CType::Void)
            }
            "list_pop" => {
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let CType::Option(ref elem) = ty else { panic!("expected option in list_pop") };
                let m = elem.mangle();
                let niche = is_nullable_option(&ty);
                let mut init = if niche {
                    format!("{} mg_pop_{id} = NULL; ", ty.c_decl())
                } else {
                    format!("{} mg_pop_{id} = {{ false, {} }}; ", ty.c_decl(), elem.zero_expr())
                };
                let (list, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                if niche {
                    let _ = write!(
                        init,
                        "mg_list_{m} *mg_lp_{id} = ({list}).shared; if (mg_lp_{id} && mg_lp_{id}->len > 0) {{ mg_pop_{id} = mg_lp_{id}->data[--mg_lp_{id}->len]; }} "
                    );
                } else {
                    let _ = write!(
                        init,
                        "mg_list_{m} *mg_lp_{id} = ({list}).shared; if (mg_lp_{id} && mg_lp_{id}->len > 0) {{ mg_pop_{id}.is_some = true; mg_pop_{id}.val = mg_lp_{id}->data[--mg_lp_{id}->len]; }} "
                    );
                }
                (sequence(init, format!("mg_pop_{id}")), ty)
            }
            "map_keys" => {
                let mut init = String::new();
                let (ms, mty) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let CType::Map(k, v) = mty else { panic!("expected map in map_keys") };
                let ret_ty = CType::Slice(k.clone());
                (sequence(init, format!("mg_map_keys_{}_{}({ms})", k.mangle(), v.mangle())), ret_ty)
            }
            "map_values" => {
                let mut init = String::new();
                let (ms, mty) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let CType::Map(k, v) = mty else { panic!("expected map in map_values") };
                let ret_ty = CType::Slice(v.clone());
                (sequence(init, format!("mg_map_values_{}_{}({ms})", k.mangle(), v.mangle())), ret_ty)
            }
            "map_copy" => {
                let mut init = String::new();
                let (ms, mty) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let CType::Map(k, v) = mty.clone() else { panic!("expected map in map_copy") };
                (sequence(init, format!("mg_map_copy_{}_{}({ms})", k.mangle(), v.mangle())), mty)
            }
            "set_new" => {
                let scty = CType::from_mir(&e.ty);
                if let CType::Set(ref k) = scty {
                    (format!("mg_set_new_{}()", k.mangle()), scty)
                } else {
                    ("NULL".into(), scty)
                }
            }
            "set_insert" => {
                let mut init = String::new();
                let stage_s = crate::mir_opt::may_mutate_local(&args[1]);
                let (ss, sty) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, stage_s);
                let (ks, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                let CType::Set(k) = sty else { panic!("expected set in set_insert") };
                (sequence(init, format!("mg_set_insert_{}({ss}, {ks})", k.mangle())), CType::Bool)
            }
            "set_contains" => {
                let mut init = String::new();
                let stage_s = crate::mir_opt::may_mutate_local(&args[1]);
                let (ss, sty) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, stage_s);
                let (ks, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                let CType::Set(k) = sty else { panic!("expected set in set_contains") };
                (sequence(init, format!("mg_set_contains_{}({ss}, {ks})", k.mangle())), CType::Bool)
            }
            "set_remove" => {
                let mut init = String::new();
                let stage_s = crate::mir_opt::may_mutate_local(&args[1]);
                let (ss, sty) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, stage_s);
                let (ks, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                let CType::Set(k) = sty else { panic!("expected set in set_remove") };
                (sequence(init, format!("mg_set_remove_{}({ss}, {ks})", k.mangle())), CType::Bool)
            }
            "set_items" => {
                let mut init = String::new();
                let (ss, sty) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let CType::Set(k) = sty else { panic!("expected set in set_items") };
                let ret_ty = CType::Slice(k.clone());
                (sequence(init, format!("mg_set_items_{}({ss})", k.mangle())), ret_ty)
            }
            "set_copy" => {
                let mut init = String::new();
                let (ss, sty) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let CType::Set(k) = sty.clone() else { panic!("expected set in set_copy") };
                (sequence(init, format!("mg_set_copy_{}({ss})", k.mangle())), sty)
            }
            "table_new" => {
                let tcty = CType::from_mir(&e.ty);
                if let CType::Table(ref elem) = tcty {
                    (format!("mg_table_new_{}()", elem.mangle()), tcty)
                } else {
                    ("NULL".into(), tcty)
                }
            }
            "table_add" => {
                let mut init = String::new();
                let stage_t = crate::mir_opt::may_mutate_local(&args[1]);
                let (ts, tty) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, stage_t);
                let (vs, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                let CType::Table(elem) = tty else { panic!("expected table in table_add") };
                let file = ctx.file_sym(f);
                let line = e.line;
                (sequence(init, format!("mg_table_add_{}({ts}, {vs}, {file}, INT64_C({line}))", elem.mangle())), CType::Idx)
            }
            "table_copy" => {
                let mut init = String::new();
                let (ts, tty) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let CType::Table(elem) = tty.clone() else { panic!("expected table in table_copy") };
                (sequence(init, format!("mg_table_copy_{}({ts})", elem.mangle())), tty)
            }
            "idx_raw" => {
                let (is, _) = emit_expr(&args[0], f, ctx, next_id);
                (format!("((uint32_t)({is}))"), CType::U32)
            }
            "view_check" => {
                let mut init = String::new();
                let stage_s = crate::mir_opt::may_mutate_local(&args[1]) || crate::mir_opt::may_mutate_local(&args[2]);
                let stage_a = crate::mir_opt::may_mutate_local(&args[2]);
                let (ss, sty) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, stage_s);
                let (a1, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, stage_a);
                let (a2, _) = emit_borrowed(&args[2], f, ctx, &mut init, next_id, false);
                let len_expr = match sty {
                    CType::Slice(elem) => format!("({}).len", ctx.view(&elem, &ss)),
                    _ => format!("({ss}).len"),
                };
                let file = ctx.file_sym(f);
                let line = e.line;
                (sequence(init, format!("(mg_view_check({len_expr}, (int64_t)({a1}), (int64_t)({a2}), {file}, INT64_C({line})), UINT8_C(0))")), CType::Void)
            }
            "list_copy" => {
                let ty = CType::from_mir(&e.ty);
                let CType::Slice(elem) = &ty else { unreachable!() };
                let mut init = String::new();
                let (s, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let file_sym = ctx.file_sym(f);
                let line = e.line;
                (sequence(init, format!("mg_slice_copy_{}({s}, {file_sym}, INT64_C({line}))", elem.mangle())), ty)
            }
            "list_extend" => {
                let mut init = String::new();
                let (dst, dty) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (src, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                let CType::Slice(elem) = dty else { panic!("expected slice in list_extend") };
                (sequence(init, format!("mg_list_{}_extend({dst}, {src})", elem.mangle())), CType::Void)
            }
            "f32_to_bits" => {
                let (v, _) = emit_expr(&args[0], f, ctx, next_id);
                (format!("mg_f32_to_bits({v})"), CType::U32)
            }
            "f64_to_bits" => {
                let (v, _) = emit_expr(&args[0], f, ctx, next_id);
                (format!("mg_f64_to_bits({v})"), CType::U64)
            }
            "f32_from_bits" => {
                let (v, _) = emit_expr(&args[0], f, ctx, next_id);
                (format!("mg_f32_from_bits((uint32_t)({v}))"), CType::F32)
            }
            "f64_from_bits" => {
                let (v, _) = emit_expr(&args[0], f, ctx, next_id);
                (format!("mg_f64_from_bits((uint64_t)({v}))"), CType::F64)
            }
            "to_le_bytes" => {
                let id = *next_id;
                *next_id += 1;
                let (v, vty) = emit_expr(&args[0], f, ctx, next_id);
                let is_4 = matches!(vty, CType::U32 | CType::I32 | CType::F32);
                let n = if is_4 { 4 } else { 8 };
                let bits_expr = match vty {
                    CType::F32 => format!("(uint64_t)mg_f32_to_bits({v})"),
                    CType::F64 => format!("mg_f64_to_bits({v})"),
                    CType::I32 | CType::U32 => format!("(uint64_t)(uint32_t)({v})"),
                    _ => format!("(uint64_t)({v})"),
                };
                let mut init = format!("uint64_t mg_le_{id} = {bits_expr}; ");
                let slice_expr = if ctx.growing.contains(&CType::U8) {
                    let file_sym = ctx.file_sym(f);
                    let line = e.line;
                    let _ = write!(
                        init,
                        "uint8_t *mg_leb_{id} = (uint8_t *)malloc({n}u); if (__builtin_expect(!mg_leb_{id}, 0)) mg_panic(\"out of memory\"); "
                    );
                    for i in 0..n {
                        let _ = write!(init, "mg_leb_{id}[{i}] = (uint8_t)((mg_le_{id} >> {}) & UINT64_C(0xff)); ", i * 8);
                    }
                    format!("mg_list_u8_new(mg_leb_{id}, INT64_C({n}), false, {file_sym}, INT64_C({line}))")
                } else {
                    let _ = write!(init, "mg_slhdr_u8 *mg_leh_{id} = mg_slhdr_u8_alloc(INT64_C({n})); ");
                    for i in 0..n {
                        let _ = write!(init, "mg_leh_{id}->data[{i}] = (uint8_t)((mg_le_{id} >> {}) & UINT64_C(0xff)); ", i * 8);
                    }
                    format!("(mg_slice_u8){{ mg_leh_{id}->data, INT64_C({n}), mg_leh_{id} }}")
                };
                (sequence(init, slice_expr), CType::Slice(Box::new(CType::U8)))
            }
            "fs_open_write" => {
                let mut init = String::new();
                let (p, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                (sequence(init, format!("mg_fs_open({p}, O_WRONLY | O_CREAT | O_TRUNC)")), CType::File)
            }
            "fs_open_read" => {
                let mut init = String::new();
                let (p, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                (sequence(init, format!("mg_fs_open({p}, O_RDONLY)")), CType::File)
            }
            "fs_open_rw" => {
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (p, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let _ = write!(
                    init,
                    "const char *mg_err_{id} = mg_fs_open_rw({p}, &mg_reply_{id}.val); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "fs_pread" => {
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (file, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (offset, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, true);
                let (len, _) = emit_borrowed(&args[2], f, ctx, &mut init, next_id, true);
                let empty = ctx.slice(&CType::U8, "NULL", "0", false);
                let _ = write!(
                    init,
                    "uint8_t *mg_raw_{id} = NULL; int64_t mg_got_{id} = 0; const char *mg_err_{id} = mg_fs_pread_raw({file}, (int64_t)({offset}), (int64_t)({len}), &mg_raw_{id}, &mg_got_{id}); if (mg_err_{id}) {{ mg_reply_{id}.is_ok = false; mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); }} else if (mg_got_{id} == 0) {{ free(mg_raw_{id}); mg_reply_{id}.is_ok = true; mg_reply_{id}.val = {empty}; }} else {{ "
                );
                if ctx.growing.contains(&CType::U8) {
                    let file_sym = ctx.file_sym(f);
                    let line = e.line;
                    let _ = write!(
                        init,
                        "mg_reply_{id}.is_ok = true; mg_reply_{id}.val = mg_list_u8_new(mg_raw_{id}, mg_got_{id}, false, {file_sym}, INT64_C({line})); "
                    );
                } else {
                    let _ = write!(
                        init,
                        "mg_slhdr_u8 *mg_hdr_{id} = mg_slhdr_u8_alloc(mg_got_{id}); memcpy(mg_hdr_{id}->data, mg_raw_{id}, (size_t)mg_got_{id}); free(mg_raw_{id}); mg_reply_{id}.is_ok = true; mg_reply_{id}.val = (mg_slice_u8){{ mg_hdr_{id}->data, mg_got_{id}, mg_hdr_{id} }}; "
                    );
                }
                init.push_str("} ");
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "fs_pwrite" => {
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (file, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (offset, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, true);
                let (buf, _) = emit_borrowed(&args[2], f, ctx, &mut init, next_id, false);
                let (bptr, blen) = if ctx.growing.contains(&CType::U8) {
                    (format!("({buf}.shared ? {buf}.shared->data : NULL)"), format!("({buf}.shared ? {buf}.shared->len : 0)"))
                } else {
                    (format!("{buf}.data"), format!("{buf}.len"))
                };
                let _ = write!(
                    init,
                    "const char *mg_err_{id} = mg_fs_pwrite({file}, (int64_t)({offset}), {bptr}, {blen}, &mg_reply_{id}.val); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "fs_size" => {
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (file, _) = emit_expr(&args[0], f, ctx, next_id);
                let _ = write!(
                    init,
                    "const char *mg_err_{id} = mg_fs_size({file}, &mg_reply_{id}.val); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "fs_read_bytes" => {
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (p, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let empty = ctx.slice(&CType::U8, "NULL", "0", false);
                let _ = write!(
                    init,
                    "uint8_t *mg_raw_{id} = NULL; int64_t mg_got_{id} = 0; const char *mg_err_{id} = mg_fs_read_bytes_raw({p}, &mg_raw_{id}, &mg_got_{id}); if (mg_err_{id}) {{ mg_reply_{id}.is_ok = false; mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); }} else if (mg_got_{id} == 0) {{ free(mg_raw_{id}); mg_reply_{id}.is_ok = true; mg_reply_{id}.val = {empty}; }} else {{ "
                );
                if ctx.growing.contains(&CType::U8) {
                    let file_sym = ctx.file_sym(f);
                    let line = e.line;
                    let _ = write!(
                        init,
                        "mg_reply_{id}.is_ok = true; mg_reply_{id}.val = mg_list_u8_new(mg_raw_{id}, mg_got_{id}, false, {file_sym}, INT64_C({line})); "
                    );
                } else {
                    let _ = write!(
                        init,
                        "mg_slhdr_u8 *mg_hdr_{id} = mg_slhdr_u8_adopt(mg_raw_{id}, mg_got_{id}); mg_reply_{id}.is_ok = true; mg_reply_{id}.val = (mg_slice_u8){{ mg_raw_{id}, mg_got_{id}, mg_hdr_{id} }}; "
                    );
                }
                init.push_str("} ");
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "fs_write_bytes" => {
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (p, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (buf, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                let (bptr, blen) = if ctx.growing.contains(&CType::U8) {
                    (format!("({buf}.shared ? {buf}.shared->data : NULL)"), format!("({buf}.shared ? {buf}.shared->len : 0)"))
                } else {
                    (format!("{buf}.data"), format!("{buf}.len"))
                };
                let _ = write!(
                    init,
                    "const char *mg_err_{id} = mg_fs_write_bytes({p}, {bptr}, {blen}, &mg_reply_{id}.val); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "env_get" => {
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_env_{id} = {{ 0 }}; ", ty.c_decl());
                let (key, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let _ = write!(
                    init,
                    "mg_env_{id}.is_some = mg_env_get_raw({key}, &mg_env_{id}.val); "
                );
                (sequence(init, format!("mg_env_{id}")), ty)
            }
            "list_slice" => {
                let ty = CType::from_mir(&e.ty);
                let CType::Slice(elem) = &ty else { unreachable!() };
                let mut init = String::new();
                let (s, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (a, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, true);
                let (b, _) = emit_borrowed(&args[2], f, ctx, &mut init, next_id, false);
                let file_sym = ctx.file_sym(f);
                let line = e.line;
                (
                    sequence(
                        init,
                        format!("mg_slice_sub_{}({s}, (int64_t)({a}), (int64_t)({b}), {file_sym}, INT64_C({line}))", elem.mangle()),
                    ),
                    ty,
                )
            }
            "str_to_bytes" => {
                let id = *next_id;
                *next_id += 1;
                let mut init = String::new();
                let (s, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let empty = ctx.slice(&CType::U8, "NULL", "0", false);
                let _ = write!(
                    init,
                    "int64_t mg_blen_{id} = mg_str_len({s}); const char *mg_bp_{id} = mg_str_ptr(&{s}); mg_slice_u8 mg_bs_{id}; "
                );
                if ctx.growing.contains(&CType::U8) {
                    let file_sym = ctx.file_sym(f);
                    let line = e.line;
                    let _ = write!(
                        init,
                        "if (mg_blen_{id} == 0) {{ mg_bs_{id} = {empty}; }} else {{ uint8_t *mg_bd_{id} = (uint8_t *)malloc((size_t)mg_blen_{id}); if (__builtin_expect(!mg_bd_{id}, 0)) mg_panic_at({file_sym}, INT64_C({line}), \"out of memory\"); memcpy(mg_bd_{id}, mg_bp_{id}, (size_t)mg_blen_{id}); mg_bs_{id} = mg_list_u8_new(mg_bd_{id}, mg_blen_{id}, false, {file_sym}, INT64_C({line})); }} "
                    );
                } else {
                    let _ = write!(
                        init,
                        "if (mg_blen_{id} == 0) {{ mg_bs_{id} = {empty}; }} else {{ mg_slhdr_u8 *mg_bh_{id} = mg_slhdr_u8_alloc(mg_blen_{id}); memcpy(mg_bh_{id}->data, mg_bp_{id}, (size_t)mg_blen_{id}); mg_bs_{id} = (mg_slice_u8){{ mg_bh_{id}->data, mg_blen_{id}, mg_bh_{id} }}; }} "
                    );
                }
                (sequence(init, format!("mg_bs_{id}")), CType::Slice(Box::new(CType::U8)))
            }
            "bytes_to_str" => {
                ctx.uses_utf8.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (b, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let (bptr, blen) = if ctx.growing.contains(&CType::U8) {
                    (format!("({b}.shared ? {b}.shared->data : NULL)"), format!("({b}.shared ? {b}.shared->len : 0)"))
                } else {
                    (format!("{b}.data"), format!("{b}.len"))
                };
                let _ = write!(
                    init,
                    "const uint8_t *mg_bp_{id} = {bptr}; int64_t mg_blen_{id} = {blen}; if (!mg_valid_utf8((const char *)mg_bp_{id}, (size_t)mg_blen_{id})) {{ mg_reply_{id}.is_ok = false; mg_reply_{id}.err = mg_str_from_cstr(\"invalid utf-8\"); }} else {{ mg_reply_{id}.is_ok = true; mg_reply_{id}.val = mg_str_from_bytes((const char *)mg_bp_{id}, mg_blen_{id}); }} "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "fs_write_i64_buf" | "fs_read_i64_buf" => {
                let mut init = String::new();
                let (file, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (buf, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, true);
                let (count, _) = emit_borrowed(&args[2], f, ctx, &mut init, next_id, true);
                let view = ctx.view(&CType::I64, &buf);
                let call = format!("mg_{name}({file}, {view}.data, {view}.len, (int64_t)({count}))");
                (sequence(init, call), CType::I64)
            }
            "fs_sync" => {
                let (fd, _) = emit_expr(&args[0], f, ctx, next_id);
                (format!("mg_fs_sync({fd})"), CType::I64)
            }
            "fs_close" => {
                let (fd, _) = emit_expr(&args[0], f, ctx, next_id);
                (format!("mg_fs_close({fd})"), CType::Void)
            }
            "fs_remove" => {
                let mut init = String::new();
                let (p, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                (sequence(init, format!("mg_fs_remove({p})")), CType::I64)
            }
            "tcp_listen" | "tcp_accept" | "tcp_read" => {
                ctx.uses_net.set(true);
                let (arg, _) = emit_expr(&args[0], f, ctx, next_id);
                let (api, ty) = match name.as_str() {
                    "tcp_listen" => ("mg_net_tcp_listen", CType::I64),
                    "tcp_accept" => ("mg_net_tcp_accept", CType::I64),
                    _ => ("mg_net_tcp_read_text", CType::Str),
                };
                (format!("{api}((int64_t)({arg}))"), ty)
            }
            "tcp_local_port" => {
                ctx.uses_net.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (listener, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let _ = write!(
                    init,
                    "const char *mg_err_{id} = mg_net_tcp_local_port((int64_t)({listener}), &mg_reply_{id}.val); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "tcp_write" => {
                ctx.uses_net.set(true);
                let mut init = String::new();
                let (conn, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (body, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                (sequence(init, format!("mg_net_tcp_write_text((int64_t)({conn}), {body})")), CType::I64)
            }
            "tcp_connect" | "tcp_connect_ctx" => {
                ctx.uses_net.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (api, prefix, start) = if name == "tcp_connect_ctx" {
                    let (context, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                    ("mg_net_tcp_connect_ctx", format!("{context}, "), 1)
                } else {
                    ("mg_net_tcp_connect", String::new(), 0)
                };
                let (addr, _) = emit_borrowed(&args[start], f, ctx, &mut init, next_id, false);
                let _ = write!(
                    init,
                    "const char *mg_err_{id} = {api}({prefix}{addr}, &mg_reply_{id}.val); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "tcp_read_bytes" | "tcp_read_ctx" => {
                ctx.uses_net.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let empty = ctx.slice(&CType::U8, "NULL", "0", false);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (api, prefix, start) = if name == "tcp_read_ctx" {
                    let (context, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                    ("mg_net_tcp_read_ctx_raw", format!("{context}, "), 1)
                } else {
                    ("mg_net_tcp_read_raw", String::new(), 0)
                };
                let (conn, _) = emit_borrowed(&args[start], f, ctx, &mut init, next_id, true);
                let (mb, _) = emit_borrowed(&args[start + 1], f, ctx, &mut init, next_id, false);
                let _ = write!(
                    init,
                    "uint8_t *mg_raw_{id} = NULL; int64_t mg_got_{id} = 0; const char *mg_err_{id} = {api}({prefix}(int64_t)({conn}), (int64_t)({mb}), &mg_raw_{id}, &mg_got_{id}); if (mg_err_{id}) {{ mg_reply_{id}.is_ok = false; mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); }} else if (mg_got_{id} == 0) {{ free(mg_raw_{id}); mg_reply_{id}.is_ok = true; mg_reply_{id}.val = {empty}; }} else {{ "
                );
                if ctx.growing.contains(&CType::U8) {
                    let file_sym = ctx.file_sym(f);
                    let line = e.line;
                    let _ = write!(
                        init,
                        "mg_reply_{id}.is_ok = true; mg_reply_{id}.val = mg_list_u8_new(mg_raw_{id}, mg_got_{id}, false, {file_sym}, INT64_C({line})); "
                    );
                } else {
                    let _ = write!(
                        init,
                        "mg_slhdr_u8 *mg_hdr_{id} = mg_slhdr_u8_alloc(mg_got_{id}); memcpy(mg_hdr_{id}->data, mg_raw_{id}, (size_t)mg_got_{id}); free(mg_raw_{id}); mg_reply_{id}.is_ok = true; mg_reply_{id}.val = (mg_slice_u8){{ mg_hdr_{id}->data, mg_got_{id}, mg_hdr_{id} }}; "
                    );
                }
                init.push_str("} ");
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "tcp_write_bytes" => {
                ctx.uses_net.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (conn, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (data, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                let (dptr, dlen) = if ctx.growing.contains(&CType::U8) {
                    (format!("({data}.shared ? {data}.shared->data : NULL)"), format!("({data}.shared ? {data}.shared->len : 0)"))
                } else {
                    (format!("{data}.data"), format!("{data}.len"))
                };
                let _ = write!(
                    init,
                    "const char *mg_err_{id} = mg_net_tcp_write_raw((int64_t)({conn}), {dptr}, {dlen}, &mg_reply_{id}.val); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "tcp_set_timeout" => {
                ctx.uses_net.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (conn, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (ms, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                let _ = write!(
                    init,
                    "const char *mg_err_{id} = mg_net_tcp_set_timeout((int64_t)({conn}), (int64_t)({ms})); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); else mg_reply_{id}.val = true; "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "tcp_close" => {
                ctx.uses_net.set(true);
                let (conn, _) = emit_expr(&args[0], f, ctx, next_id);
                (format!("mg_net_tcp_close((int64_t)({conn}))"), CType::Void)
            }
            "ctx_background" => ("NULL".into(), CType::Context),
            "ctx_with_cancel" | "ctx_with_timeout" | "ctx_cancel" | "ctx_is_done" | "ctx_err" | "ctx_remaining_ms"
            | "sleep_ctx" | "chan_recv_ctx" | "chan_send_ctx" => {
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = String::new();
                let (context, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let mut arguments = Vec::new();
                for arg in &args[1..] {
                    arguments.push(emit_borrowed(arg, f, ctx, &mut init, next_id, true));
                }
                let call = match name.as_str() {
                    "ctx_with_cancel" => format!("mg_context_new({context}, false, 0)"),
                    "ctx_with_timeout" => format!("mg_context_new({context}, true, {})", arguments[0].0),
                    "ctx_cancel" => format!("mg_context_cancel({context})"),
                    "ctx_is_done" => format!("(mg_context_error({context}) != NULL)"),
                    "ctx_remaining_ms" => format!("mg_context_remaining({context})"),
                    "ctx_err" => {
                        let _ = write!(init, "const char *mg_error_{id} = mg_context_error({context}); ");
                        format!("(mg_opt_str){{ mg_error_{id} != NULL, mg_error_{id} ? mg_str_from_cstr(mg_error_{id}) : mg_str_from_static(\"\", 0) }}")
                    }
                    _ => {
                        let _ = write!(init, "{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                        let call = if name == "sleep_ctx" {
                            format!("mg_context_sleep({context}, {})", arguments[0].0)
                        } else {
                            let (ch, CType::Chan(elem)) = &arguments[0] else { unreachable!() };
                            let m = elem.mangle();
                            if name == "chan_send_ctx" {
                                format!("mg_chan_send_ctx_{m}({context}, {ch}, {})", arguments[1].0)
                            } else {
                                format!("mg_chan_recv_ctx_{m}({context}, {ch}, &mg_reply_{id}.val)")
                            }
                        };
                        let _ = write!(init, "const char *mg_error_{id} = {call}; mg_reply_{id}.is_ok = !mg_error_{id}; if (mg_error_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_error_{id}); ");
                        if name != "chan_recv_ctx" {
                            let _ = write!(init, "if (!mg_error_{id}) mg_reply_{id}.val = true; ");
                        }
                        format!("mg_reply_{id}")
                    }
                };
                (sequence(init, call), ty)
            }
            "http_req_context" => {
                ctx.uses_net.set(true);
                let (conn, _) = emit_expr(&args[0], f, ctx, next_id);
                (format!("mg_net_http_req_context({conn})"), CType::Context)
            }
            "http_listen_config" | "http_shutdown" => {
                ctx.uses_net.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let params = args.iter().map(|arg| emit_borrowed(arg, f, ctx, &mut init, next_id, true).0).collect::<Vec<_>>().join(", ");
                let call = if name == "http_shutdown" {
                    format!("mg_net_http_shutdown({params})")
                } else {
                    format!("mg_net_http_listen_config({params}, &mg_reply_{id}.val)")
                };
                let _ = write!(init, "const char *mg_err_{id} = {call}; mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); ");
                if name == "http_shutdown" {
                    let _ = write!(init, "if (!mg_err_{id}) mg_reply_{id}.val = true; ");
                }
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "http_serve_start" => {
                ctx.uses_net.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let mut params = Vec::new();
                for arg in args.iter() {
                    params.push(emit_borrowed(arg, f, ctx, &mut init, next_id, false).0);
                }
                let joined = params.join(", ");
                let _ = write!(init, "const char *mg_err_{id} = mg_net_http_serve_start({joined}, &mg_reply_{id}.val); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); ");
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "http_listen" => {
                ctx.uses_net.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (addr, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let _ = write!(
                    init,
                    "const char *mg_err_{id} = mg_net_http_listen({addr}, &mg_reply_{id}.val); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "http_local_port" | "http_accept" | "http_next" => {
                ctx.uses_net.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (srv, _) = emit_expr(&args[0], f, ctx, next_id);
                let _ = write!(
                    init,
                    "const char *mg_err_{id} = mg_net_{name}((int64_t)({srv}), &mg_reply_{id}.val); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "http_accept_timeout" => {
                ctx.uses_net.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (srv, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (tms, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                let shard = if let Some(arg) = args.get(2) {
                    emit_borrowed(arg, f, ctx, &mut init, next_id, false).0
                } else {
                    "-1".to_string()
                };
                let _ = write!(
                    init,
                    "const char *mg_err_{id} = mg_net_http_accept_timeout((int64_t)({srv}), (int64_t)({tms}), (int64_t)({shard}), &mg_reply_{id}.val.is_some, &mg_reply_{id}.val.val); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "http_shards" => {
                ctx.uses_net.set(true);
                let (srv, _) = emit_expr(&args[0], f, ctx, next_id);
                (format!("mg_net_http_shards((int64_t)({srv}))"), CType::I64)
            }
            "http_req_method" | "http_req_path" | "http_req_query" | "http_req_body" => {
                ctx.uses_net.set(true);
                let (conn, _) = emit_expr(&args[0], f, ctx, next_id);
                (format!("mg_net_{name}((int64_t)({conn}))"), CType::Str)
            }
            "http_req_body_bytes" => {
                ctx.uses_net.set(true);
                let id = *next_id;
                *next_id += 1;
                let empty = ctx.slice(&CType::U8, "NULL", "0", false);
                let mut init = String::new();
                let (conn, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let _ = write!(
                    init,
                    "const uint8_t *mg_raw_{id} = NULL; int64_t mg_got_{id} = 0; void *mg_view_{id} = mg_net_http_req_body_view((int64_t)({conn}), &mg_raw_{id}, &mg_got_{id}); mg_slice_u8 mg_bs_{id} = {{ 0 }}; if (mg_got_{id} > 0) {{ "
                );
                if ctx.growing.contains(&CType::U8) {
                    let file_sym = ctx.file_sym(f);
                    let line = e.line;
                    let _ = write!(
                        init,
                        "uint8_t *mg_copy_{id} = (uint8_t *)malloc((size_t)mg_got_{id}); if (!mg_copy_{id}) mg_panic(\"out of memory\"); memcpy(mg_copy_{id}, mg_raw_{id}, (size_t)mg_got_{id}); mg_bs_{id} = mg_list_u8_new(mg_copy_{id}, mg_got_{id}, false, {file_sym}, INT64_C({line})); "
                    );
                } else {
                    let _ = write!(
                        init,
                        "mg_slhdr_u8 *mg_hdr_{id} = mg_slhdr_u8_alloc(mg_got_{id}); memcpy(mg_hdr_{id}->data, mg_raw_{id}, (size_t)mg_got_{id}); mg_bs_{id} = (mg_slice_u8){{ mg_hdr_{id}->data, mg_got_{id}, mg_hdr_{id} }}; "
                    );
                }
                let _ = write!(init, "}} else {{ mg_bs_{id} = {empty}; }} mg_net_http_req_body_release(mg_view_{id}); ");
                (sequence(init, format!("mg_bs_{id}")), CType::Slice(Box::new(CType::U8)))
            }
            "http_req_header" => {
                ctx.uses_net.set(true);
                let mut init = String::new();
                let (conn, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (hname, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                (sequence(init, format!("mg_net_http_req_header((int64_t)({conn}), {hname})")), CType::Str)
            }
            "http_req_headers" => {
                ctx.uses_net.set(true);
                let id = *next_id;
                *next_id += 1;
                let mut init = String::new();
                let (conn, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let _ = write!(
                    init,
                    "mg_map_str_str *mg_hm_{id} = mg_map_new_str_str(); mg_str *mg_hk_{id} = NULL; mg_str *mg_hv_{id} = NULL; int64_t mg_hc_{id} = 0; mg_net_http_req_headers_raw((int64_t)({conn}), &mg_hk_{id}, &mg_hv_{id}, &mg_hc_{id}); for (int64_t mg_hi_{id} = 0; mg_hi_{id} < mg_hc_{id}; ++mg_hi_{id}) {{ mg_map_set_str_str(mg_hm_{id}, mg_hk_{id}[mg_hi_{id}], mg_hv_{id}[mg_hi_{id}]); mg_release_str(mg_hk_{id}[mg_hi_{id}]); mg_release_str(mg_hv_{id}[mg_hi_{id}]); }} free(mg_hk_{id}); free(mg_hv_{id}); "
                );
                (sequence(init, format!("mg_hm_{id}")), CType::Map(Box::new(CType::Str), Box::new(CType::Str)))
            }
            "http_respond_text" => {
                ctx.uses_net.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (conn, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (status, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, true);
                let (ct, _) = emit_borrowed(&args[2], f, ctx, &mut init, next_id, true);
                let (body, _) = emit_borrowed(&args[3], f, ctx, &mut init, next_id, false);
                let _ = write!(
                    init,
                    "const char *mg_err_{id} = mg_net_http_respond((int64_t)({conn}), (int64_t)({status}), {ct}, {body}, &mg_reply_{id}.val); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "http_respond_bytes" => {
                ctx.uses_net.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (conn, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (status, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, true);
                let (ct, _) = emit_borrowed(&args[2], f, ctx, &mut init, next_id, true);
                let (body, _) = emit_borrowed(&args[3], f, ctx, &mut init, next_id, false);
                let (bptr, blen) = if ctx.growing.contains(&CType::U8) {
                    (format!("({body}.shared ? {body}.shared->data : NULL)"), format!("({body}.shared ? {body}.shared->len : 0)"))
                } else {
                    (format!("{body}.data"), format!("{body}.len"))
                };
                let _ = write!(
                    init,
                    "const char *mg_err_{id} = mg_net_http_respond_bytes((int64_t)({conn}), (int64_t)({status}), {ct}, {bptr}, {blen}, &mg_reply_{id}.val); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "http_respond_full" | "http_req_upgrade" => {
                ctx.uses_net.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (conn, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let upgrade = name == "http_req_upgrade";
                let status = if upgrade { None } else {
                    Some(emit_borrowed(&args[1], f, ctx, &mut init, next_id, true).0)
                };
                let (hmap, _) = emit_borrowed(&args[if upgrade { 1 } else { 2 }], f, ctx, &mut init, next_id, true);
                let headers = format!("mg_hk_{id}, mg_hv_{id}, mg_hp_{id}");
                let call = if let Some(status) = status {
                    let (body, _) = emit_borrowed(&args[3], f, ctx, &mut init, next_id, false);
                    let (bptr, blen) = if ctx.growing.contains(&CType::U8) {
                        (format!("({body}.shared ? {body}.shared->data : NULL)"), format!("({body}.shared ? {body}.shared->len : 0)"))
                    } else {
                        (format!("{body}.data"), format!("{body}.len"))
                    };
                    format!("mg_net_http_respond_headers((int64_t)({conn}), (int64_t)({status}), {headers}, {bptr}, {blen}, &mg_reply_{id}.val)")
                } else {
                    format!("mg_net_http_req_upgrade((int64_t)({conn}), {headers}, &mg_reply_{id}.val)")
                };
                let _ = write!(
                    init,
                    "int64_t mg_hc_{id} = {hmap} ? (int64_t)({hmap}->len) : 0; mg_str *mg_hk_{id} = mg_hc_{id} > 0 ? (mg_str *)malloc((size_t)mg_hc_{id} * sizeof(mg_str)) : NULL; mg_str *mg_hv_{id} = mg_hc_{id} > 0 ? (mg_str *)malloc((size_t)mg_hc_{id} * sizeof(mg_str)) : NULL; if (mg_hc_{id} > 0 && (!mg_hk_{id} || !mg_hv_{id})) mg_panic(\"out of memory\"); int64_t mg_hp_{id} = 0; if ({hmap}) {{ for (uint32_t mg_hi_{id} = 0; mg_hi_{id} < {hmap}->cap; ++mg_hi_{id}) {{ if ({hmap}->ctrl[mg_hi_{id}] < 0x80u) {{ mg_hk_{id}[mg_hp_{id}] = {hmap}->keys[mg_hi_{id}]; mg_hv_{id}[mg_hp_{id}] = {hmap}->vals[mg_hi_{id}]; mg_hp_{id}++; }} }} }} const char *mg_err_{id} = {call}; free(mg_hk_{id}); free(mg_hv_{id}); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "http_stream_start" | "http_stream_start_keep_alive" => {
                ctx.uses_net.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (conn, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (status, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, true);
                let (ct, _) = emit_borrowed(&args[2], f, ctx, &mut init, next_id, false);
                let _ = write!(
                    init,
                    "const char *mg_err_{id} = mg_net_{name}((int64_t)({conn}), (int64_t)({status}), {ct}); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); else mg_reply_{id}.val = true; "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "http_stream_write" | "http_stream_write_bytes" => {
                ctx.uses_net.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (conn, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (chunk, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                let data = if name == "http_stream_write" {
                    chunk
                } else if ctx.growing.contains(&CType::U8) {
                    format!("({chunk}.shared ? {chunk}.shared->data : NULL), ({chunk}.shared ? {chunk}.shared->len : 0)")
                } else {
                    format!("{chunk}.data, {chunk}.len")
                };
                let _ = write!(
                    init,
                    "const char *mg_err_{id} = mg_net_{name}((int64_t)({conn}), {data}, &mg_reply_{id}.val); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "http_stream_end" | "http_stream_finish" => {
                ctx.uses_net.set(true);
                let (conn, _) = emit_expr(&args[0], f, ctx, next_id);
                (format!("mg_net_http_stream_end((int64_t)({conn}))"), CType::Void)
            }
            "http_close" => {
                ctx.uses_net.set(true);
                let (srv, _) = emit_expr(&args[0], f, ctx, next_id);
                (format!("mg_net_http_close((int64_t)({srv}))"), CType::Void)
            }
            "http_get" => {
                ctx.uses_net.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (url, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let _ = write!(
                    init,
                    "mg_reply_{id}.is_ok = mg_net_http_get({url}, &mg_reply_{id}.val, &mg_reply_{id}.err); "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "http_post" => {
                ctx.uses_net.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (url, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (ct, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, true);
                let (body, _) = emit_borrowed(&args[2], f, ctx, &mut init, next_id, false);
                let _ = write!(
                    init,
                    "mg_reply_{id}.is_ok = mg_net_http_post({url}, {ct}, {body}, &mg_reply_{id}.val, &mg_reply_{id}.err); "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "http_request" | "http_request_timeout" | "http_request_ctx" | "http_request_ctx_bytes"
            | "http_client_open" | "http_client_open_bytes" => {
                ctx.uses_net.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let streaming = matches!(name.as_str(), "http_client_open" | "http_client_open_bytes");
                let binary = matches!(name.as_str(), "http_request_ctx_bytes" | "http_client_open_bytes");
                let has_timeout = streaming || name == "http_request_timeout";
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (api, prefix, start) = match name.as_str() {
                    "http_request_ctx" | "http_request_ctx_bytes" => {
                        let (context, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                        let api = if binary { "mg_net_http_request_ctx_bytes" } else { "mg_net_http_request_ctx" };
                        (api, format!("{context}, "), 1)
                    }
                    "http_client_open" => ("mg_net_http_client_open", String::new(), 0),
                    "http_client_open_bytes" => ("mg_net_http_client_open_bytes", String::new(), 0),
                    _ => ("mg_net_http_request_full", String::new(), 0),
                };
                let (method, _) = emit_borrowed(&args[start], f, ctx, &mut init, next_id, true);
                let (url, _) = emit_borrowed(&args[start + 1], f, ctx, &mut init, next_id, true);
                let (hmap, _) = emit_borrowed(&args[start + 2], f, ctx, &mut init, next_id, true);
                let (body, _) = emit_borrowed(&args[start + 3], f, ctx, &mut init, next_id, has_timeout);
                let body = if binary && ctx.growing.contains(&CType::U8) {
                    format!("({body}.shared ? {body}.shared->data : NULL), ({body}.shared ? {body}.shared->len : 0)")
                } else if binary {
                    format!("{body}.data, {body}.len")
                } else {
                    body
                };
                let tms = if has_timeout {
                    let (timeout, _) = emit_borrowed(&args[4], f, ctx, &mut init, next_id, true);
                    format!("(int64_t)({timeout})")
                } else {
                    "INT64_C(30000)".to_string()
                };
                let headers_out = format!("&mg_rk_{id}, &mg_rv_{id}, &mg_rc_{id}");
                let (outputs, header_field) = if streaming {
                    (format!("&mg_reply_{id}.val.mg_f_0, &mg_reply_{id}.val.mg_f_1, {headers_out}"), 2)
                } else if binary {
                    let _ = write!(init, "uint8_t *mg_raw_{id} = NULL; int64_t mg_got_{id} = 0; ");
                    (format!("&mg_reply_{id}.val.mg_f_0, {headers_out}, &mg_raw_{id}, &mg_got_{id}"), 1)
                } else {
                    (format!("&mg_reply_{id}.val.mg_f_0, {headers_out}, &mg_reply_{id}.val.mg_f_2"), 1)
                };
                let _ = write!(
                    init,
                    "int64_t mg_hc_{id} = {hmap} ? (int64_t)({hmap}->len) : 0; mg_str *mg_hk_{id} = mg_hc_{id} > 0 ? (mg_str *)malloc((size_t)mg_hc_{id} * sizeof(mg_str)) : NULL; mg_str *mg_hv_{id} = mg_hc_{id} > 0 ? (mg_str *)malloc((size_t)mg_hc_{id} * sizeof(mg_str)) : NULL; if (mg_hc_{id} > 0 && (!mg_hk_{id} || !mg_hv_{id})) mg_panic(\"out of memory\"); int64_t mg_hp_{id} = 0; if ({hmap}) {{ for (uint32_t mg_hi_{id} = 0; mg_hi_{id} < {hmap}->cap; ++mg_hi_{id}) {{ if ({hmap}->ctrl[mg_hi_{id}] < 0x80u) {{ mg_hk_{id}[mg_hp_{id}] = {hmap}->keys[mg_hi_{id}]; mg_hv_{id}[mg_hp_{id}] = {hmap}->vals[mg_hi_{id}]; mg_hp_{id}++; }} }} }} mg_str *mg_rk_{id} = NULL; mg_str *mg_rv_{id} = NULL; int64_t mg_rc_{id} = 0; mg_reply_{id}.is_ok = {api}({prefix}{method}, {url}, mg_hk_{id}, mg_hv_{id}, mg_hp_{id}, {body}, {tms}, {outputs}, &mg_reply_{id}.err); free(mg_hk_{id}); free(mg_hv_{id}); if (mg_reply_{id}.is_ok) {{ mg_map_str_str *mg_rm_{id} = mg_map_new_str_str(); for (int64_t mg_ri_{id} = 0; mg_ri_{id} < mg_rc_{id}; ++mg_ri_{id}) {{ mg_map_set_str_str(mg_rm_{id}, mg_rk_{id}[mg_ri_{id}], mg_rv_{id}[mg_ri_{id}]); mg_release_str(mg_rk_{id}[mg_ri_{id}]); mg_release_str(mg_rv_{id}[mg_ri_{id}]); }} mg_reply_{id}.val.mg_f_{header_field} = mg_rm_{id}; "
                );
                if binary && !streaming {
                    if ctx.growing.contains(&CType::U8) {
                        let file = ctx.file_sym(f);
                        let line = e.line;
                        let _ = write!(init, "mg_reply_{id}.val.mg_f_2 = mg_list_u8_new(mg_raw_{id}, mg_got_{id}, false, {file}, INT64_C({line})); mg_raw_{id} = NULL; ");
                    } else {
                        let _ = write!(init, "if (mg_got_{id} > 0) {{ mg_slhdr_u8 *mg_hdr_{id} = mg_slhdr_u8_alloc(mg_got_{id}); memcpy(mg_hdr_{id}->data, mg_raw_{id}, (size_t)mg_got_{id}); mg_reply_{id}.val.mg_f_2 = (mg_slice_u8){{ mg_hdr_{id}->data, mg_got_{id}, mg_hdr_{id} }}; }} ");
                    }
                }
                let _ = write!(init, "}} free(mg_rk_{id}); free(mg_rv_{id}); ");
                if binary && !streaming {
                    let _ = write!(init, "free(mg_raw_{id}); ");
                }
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "http_client_read" => {
                ctx.uses_net.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let empty = ctx.slice(&CType::U8, "NULL", "0", false);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (handle, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (mb, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, true);
                let (tms, _) = emit_borrowed(&args[2], f, ctx, &mut init, next_id, false);
                let _ = write!(
                    init,
                    "uint8_t *mg_raw_{id} = NULL; int64_t mg_got_{id} = 0; const char *mg_err_{id} = mg_net_http_client_read_raw((int64_t)({handle}), (int64_t)({mb}), (int64_t)({tms}), &mg_raw_{id}, &mg_got_{id}); if (mg_err_{id}) {{ free(mg_raw_{id}); mg_reply_{id}.is_ok = false; mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); }} else if (mg_got_{id} == 0) {{ free(mg_raw_{id}); mg_reply_{id}.is_ok = true; mg_reply_{id}.val = {empty}; }} else {{ "
                );
                if ctx.growing.contains(&CType::U8) {
                    let file_sym = ctx.file_sym(f);
                    let line = e.line;
                    let _ = write!(
                        init,
                        "mg_reply_{id}.is_ok = true; mg_reply_{id}.val = mg_list_u8_new(mg_raw_{id}, mg_got_{id}, false, {file_sym}, INT64_C({line})); "
                    );
                } else {
                    let _ = write!(
                        init,
                        "mg_slhdr_u8 *mg_hdr_{id} = mg_slhdr_u8_alloc(mg_got_{id}); memcpy(mg_hdr_{id}->data, mg_raw_{id}, (size_t)mg_got_{id}); free(mg_raw_{id}); mg_reply_{id}.is_ok = true; mg_reply_{id}.val = (mg_slice_u8){{ mg_hdr_{id}->data, mg_got_{id}, mg_hdr_{id} }}; "
                    );
                }
                init.push_str("} ");
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "http_client_close" => {
                ctx.uses_net.set(true);
                let (handle, _) = emit_expr(&args[0], f, ctx, next_id);
                (format!("mg_net_http_client_close((int64_t)({handle}))"), CType::Void)
            }
            "json_valid" => {
                ctx.uses_json.set(true);
                let mut init = String::new();
                let (s, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                (sequence(init, format!("mg_json_valid({s})")), CType::Bool)
            }
            "json_escape" => {
                ctx.uses_json.set(true);
                let mut init = String::new();
                let (s, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                (sequence(init, format!("mg_json_escape({s})")), CType::Str)
            }
            "json_parse_str" => {
                ctx.uses_json.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (raw, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let _ = write!(
                    init,
                    "const char *mg_err_{id} = mg_json_parse_str({raw}, &mg_reply_{id}.val); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "json_encode" => {
                let id = *next_id;
                *next_id += 1;
                let buf = format!("mg_jenc_{id}");
                let mut init = format!("mg_strbuf {buf} __attribute__((cleanup(mg_strbuf_drop_inline))) = {{0}}; ");
                let (val, ty) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                init.push_str(&json_codec::encode_call(ctx, &ty, &val, &buf));
                (sequence(init, format!("mg_strbuf_take_str(&{buf})")), CType::Str)
            }
            "json_decode" => {
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let CType::Result(ref ok_ty, _) = ty else { panic!("expected Result in json_decode") };
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (text, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let err_var = format!("mg_jerr_{id}");
                init.push_str(&json_codec::decode_call(
                    ctx,
                    ok_ty,
                    &text,
                    &format!("&mg_reply_{id}.val"),
                    &err_var,
                ));
                let _ = write!(
                    init,
                    "mg_reply_{id}.is_ok = {err_var}_ok; if (!{err_var}_ok) mg_reply_{id}.err = {err_var}_jd.err; "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "json_get_str" | "json_get_i64" | "json_get_bool" | "json_get_raw" => {
                ctx.uses_json.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (obj, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (key, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                let _ = write!(
                    init,
                    "const char *mg_err_{id} = mg_{name}({obj}, {key}, &mg_reply_{id}.val); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "json_array_items" => {
                ctx.uses_json.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let empty = ctx.slice(&CType::Str, "NULL", "0", false);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (arr, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let _ = write!(
                    init,
                    "mg_str *mg_raw_{id} = NULL; int64_t mg_len_{id} = 0; const char *mg_err_{id} = mg_json_array_items_raw({arr}, &mg_raw_{id}, &mg_len_{id}); if (mg_err_{id}) {{ mg_reply_{id}.is_ok = false; mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); }} else if (mg_len_{id} == 0) {{ free(mg_raw_{id}); mg_reply_{id}.is_ok = true; mg_reply_{id}.val = {empty}; }} else {{ "
                );
                if ctx.growing.contains(&CType::Str) {
                    let _ = write!(
                        init,
                        "mg_reply_{id}.is_ok = true; mg_reply_{id}.val = mg_list_str_new(mg_raw_{id}, mg_len_{id}, false, \"<runtime>\", INT64_C(0)); "
                    );
                } else {
                    let _ = write!(
                        init,
                        "mg_slhdr_str *mg_hdr_{id} = mg_slhdr_str_alloc(mg_len_{id}); memcpy(mg_hdr_{id}->data, mg_raw_{id}, (size_t)mg_len_{id} * sizeof(mg_str)); free(mg_raw_{id}); mg_reply_{id}.is_ok = true; mg_reply_{id}.val = (mg_slice_str){{ mg_hdr_{id}->data, mg_len_{id}, mg_hdr_{id} }}; "
                    );
                }
                init.push_str("} ");
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "sha256_bytes" | "sha512_bytes" => {
                ctx.uses_crypto.set(true);
                let (len, hash) = if name == "sha512_bytes" { (64, "mg_sha512_raw") } else { (32, "mg_sha256_raw") };
                let id = *next_id;
                *next_id += 1;
                let mut init = String::new();
                let (b, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let (bptr, blen) = if ctx.growing.contains(&CType::U8) {
                    (format!("({b}.shared ? {b}.shared->data : NULL)"), format!("({b}.shared ? {b}.shared->len : 0)"))
                } else {
                    (format!("{b}.data"), format!("{b}.len"))
                };
                if ctx.growing.contains(&CType::U8) {
                    let file_sym = ctx.file_sym(f);
                    let line = e.line;
                    let _ = write!(
                        init,
                        "uint8_t *mg_dig_{id} = (uint8_t *)malloc({len}u); if (__builtin_expect(!mg_dig_{id}, 0)) mg_panic_at({file_sym}, INT64_C({line}), \"out of memory\"); {hash}({bptr}, {blen}, mg_dig_{id}); mg_slice_u8 mg_bs_{id} = mg_list_u8_new(mg_dig_{id}, INT64_C({len}), false, {file_sym}, INT64_C({line})); "
                    );
                } else {
                    let _ = write!(
                        init,
                        "mg_slhdr_u8 *mg_hdr_{id} = mg_slhdr_u8_alloc(INT64_C({len})); {hash}({bptr}, {blen}, mg_hdr_{id}->data); mg_slice_u8 mg_bs_{id} = (mg_slice_u8){{ mg_hdr_{id}->data, INT64_C({len}), mg_hdr_{id} }}; "
                    );
                }
                (sequence(init, format!("mg_bs_{id}")), CType::Slice(Box::new(CType::U8)))
            }
            "sha256_hex" | "sha512_hex" => {
                ctx.uses_crypto.set(true);
                let mut init = String::new();
                let (s, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                (sequence(init, format!("mg_{name}_str({s})")), CType::Str)
            }
            "argon2id_hash" | "argon2id_hash_ex" | "argon2id_verify" => {
                ctx.uses_crypto.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let values: Vec<_> = args.iter().map(|arg| emit_borrowed(arg, f, ctx, &mut init, next_id, true).0).collect();
                let growing = ctx.growing.contains(&CType::U8);
                let byte_args = |index: usize| {
                    let value = &values[index];
                    if growing {
                        format!("({value}.shared ? {value}.shared->data : NULL), ({value}.shared ? {value}.shared->len : 0)")
                    } else {
                        format!("{value}.data, {value}.len")
                    }
                };
                let password = &values[0];
                let salt = byte_args(1);
                let extended = name == "argon2id_hash_ex";
                let cost = if extended { 4 } else { 2 };
                let [memory, passes, lanes, output] = &values[cost..] else { unreachable!() };
                let tail = format!("{memory}, {passes}, {lanes}");
                let call = if name == "argon2id_verify" {
                    let expected = byte_args(cost + 3);
                    format!("mg_argon2id_verify_raw({password}, {salt}, {tail}, {expected}, &mg_reply_{id}.val)")
                } else {
                    let _ = write!(init, "uint8_t *mg_tag_{id} = NULL; ");
                    let secret_and_ad = if extended { format!("{}, {}", byte_args(2), byte_args(3)) } else { "NULL, 0, NULL, 0".into() };
                    format!("mg_argon2id_hash_raw({password}, {salt}, {secret_and_ad}, {tail}, {output}, &mg_tag_{id})")
                };
                let _ = write!(init, "const char *mg_err_{id} = {call}; mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); ");
                if name != "argon2id_verify" {
                    if growing {
                        let file = ctx.file_sym(f);
                        let line = e.line;
                        let _ = write!(init, "else mg_reply_{id}.val = mg_list_u8_new(mg_tag_{id}, {output}, false, {file}, INT64_C({line})); ");
                    } else {
                        let _ = write!(init, "else {{ mg_slhdr_u8 *mg_hdr_{id} = mg_slhdr_u8_alloc({output}); memcpy(mg_hdr_{id}->data, mg_tag_{id}, (size_t)({output})); free(mg_tag_{id}); mg_reply_{id}.val = (mg_slice_u8){{ mg_hdr_{id}->data, {output}, mg_hdr_{id} }}; }} ");
                    }
                }
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "hmac_sha256" => {
                ctx.uses_crypto.set(true);
                let id = *next_id;
                *next_id += 1;
                let mut init = String::new();
                let (k, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (m, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                let (kptr, klen, mptr, mlen) = if ctx.growing.contains(&CType::U8) {
                    (
                        format!("({k}.shared ? {k}.shared->data : NULL)"),
                        format!("({k}.shared ? {k}.shared->len : 0)"),
                        format!("({m}.shared ? {m}.shared->data : NULL)"),
                        format!("({m}.shared ? {m}.shared->len : 0)"),
                    )
                } else {
                    (format!("{k}.data"), format!("{k}.len"), format!("{m}.data"), format!("{m}.len"))
                };
                if ctx.growing.contains(&CType::U8) {
                    let file_sym = ctx.file_sym(f);
                    let line = e.line;
                    let _ = write!(
                        init,
                        "uint8_t *mg_mac_{id} = (uint8_t *)malloc(32u); if (__builtin_expect(!mg_mac_{id}, 0)) mg_panic_at({file_sym}, INT64_C({line}), \"out of memory\"); mg_hmac_sha256_raw({kptr}, {klen}, {mptr}, {mlen}, mg_mac_{id}); mg_slice_u8 mg_bs_{id} = mg_list_u8_new(mg_mac_{id}, INT64_C(32), false, {file_sym}, INT64_C({line})); "
                    );
                } else {
                    let _ = write!(
                        init,
                        "mg_slhdr_u8 *mg_hdr_{id} = mg_slhdr_u8_alloc(INT64_C(32)); mg_hmac_sha256_raw({kptr}, {klen}, {mptr}, {mlen}, mg_hdr_{id}->data); mg_slice_u8 mg_bs_{id} = (mg_slice_u8){{ mg_hdr_{id}->data, INT64_C(32), mg_hdr_{id} }}; "
                    );
                }
                (sequence(init, format!("mg_bs_{id}")), CType::Slice(Box::new(CType::U8)))
            }
            "hmac_sha256_hex" => {
                ctx.uses_crypto.set(true);
                let mut init = String::new();
                let (k, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (m, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                (sequence(init, format!("mg_hmac_sha256_hex_str({k}, {m})")), CType::Str)
            }
            "const_time_eq" => {
                ctx.uses_crypto.set(true);
                let mut init = String::new();
                let (a, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (b, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                (sequence(init, format!("mg_const_time_eq({a}, {b})")), CType::Bool)
            }
            "ed25519_public_key" => {
                ctx.uses_crypto.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (seed, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let (sptr, slen) = if ctx.growing.contains(&CType::U8) {
                    (format!("({seed}.shared ? {seed}.shared->data : NULL)"), format!("({seed}.shared ? {seed}.shared->len : 0)"))
                } else {
                    (format!("{seed}.data"), format!("{seed}.len"))
                };
                if ctx.growing.contains(&CType::U8) {
                    let file_sym = ctx.file_sym(f);
                    let line = e.line;
                    let _ = write!(
                        init,
                        "uint8_t *mg_pk_{id} = (uint8_t *)malloc(32u); if (__builtin_expect(!mg_pk_{id}, 0)) mg_panic(\"out of memory\"); const char *mg_err_{id} = mg_ed25519_public_key_raw({sptr}, {slen}, mg_pk_{id}); if (mg_err_{id}) {{ free(mg_pk_{id}); mg_reply_{id}.is_ok = false; mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); }} else {{ mg_reply_{id}.is_ok = true; mg_reply_{id}.val = mg_list_u8_new(mg_pk_{id}, INT64_C(32), false, {file_sym}, INT64_C({line})); }} "
                    );
                } else {
                    let _ = write!(
                        init,
                        "mg_slhdr_u8 *mg_hdr_{id} = mg_slhdr_u8_alloc(INT64_C(32)); const char *mg_err_{id} = mg_ed25519_public_key_raw({sptr}, {slen}, mg_hdr_{id}->data); if (mg_err_{id}) {{ free(mg_hdr_{id}); mg_reply_{id}.is_ok = false; mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); }} else {{ mg_reply_{id}.is_ok = true; mg_reply_{id}.val = (mg_slice_u8){{ mg_hdr_{id}->data, INT64_C(32), mg_hdr_{id} }}; }} "
                    );
                }
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "ed25519_sign" => {
                ctx.uses_crypto.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (seed, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (msg, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                let (sptr, slen, mptr, mlen) = if ctx.growing.contains(&CType::U8) {
                    (
                        format!("({seed}.shared ? {seed}.shared->data : NULL)"),
                        format!("({seed}.shared ? {seed}.shared->len : 0)"),
                        format!("({msg}.shared ? {msg}.shared->data : NULL)"),
                        format!("({msg}.shared ? {msg}.shared->len : 0)"),
                    )
                } else {
                    (format!("{seed}.data"), format!("{seed}.len"), format!("{msg}.data"), format!("{msg}.len"))
                };
                if ctx.growing.contains(&CType::U8) {
                    let file_sym = ctx.file_sym(f);
                    let line = e.line;
                    let _ = write!(
                        init,
                        "uint8_t *mg_sg_{id} = (uint8_t *)malloc(64u); if (__builtin_expect(!mg_sg_{id}, 0)) mg_panic(\"out of memory\"); const char *mg_err_{id} = mg_ed25519_sign_raw({sptr}, {slen}, {mptr}, {mlen}, mg_sg_{id}); if (mg_err_{id}) {{ free(mg_sg_{id}); mg_reply_{id}.is_ok = false; mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); }} else {{ mg_reply_{id}.is_ok = true; mg_reply_{id}.val = mg_list_u8_new(mg_sg_{id}, INT64_C(64), false, {file_sym}, INT64_C({line})); }} "
                    );
                } else {
                    let _ = write!(
                        init,
                        "mg_slhdr_u8 *mg_hdr_{id} = mg_slhdr_u8_alloc(INT64_C(64)); const char *mg_err_{id} = mg_ed25519_sign_raw({sptr}, {slen}, {mptr}, {mlen}, mg_hdr_{id}->data); if (mg_err_{id}) {{ free(mg_hdr_{id}); mg_reply_{id}.is_ok = false; mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); }} else {{ mg_reply_{id}.is_ok = true; mg_reply_{id}.val = (mg_slice_u8){{ mg_hdr_{id}->data, INT64_C(64), mg_hdr_{id} }}; }} "
                    );
                }
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "ed25519_verify" => {
                ctx.uses_crypto.set(true);
                let mut init = String::new();
                let (pk, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (msg, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, true);
                let (sig, _) = emit_borrowed(&args[2], f, ctx, &mut init, next_id, false);
                let (pptr, plen, mptr, mlen, sptr, slen) = if ctx.growing.contains(&CType::U8) {
                    (
                        format!("({pk}.shared ? {pk}.shared->data : NULL)"),
                        format!("({pk}.shared ? {pk}.shared->len : 0)"),
                        format!("({msg}.shared ? {msg}.shared->data : NULL)"),
                        format!("({msg}.shared ? {msg}.shared->len : 0)"),
                        format!("({sig}.shared ? {sig}.shared->data : NULL)"),
                        format!("({sig}.shared ? {sig}.shared->len : 0)"),
                    )
                } else {
                    (
                        format!("{pk}.data"),
                        format!("{pk}.len"),
                        format!("{msg}.data"),
                        format!("{msg}.len"),
                        format!("{sig}.data"),
                        format!("{sig}.len"),
                    )
                };
                (sequence(init, format!("mg_ed25519_verify_raw({pptr}, {plen}, {mptr}, {mlen}, {sptr}, {slen})")), CType::Bool)
            }
            "hex_encode" | "base64_encode" | "base64url_encode" => {
                ctx.uses_crypto.set(true);
                let mut init = String::new();
                let (b, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let (bptr, blen) = if ctx.growing.contains(&CType::U8) {
                    (format!("({b}.shared ? {b}.shared->data : NULL)"), format!("({b}.shared ? {b}.shared->len : 0)"))
                } else {
                    (format!("{b}.data"), format!("{b}.len"))
                };
                let call = match name.as_str() {
                    "hex_encode" => format!("mg_hex_encode_raw({bptr}, {blen})"),
                    "base64_encode" => format!("mg_base64_encode_raw({bptr}, {blen}, false)"),
                    _ => format!("mg_base64_encode_raw({bptr}, {blen}, true)"),
                };
                (sequence(init, call), CType::Str)
            }
            "hex_decode" | "base64_decode" | "base64url_decode" => {
                ctx.uses_crypto.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (s, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let empty = ctx.slice(&CType::U8, "NULL", "0", false);
                let cfn = match name.as_str() {
                    "hex_decode" => "mg_hex_decode_raw",
                    "base64_decode" => "mg_base64_decode_raw",
                    _ => "mg_base64url_decode_raw",
                };
                let _ = write!(
                    init,
                    "uint8_t *mg_raw_{id} = NULL; int64_t mg_got_{id} = 0; const char *mg_err_{id} = {cfn}({s}, &mg_raw_{id}, &mg_got_{id}); if (mg_err_{id}) {{ mg_reply_{id}.is_ok = false; mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); }} else if (mg_got_{id} == 0) {{ free(mg_raw_{id}); mg_reply_{id}.is_ok = true; mg_reply_{id}.val = {empty}; }} else {{ "
                );
                if ctx.growing.contains(&CType::U8) {
                    let file_sym = ctx.file_sym(f);
                    let line = e.line;
                    let _ = write!(
                        init,
                        "mg_reply_{id}.is_ok = true; mg_reply_{id}.val = mg_list_u8_new(mg_raw_{id}, mg_got_{id}, false, {file_sym}, INT64_C({line})); "
                    );
                } else {
                    let _ = write!(
                        init,
                        "mg_slhdr_u8 *mg_hdr_{id} = mg_slhdr_u8_alloc(mg_got_{id}); memcpy(mg_hdr_{id}->data, mg_raw_{id}, (size_t)mg_got_{id}); free(mg_raw_{id}); mg_reply_{id}.is_ok = true; mg_reply_{id}.val = (mg_slice_u8){{ mg_hdr_{id}->data, mg_got_{id}, mg_hdr_{id} }}; "
                    );
                }
                init.push_str("} ");
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "url_encode" => {
                ctx.uses_crypto.set(true);
                let mut init = String::new();
                let (s, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                (sequence(init, format!("mg_url_encode_str({s})")), CType::Str)
            }
            "url_decode" => {
                ctx.uses_crypto.set(true);
                ctx.uses_utf8.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (s, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let _ = write!(
                    init,
                    "const char *mg_err_{id} = mg_url_decode_str({s}, &mg_reply_{id}.val); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "rand_bytes" => {
                ctx.uses_sysops.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (n, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let empty = ctx.slice(&CType::U8, "NULL", "0", false);
                let _ = write!(
                    init,
                    "uint8_t *mg_raw_{id} = NULL; int64_t mg_got_{id} = 0; const char *mg_err_{id} = mg_rand_bytes_raw((int64_t)({n}), &mg_raw_{id}, &mg_got_{id}); if (mg_err_{id}) {{ mg_reply_{id}.is_ok = false; mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); }} else if (mg_got_{id} == 0) {{ free(mg_raw_{id}); mg_reply_{id}.is_ok = true; mg_reply_{id}.val = {empty}; }} else {{ "
                );
                if ctx.growing.contains(&CType::U8) {
                    let file_sym = ctx.file_sym(f);
                    let line = e.line;
                    let _ = write!(
                        init,
                        "mg_reply_{id}.is_ok = true; mg_reply_{id}.val = mg_list_u8_new(mg_raw_{id}, mg_got_{id}, false, {file_sym}, INT64_C({line})); "
                    );
                } else {
                    let _ = write!(
                        init,
                        "mg_slhdr_u8 *mg_hdr_{id} = mg_slhdr_u8_alloc(mg_got_{id}); memcpy(mg_hdr_{id}->data, mg_raw_{id}, (size_t)mg_got_{id}); free(mg_raw_{id}); mg_reply_{id}.is_ok = true; mg_reply_{id}.val = (mg_slice_u8){{ mg_hdr_{id}->data, mg_got_{id}, mg_hdr_{id} }}; "
                    );
                }
                init.push_str("} ");
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "rand_u64" => {
                ctx.uses_sysops.set(true);
                ("mg_rand_u64()".into(), CType::U64)
            }
            "fs_mkdir_all" => {
                ctx.uses_sysops.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (p, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let _ = write!(
                    init,
                    "const char *mg_err_{id} = mg_fs_mkdir_all({p}); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); else mg_reply_{id}.val = true; "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "fs_list_dir" => {
                ctx.uses_sysops.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let empty = ctx.slice(&CType::Str, "NULL", "0", false);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (p, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let _ = write!(
                    init,
                    "mg_str *mg_raw_{id} = NULL; int64_t mg_len_{id} = 0; const char *mg_err_{id} = mg_fs_list_dir_raw({p}, &mg_raw_{id}, &mg_len_{id}); if (mg_err_{id}) {{ mg_reply_{id}.is_ok = false; mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); }} else if (mg_len_{id} == 0) {{ free(mg_raw_{id}); mg_reply_{id}.is_ok = true; mg_reply_{id}.val = {empty}; }} else {{ "
                );
                if ctx.growing.contains(&CType::Str) {
                    let _ = write!(
                        init,
                        "mg_reply_{id}.is_ok = true; mg_reply_{id}.val = mg_list_str_new(mg_raw_{id}, mg_len_{id}, false, \"<runtime>\", INT64_C(0)); "
                    );
                } else {
                    let _ = write!(
                        init,
                        "mg_slhdr_str *mg_hdr_{id} = mg_slhdr_str_alloc(mg_len_{id}); memcpy(mg_hdr_{id}->data, mg_raw_{id}, (size_t)mg_len_{id} * sizeof(mg_str)); free(mg_raw_{id}); mg_reply_{id}.is_ok = true; mg_reply_{id}.val = (mg_slice_str){{ mg_hdr_{id}->data, mg_len_{id}, mg_hdr_{id} }}; "
                    );
                }
                init.push_str("} ");
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "fs_is_dir" => {
                ctx.uses_sysops.set(true);
                let mut init = String::new();
                let (p, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                (sequence(init, format!("mg_fs_is_dir({p})")), CType::Bool)
            }
            "fs_stat_size" => {
                ctx.uses_sysops.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (p, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                let _ = write!(
                    init,
                    "const char *mg_err_{id} = mg_fs_stat_size({p}, &mg_reply_{id}.val); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "fs_chmod" => {
                ctx.uses_sysops.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (p, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (mode, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                let _ = write!(
                    init,
                    "const char *mg_err_{id} = mg_fs_chmod({p}, (int64_t)({mode})); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); else mg_reply_{id}.val = true; "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "fs_create_private" | "fs_write_atomic" => {
                ctx.uses_sysops.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (p, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (buf, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, false);
                let (bptr, blen) = if ctx.growing.contains(&CType::U8) {
                    (format!("({buf}.shared ? {buf}.shared->data : NULL)"), format!("({buf}.shared ? {buf}.shared->len : 0)"))
                } else {
                    (format!("{buf}.data"), format!("{buf}.len"))
                };
                let _ = write!(
                    init,
                    "const char *mg_err_{id} = mg_{name}({p}, {bptr}, {blen}, &mg_reply_{id}.val); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "exec_run" => {
                ctx.uses_sysops.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (cmd, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (argv, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, true);
                let (sin, _) = emit_borrowed(&args[2], f, ctx, &mut init, next_id, true);
                let (tms, _) = emit_borrowed(&args[3], f, ctx, &mut init, next_id, false);
                let (aptr, alen) = if ctx.growing.contains(&CType::Str) {
                    (format!("({argv}.shared ? {argv}.shared->data : NULL)"), format!("({argv}.shared ? {argv}.shared->len : 0)"))
                } else {
                    (format!("{argv}.data"), format!("{argv}.len"))
                };
                let _ = write!(
                    init,
                    "const char *mg_err_{id} = mg_exec_run_raw({cmd}, {aptr}, {alen}, {sin}, (int64_t)({tms}), &mg_reply_{id}.val.mg_f_0, &mg_reply_{id}.val.mg_f_1, &mg_reply_{id}.val.mg_f_2); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "exec_run_ex" | "exec_run_ctx" => {
                ctx.uses_sysops.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let context = if name == "exec_run_ctx" {
                    Some(emit_borrowed(&args[0], f, ctx, &mut init, next_id, true).0)
                } else {
                    None
                };
                let offset = usize::from(context.is_some());
                let (cmd, _) = emit_borrowed(&args[offset], f, ctx, &mut init, next_id, true);
                let (argv, _) = emit_borrowed(&args[offset + 1], f, ctx, &mut init, next_id, true);
                let (cwd, _) = emit_borrowed(&args[offset + 2], f, ctx, &mut init, next_id, true);
                let (emap, _) = emit_borrowed(&args[offset + 3], f, ctx, &mut init, next_id, true);
                let (sin, _) = emit_borrowed(&args[offset + 4], f, ctx, &mut init, next_id, true);
                let (aptr, alen) = if ctx.growing.contains(&CType::Str) {
                    (format!("({argv}.shared ? {argv}.shared->data : NULL)"), format!("({argv}.shared ? {argv}.shared->len : 0)"))
                } else {
                    (format!("{argv}.data"), format!("{argv}.len"))
                };
                let process_args = format!("{cmd}, {aptr}, {alen}, {cwd}, mg_ek_{id}, mg_ev_{id}, mg_ep_{id}, {sin}");
                let output_args = format!("&mg_reply_{id}.val.mg_f_0, &mg_reply_{id}.val.mg_f_1, &mg_reply_{id}.val.mg_f_2");
                let call = if let Some(context) = context {
                    format!("mg_exec_run_ctx_raw({context}, {process_args}, {output_args})")
                } else {
                    let (timeout, _) = emit_borrowed(&args[5], f, ctx, &mut init, next_id, false);
                    format!("mg_exec_run_ex_raw({process_args}, (int64_t)({timeout}), {output_args})")
                };
                let _ = write!(
                    init,
                    "int64_t mg_ec_{id} = {emap} ? (int64_t)({emap}->len) : 0; mg_str *mg_ek_{id} = mg_ec_{id} > 0 ? (mg_str *)malloc((size_t)mg_ec_{id} * sizeof(mg_str)) : NULL; mg_str *mg_ev_{id} = mg_ec_{id} > 0 ? (mg_str *)malloc((size_t)mg_ec_{id} * sizeof(mg_str)) : NULL; if (mg_ec_{id} > 0 && (!mg_ek_{id} || !mg_ev_{id})) mg_panic(\"out of memory\"); int64_t mg_ep_{id} = 0; if ({emap}) {{ for (uint32_t mg_ei_{id} = 0; mg_ei_{id} < {emap}->cap; ++mg_ei_{id}) {{ if ({emap}->ctrl[mg_ei_{id}] < 0x80u) {{ mg_ek_{id}[mg_ep_{id}] = {emap}->keys[mg_ei_{id}]; mg_ev_{id}[mg_ep_{id}] = {emap}->vals[mg_ei_{id}]; mg_ep_{id}++; }} }} }} const char *mg_err_{id} = {call}; free(mg_ek_{id}); free(mg_ev_{id}); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "exec_spawn" => {
                ctx.uses_sysops.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (cmd, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (argv, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, true);
                let (cwd, _) = emit_borrowed(&args[2], f, ctx, &mut init, next_id, true);
                let (emap, _) = emit_borrowed(&args[3], f, ctx, &mut init, next_id, true);
                let (cenv, _) = emit_borrowed(&args[4], f, ctx, &mut init, next_id, true);
                let (sin, _) = emit_borrowed(&args[5], f, ctx, &mut init, next_id, false);
                let (aptr, alen) = if ctx.growing.contains(&CType::Str) {
                    (format!("({argv}.shared ? {argv}.shared->data : NULL)"), format!("({argv}.shared ? {argv}.shared->len : 0)"))
                } else {
                    (format!("{argv}.data"), format!("{argv}.len"))
                };
                let _ = write!(
                    init,
                    "int64_t mg_ec_{id} = {emap} ? (int64_t)({emap}->len) : 0; mg_str *mg_ek_{id} = mg_ec_{id} > 0 ? (mg_str *)malloc((size_t)mg_ec_{id} * sizeof(mg_str)) : NULL; mg_str *mg_ev_{id} = mg_ec_{id} > 0 ? (mg_str *)malloc((size_t)mg_ec_{id} * sizeof(mg_str)) : NULL; if (mg_ec_{id} > 0 && (!mg_ek_{id} || !mg_ev_{id})) mg_panic(\"out of memory\"); int64_t mg_ep_{id} = 0; if ({emap}) {{ for (uint32_t mg_ei_{id} = 0; mg_ei_{id} < {emap}->cap; ++mg_ei_{id}) {{ if ({emap}->ctrl[mg_ei_{id}] < 0x80u) {{ mg_ek_{id}[mg_ep_{id}] = {emap}->keys[mg_ei_{id}]; mg_ev_{id}[mg_ep_{id}] = {emap}->vals[mg_ei_{id}]; mg_ep_{id}++; }} }} }} const char *mg_err_{id} = mg_exec_spawn_raw({cmd}, {aptr}, {alen}, {cwd}, mg_ek_{id}, mg_ev_{id}, mg_ep_{id}, (bool)({cenv}), {sin}, &mg_reply_{id}.val); free(mg_ek_{id}); free(mg_ev_{id}); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "exec_kill" => {
                ctx.uses_sysops.set(true);
                let (h, _) = emit_expr(&args[0], f, ctx, next_id);
                (format!("mg_exec_kill((int64_t)({h}))"), CType::Bool)
            }
            "proc_exec_kill" => {
                ctx.uses_sysops.set(true);
                let (handle, _) = emit_expr(&args[0], f, ctx, next_id);
                let ty = CType::from_mir(&e.ty);
                (format!("({}){{ .is_ok = true, .val = mg_proc_exec_kill({handle}) }}", ty.c_decl()), ty)
            }
            "exec_wait" => {
                ctx.uses_sysops.set(true);
                let id = *next_id;
                *next_id += 1;
                let ty = CType::from_mir(&e.ty);
                let mut init = format!("{} mg_reply_{id} = {{ 0 }}; ", ty.c_decl());
                let (h, _) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, true);
                let (tms, _) = emit_borrowed(&args[1], f, ctx, &mut init, next_id, true);
                let (mb, _) = emit_borrowed(&args[2], f, ctx, &mut init, next_id, false);
                let _ = write!(
                    init,
                    "const char *mg_err_{id} = mg_exec_wait_raw((int64_t)({h}), (int64_t)({tms}), (int64_t)({mb}), &mg_reply_{id}.val.mg_f_0, &mg_reply_{id}.val.mg_f_1, &mg_reply_{id}.val.mg_f_2); mg_reply_{id}.is_ok = !mg_err_{id}; if (mg_err_{id}) mg_reply_{id}.err = mg_str_from_cstr(mg_err_{id}); "
                );
                (sequence(init, format!("mg_reply_{id}")), ty)
            }
            "consume" => {
                if args.is_empty() {
                    ("((void)0)".into(), CType::Void)
                } else {
                    let mut init = String::new();
                    for (i, arg) in args.iter().enumerate() {
                        let (a, _) = emit_borrowed(arg, f, ctx, &mut init, next_id, i + 1 < args.len());
                        let _ = write!(init, "(void)({a}); ");
                    }
                    (sequence(init, "((void)0)".into()), CType::Void)
                }
            }
            "black_box" => {
                let (a, aty) = emit_expr(&args[0], f, ctx, next_id);
                let sfx = aty.suffix();
                (format!("mg_black_box{sfx}({a})"), aty)
            }
            "is_some" | "is_none" | "is_ok" | "is_err" => {
                let mut init = String::new();
                let (a, aty) = emit_borrowed(&args[0], f, ctx, &mut init, next_id, false);
                if is_nullable_option(&aty) {
                    let cmp = if matches!(name.as_str(), "is_none" | "is_err") { "==" } else { "!=" };
                    return (sequence(init, format!("(({a}) {cmp} NULL)")), CType::Bool);
                }
                let tag = if matches!(name.as_str(), "is_ok" | "is_err") { "is_ok" } else { "is_some" };
                let negate = if matches!(name.as_str(), "is_none" | "is_err") { "!" } else { "" };
                (sequence(init, format!("({negate}({a}).{tag})")), CType::Bool)
            }
            _ => match CommandOp::lookup(name) {
                Some(op) => emit_command(op, name, args, f, ctx, next_id),
                None => ("INT64_C(0)".into(), CType::I64),
            },
        },
        _ => ("INT64_C(0)".into(), CType::I64),
    }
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
            MirStmt::Match { arms, .. } => {
                if !arms.is_empty() && arms.iter().all(|a| stmts_always_return(&a.body)) {
                    return true;
                }
            }
            MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } | MirStmt::LockScope { body, .. } => {
                if stmts_always_return(body) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn emit_stmts(
    stmts: &[MirStmt],
    f: &MirFunc,
    ctx: &CEmitCtx,
    borrowed_params: &HashSet<usize>,
    active_scope: Option<&str>,
    indent: usize,
    next_id: &mut usize,
    out: &mut String,
) {
    let pad = " ".repeat(indent);
    for s in stmts {
        if let Some(reservations) = ctx.moves.borrow().reserve_before.get(&(s as *const MirStmt)) {
            for r in reservations {
                let m = r.elem.mangle();
                let _ = writeln!(out, "{pad}mg_slhdr_{m} *mg_reserved_{} = mg_slhdr_{m}_reserve(INT64_C({}));", r.local, r.len);
            }
        }
        match s {
            MirStmt::Assign { dst, is_decl, expr } => {
                if !*is_decl && CType::from_mir(&f.locals[*dst].ty) == CType::Str {
                    if let Some(parts) = rc::collect_self_append(*dst, expr) {
                        let addr = emit_place_addr(&MirPlace::Local(*dst), f, ctx, next_id);
                        let stage_all = parts.len() > 1
                            && parts[1..].iter().any(|p| rc::expr_reads_local(p, *dst));
                        if stage_all {
                            let mut init = String::new();
                            let mut vals = Vec::with_capacity(parts.len());
                            for p in parts {
                                let (v, _) = emit_borrowed(p, f, ctx, &mut init, next_id, true);
                                vals.push(v);
                            }
                            let _ = writeln!(out, "{pad}{{");
                            let _ = writeln!(out, "{pad}    {init}");
                            for v in vals {
                                let _ = writeln!(out, "{pad}    mg_str_append_inplace({addr}, {v});");
                            }
                            let _ = writeln!(out, "{pad}}}");
                        } else {
                            for p in parts {
                                let mut init = String::new();
                                let (v, _) = emit_borrowed(p, f, ctx, &mut init, next_id, false);
                                if init.is_empty() {
                                    let _ = writeln!(out, "{pad}mg_str_append_inplace({addr}, {v});");
                                } else {
                                    let _ = writeln!(out, "{pad}{{ {init}mg_str_append_inplace({addr}, {v}); }}");
                                }
                            }
                        }
                        continue;
                    }
                }
                let (es, ty) = if matches!(&expr.kind, MirExprKind::Intrinsic { name, .. } if name == "map_new") {
                    let dst_ty = CType::from_mir(&f.locals[*dst].ty);
                    if let CType::Map(ref k, ref v) = dst_ty {
                        (format!("mg_map_new_{}_{}()", k.mangle(), v.mangle()), dst_ty)
                    } else {
                        emit_expr(expr, f, ctx, next_id)
                    }
                } else if matches!(&expr.kind, MirExprKind::Intrinsic { name, .. } if name == "set_new") {
                    let dst_ty = CType::from_mir(&f.locals[*dst].ty);
                    if let CType::Set(ref k) = dst_ty {
                        (format!("mg_set_new_{}()", k.mangle()), dst_ty)
                    } else {
                        emit_expr(expr, f, ctx, next_id)
                    }
                } else if matches!(&expr.kind, MirExprKind::Intrinsic { name, .. } if name == "table_new") {
                    let dst_ty = CType::from_mir(&f.locals[*dst].ty);
                    if let CType::Table(ref elem) = dst_ty {
                        (format!("mg_table_new_{}()", elem.mangle()), dst_ty)
                    } else {
                        emit_expr(expr, f, ctx, next_id)
                    }
                } else if let MirExprKind::Intrinsic { name, args } = &expr.kind
                    && name == "chan"
                {
                    let dst_ty = CType::from_mir(&f.locals[*dst].ty);
                    if let CType::Chan(ref elem) = dst_ty {
                        let (cap, _) = emit_expr(&args[0], f, ctx, next_id);
                        let file = ctx.file_sym(f);
                        let line = expr.line;
                        (
                            format!("mg_chan_new_{}((int64_t)({cap}), {file}, INT64_C({line}))", elem.mangle()),
                            dst_ty,
                        )
                    } else {
                        emit_expr(expr, f, ctx, next_id)
                    }
                } else {
                    let defer_flag = if !*is_decl
                        && matches!(&expr.kind, MirExprKind::Intrinsic { name, .. } if simd::is_float_simd_arith(name))
                    {
                        ctx.defer_simd_locals.borrow().get(dst).cloned()
                    } else {
                        None
                    };
                    let prev_raw_simd = ctx.raw_float_simd.get();
                    if defer_flag.is_some() {
                        ctx.raw_float_simd.set(true);
                    }
                    let res = emit_expr(expr, f, ctx, next_id);
                    ctx.raw_float_simd.set(prev_raw_simd);
                    res
                };
                let defer_flag = if !*is_decl
                    && matches!(&expr.kind, MirExprKind::Intrinsic { name, .. } if simd::is_float_simd_arith(name))
                {
                    ctx.defer_simd_locals.borrow().get(dst).cloned()
                } else {
                    None
                };
                if *is_decl {
                    let decl_ty = ty.c_decl();
                    let attr = if ctx.moves.borrow().no_cleanup.contains(dst) {
                        String::new()
                    } else {
                        ctx.drop_attr(&ty)
                    };
                    let _ = writeln!(out, "{pad}{decl_ty} mg_l_{dst}{attr} = {es};");
                } else {
                    let lval = emit_place_lval(&MirPlace::Local(*dst), f, ctx, next_id);
                    let dst_ty = CType::from_mir(&f.locals[*dst].ty);
                    if ctx.needs_rc(&dst_ty) {
                        let id = *next_id;
                        *next_id += 1;
                        let decl_ty = dst_ty.c_decl();
                        let rel = ctx.release_stmt(&dst_ty, &lval);
                        let _ = writeln!(out, "{pad}{{ {decl_ty} mg_nv_{id} = {es}; {rel}{lval} = mg_nv_{id}; }}");
                    } else {
                        let _ = writeln!(out, "{pad}{lval} = {es};");
                    }
                    if let Some(flag) = defer_flag {
                        let _ = writeln!(out, "{pad}{flag} = true;");
                    }
                }
            }
            MirStmt::PlaceSet { place, val } => {
                let (vs, vty) = emit_expr(val, f, ctx, next_id);
                let lval = emit_place_lval(place, f, ctx, next_id);
                if ctx.needs_rc(&vty) {
                    let id = *next_id;
                    *next_id += 1;
                    let decl_ty = vty.c_decl();
                    let rel = ctx.release_stmt(&vty, &format!("(*mg_fp_{id})"));
                    let _ = writeln!(out, "{pad}{{ {decl_ty} mg_nv_{id} = {vs}; {decl_ty} *mg_fp_{id} = &({lval}); {rel}*mg_fp_{id} = mg_nv_{id}; }}");
                } else if place_has_index(place) {
                    let id = *next_id;
                    *next_id += 1;
                    let decl_ty = vty.c_decl();
                    let _ = writeln!(out, "{pad}{{ {decl_ty} mg_nv_{id} = {vs}; {lval} = mg_nv_{id}; }}");
                } else {
                    let _ = writeln!(out, "{pad}{lval} = {vs};");
                }
            }
            MirStmt::SliceSet { slice, idx, val, check } => {
                let mut init = String::new();
                if let Some(access) = ctx.loop_access.borrow().as_ref().filter(|access| access.matches(slice, idx)) {
                    let i = ctx.local_value(f, access.index);
                    let (value, _) = emit_expr(val, f, ctx, next_id);
                    let _ = writeln!(out, "{pad}{}[{i}] = {value};", access.data);
                    continue;
                }
                let vty = CType::from_mir(&val.ty);
                let stage_s = crate::mir_opt::may_mutate_local(idx) || crate::mir_opt::may_mutate_local(val)
                    || (ctx.growing.contains(&vty)
                        && !(ctx.single_threaded_release && rc::is_scalar_atom(idx) && rc::is_scalar_atom(val)));
                let stage_i = crate::mir_opt::may_mutate_local(val);
                let (ss, sty) = emit_borrowed(slice, f, ctx, &mut init, next_id, stage_s);
                let (is, _) = emit_borrowed(idx, f, ctx, &mut init, next_id, stage_i);
                let (vs, vty) = emit_borrowed(val, f, ctx, &mut init, next_id, false);
                let m = vty.mangle();
                let file = ctx.file_sym(f);
                let line = if idx.line > 0 { idx.line } else { slice.line };
                let stmt = if matches!(sty, CType::Table(_)) {
                    format!("mg_table_set_{m}({ss}, (int64_t)({is}), {vs}, {file}, INT64_C({line}));")
                } else if *check == Check::Proven && !ctx.needs_rc(&vty) {
                    format!("({}).data[({is})] = ({vs});", ctx.view(&vty, &ss))
                } else {
                    format!("mg_slice_store_{m}({ss}, (int64_t)({is}), {vs}, {file}, INT64_C({line}));")
                };
                if init.is_empty() {
                    let _ = writeln!(out, "{pad}{stmt}");
                } else {
                    let _ = writeln!(out, "{pad}{{ {init}{stmt} }}");
                }
            }
            MirStmt::Assert { cond, line, text } => {
                let (cs, _) = emit_expr(cond, f, ctx, next_id);
                let file = ctx.file_sym(f);
                let msg = fmt_c_cstr(&format!("assertion failed: {text}"));
                let _ = writeln!(out, "{pad}if (__builtin_expect(!({cs}), 0)) mg_panic_at({file}, INT64_C({line}), {msg});");
            }
            MirStmt::If { cond, then_body, else_body } => {
                let (cs, _) = emit_expr(cond, f, ctx, next_id);
                let _ = writeln!(out, "{pad}if ((bool)({cs})) {{");
                emit_stmts(then_body, f, ctx, borrowed_params, active_scope, indent + 4, next_id, out);
                if else_body.is_empty() {
                    let _ = writeln!(out, "{pad}}}");
                } else {
                    let _ = writeln!(out, "{pad}}} else {{");
                    emit_stmts(else_body, f, ctx, borrowed_params, active_scope, indent + 4, next_id, out);
                    let _ = writeln!(out, "{pad}}}");
                }
            }
            MirStmt::While { cond, step, body } => {
                let newly_deferred: Vec<(usize, crate::ast::SimdKind, String)> = {
                    let existing = ctx.defer_simd_locals.borrow();
                    simd::deferred_float_simd_locals(cond, step, body, f)
                        .into_iter()
                        .filter(|(id, _)| !existing.contains_key(id))
                        .map(|(id, kind)| {
                            let tag = *next_id;
                            *next_id += 1;
                            (id, kind, format!("mg_dc_{tag}"))
                        })
                        .collect()
                };
                for (id, _, flag) in &newly_deferred {
                    let _ = writeln!(out, "{pad}bool {flag} = false;");
                    ctx.defer_simd_locals.borrow_mut().insert(*id, flag.clone());
                }
                let fast = if ctx.single_threaded_release {
                    loops::GuardedLoop::analyze(cond, step, body, f, ctx)
                } else {
                    None
                };
                let guarded = fast.is_some();
                if let Some(fast) = fast {
                    fast.emit(f, ctx, borrowed_params, active_scope, indent, next_id, out);
                }
                let indent = indent + if guarded { 8 } else { 0 };
                let pad = " ".repeat(indent);
                let (cs, _) = emit_expr(cond, f, ctx, next_id);
                if step.is_empty() {
                    let _ = writeln!(out, "{pad}while ((bool)({cs})) {{");
                    emit_stmts(body, f, ctx, borrowed_params, active_scope, indent + 4, next_id, out);
                    let _ = writeln!(out, "{pad}}}");
                } else if step.len() == 1 {
                    if let MirStmt::Assign { dst, is_decl: false, expr } = &step[0] {
                        let dst_ty = CType::from_mir(&f.locals[*dst].ty);
                        if !ctx.needs_rc(&dst_ty) {
                            let (es, _) = emit_expr(expr, f, ctx, next_id);
                            let target = emit_place_lval(&MirPlace::Local(*dst), f, ctx, next_id);
                            let _ = writeln!(out, "{pad}for (; {cs}; {target} = {es}) {{");
                            emit_stmts(body, f, ctx, borrowed_params, active_scope, indent + 4, next_id, out);
                            let _ = writeln!(out, "{pad}}}");
                        } else {
                            let mut step_c = String::new();
                            emit_stmts(step, f, ctx, borrowed_params, active_scope, indent + 4, next_id, &mut step_c);
                            let _ = writeln!(out, "{pad}for (; (bool)({cs}); __extension__ ({{ {step_c} }})) {{");
                            emit_stmts(body, f, ctx, borrowed_params, active_scope, indent + 4, next_id, out);
                            let _ = writeln!(out, "{pad}}}");
                        }
                    } else {
                        let mut step_c = String::new();
                        emit_stmts(step, f, ctx, borrowed_params, active_scope, indent + 4, next_id, &mut step_c);
                        let _ = writeln!(out, "{pad}for (; (bool)({cs}); __extension__ ({{ {step_c} }})) {{");
                        emit_stmts(body, f, ctx, borrowed_params, active_scope, indent + 4, next_id, out);
                        let _ = writeln!(out, "{pad}}}");
                    }
                } else {
                    let mut step_c = String::new();
                    emit_stmts(step, f, ctx, borrowed_params, active_scope, indent + 4, next_id, &mut step_c);
                    let _ = writeln!(out, "{pad}for (; (bool)({cs}); __extension__ ({{ {step_c} }})) {{");
                    emit_stmts(body, f, ctx, borrowed_params, active_scope, indent + 4, next_id, out);
                    let _ = writeln!(out, "{pad}}}");
                }
                if guarded {
                    let pad = " ".repeat(indent - 8);
                    let _ = writeln!(out, "{pad}    }}\n{pad}}}");
                }
                let outer_pad = " ".repeat(indent - if guarded { 8 } else { 0 });
                for (id, kind, flag) in &newly_deferred {
                    ctx.defer_simd_locals.borrow_mut().remove(id);
                    let lval = emit_place_lval(&MirPlace::Local(*id), f, ctx, next_id);
                    let decl = simd::storage(*kind).c_decl();
                    let vector = format!("mg_{}", kind.name());
                    let _ = writeln!(
                        out,
                        "{outer_pad}if ({flag}) {{ {lval} = __builtin_bit_cast({decl}, {vector}_canonical(__builtin_bit_cast({vector}, {lval}))); }}"
                    );
                }
            }
            MirStmt::Break { .. } => {
                let _ = writeln!(out, "{pad}break;");
            }
            MirStmt::Continue { .. } => {
                let _ = writeln!(out, "{pad}continue;");
            }
            MirStmt::Match { scrutinee, arms } => {
                let (ss, sty) = emit_expr(scrutinee, f, ctx, next_id);
                let mid = *next_id;
                *next_id += 1;
                let svar = format!("mg_m_{mid}");
                let sdecl = sty.c_decl();
                let sattr = ctx.drop_attr(&sty);
                let _ = writeln!(out, "{pad}{{");
                let _ = writeln!(out, "{pad}    {sdecl} {svar}{sattr} = {ss};");
                let inner_pad = " ".repeat(indent + 4);
                for (ai, arm) in arms.iter().enumerate() {
                    let kw = if ai == 0 { "if" } else { "else if" };
                    match &arm.pattern {
                        MirPattern::Wildcard => {
                            if ai == 0 {
                                let _ = writeln!(out, "{inner_pad}{{");
                            } else {
                                let _ = writeln!(out, "{inner_pad}else {{");
                            }
                            emit_stmts(&arm.body, f, ctx, borrowed_params, active_scope, indent + 8, next_id, out);
                            let _ = writeln!(out, "{inner_pad}}}");
                        }
                        MirPattern::Int(n) => {
                            let value = fmt_typed_int(*n, &sty);
                            let _ = writeln!(out, "{inner_pad}{kw} ({svar} == {value}) {{");
                            emit_stmts(&arm.body, f, ctx, borrowed_params, active_scope, indent + 8, next_id, out);
                            let _ = writeln!(out, "{inner_pad}}}");
                        }
                        MirPattern::Bool(b) => {
                            let bs = if *b { "true" } else { "false" };
                            let _ = writeln!(out, "{inner_pad}{kw} ({svar} == {bs}) {{");
                            emit_stmts(&arm.body, f, ctx, borrowed_params, active_scope, indent + 8, next_id, out);
                            let _ = writeln!(out, "{inner_pad}}}");
                        }
                        MirPattern::EnumVariant { variant_idx, binds, .. } => {
                            let is_payload = matches!(&sty, CType::Enum(ename) if ctx.enums[ename.as_str()].has_payload());
                            if is_payload {
                                let _ = writeln!(out, "{inner_pad}{kw} ({svar}.tag == UINT32_C({variant_idx})) {{");
                                for (bi, &slot) in binds.iter().enumerate() {
                                    let bty = CType::from_mir(&f.locals[slot].ty);
                                    let bdecl = bty.c_decl();
                                    let battr = ctx.drop_attr(&bty);
                                    let bval = ctx.retain(&bty, &format!("{svar}.u.v{variant_idx}.f{bi}"));
                                    let _ = writeln!(out, "{inner_pad}    {bdecl} mg_l_{slot}{battr} = {bval};");
                                }
                            } else {
                                let _ = writeln!(out, "{inner_pad}{kw} ({svar} == UINT32_C({variant_idx})) {{");
                            }
                            emit_stmts(&arm.body, f, ctx, borrowed_params, active_scope, indent + 8, next_id, out);
                            let _ = writeln!(out, "{inner_pad}}}");
                        }
                        MirPattern::Some(bind) | MirPattern::Ok(bind) | MirPattern::Err(bind) => {
                            let niche = matches!(arm.pattern, MirPattern::Some(_)) && is_nullable_option(&sty);
                            let (negate, tag, field) = match arm.pattern {
                                MirPattern::Some(_) if niche => ("", "", ""),
                                MirPattern::Some(_) => ("", "is_some", "val"),
                                MirPattern::Ok(_) => ("", "is_ok", "val"),
                                _ => ("!", "is_ok", "err"),
                            };
                            let cond = if niche { format!("{svar}") } else { format!("{negate}{svar}.{tag}") };
                            let _ = writeln!(out, "{inner_pad}{kw} ({cond}) {{");
                            if let Some(slot) = bind {
                                let bty = CType::from_mir(&f.locals[*slot].ty);
                                let bdecl = bty.c_decl();
                                let battr = ctx.drop_attr(&bty);
                                let src = if niche { format!("({bdecl})({svar})") } else { format!("{svar}.{field}") };
                                let bval = ctx.retain(&bty, &src);
                                let _ = writeln!(out, "{inner_pad}    {bdecl} mg_l_{slot}{battr} = {bval};");
                            }
                            emit_stmts(&arm.body, f, ctx, borrowed_params, active_scope, indent + 8, next_id, out);
                            let _ = writeln!(out, "{inner_pad}}}");
                        }
                        MirPattern::None => {
                            if is_nullable_option(&sty) {
                                let _ = writeln!(out, "{inner_pad}{kw} (!{svar}) {{");
                            } else {
                                let _ = writeln!(out, "{inner_pad}{kw} (!{svar}.is_some) {{");
                            }
                            emit_stmts(&arm.body, f, ctx, borrowed_params, active_scope, indent + 8, next_id, out);
                            let _ = writeln!(out, "{inner_pad}}}");
                        }
                    }
                }
                if arms.last().is_some_and(|arm| !matches!(arm.pattern, MirPattern::Wildcard)) {
                    let file = ctx.file_sym(f);
                    let line = scrutinee.line;
                    let _ = writeln!(out, "{inner_pad}else {{ mg_panic_at({file}, INT64_C({line}), \"non-exhaustive match\"); }}");
                }
                let _ = writeln!(out, "{pad}}}");
            }
            MirStmt::ArenaScope { body } => {
                let id = *next_id;
                *next_id += 1;
                let _ = writeln!(out, "{pad}{{");
                let _ = writeln!(out, "{pad}    mg_arena_mark mg_amark_{id} __attribute__((cleanup(mg_arena_restore))) = {{ mg_arena_pos, mg_growth }};");
                emit_stmts(body, f, ctx, borrowed_params, active_scope, indent + 4, next_id, out);
                let _ = writeln!(out, "{pad}}}");
            }
            MirStmt::TaskScope { body } => {
                let id = *next_id;
                *next_id += 1;
                let sc_name = format!("mg_sc_{id}");
                let _ = writeln!(out, "{pad}{{");
                let _ = writeln!(out, "{pad}    mg_scope {sc_name} __attribute__((cleanup(mg_scope_join))) = {{ NULL, 0, 0 }};");
                emit_stmts(body, f, ctx, borrowed_params, Some(&sc_name), indent + 4, next_id, out);
                let _ = writeln!(out, "{pad}}}");
            }
            MirStmt::LockScope { mutex, binding, body, .. } => {
                let id = *next_id;
                *next_id += 1;
                let (mu_expr, mu_ty) = emit_expr(mutex, f, ctx, next_id);
                let CType::Mutex(elem) = mu_ty else { panic!("expected mutex type") };
                let em = elem.mangle();
                let edecl = elem.c_decl();
                let ez = elem.zero_expr();
                let _ = writeln!(out, "{pad}{{");
                let _ = writeln!(out, "{pad}    mg_mutex_{em} *mg_lk_mu_{id} = ({mu_expr});");
                let _ = writeln!(out, "{pad}    pthread_mutex_lock(&mg_lk_mu_{id}->lock);");
                let _ = writeln!(out, "{pad}    {edecl} mg_l_{binding} = mg_lk_mu_{id}->val;");
                let _ = writeln!(out, "{pad}    mg_lk_mu_{id}->val = {ez};");
                let _ = writeln!(
                    out,
                    "{pad}    mg_lock_guard_{em} mg_lg_{id} __attribute__((cleanup(mg_lock_unlock_{em}))) = {{ mg_lk_mu_{id}, &mg_l_{binding} }};"
                );
                emit_stmts(body, f, ctx, borrowed_params, active_scope, indent + 4, next_id, out);
                let _ = writeln!(out, "{pad}}}");
            }
            MirStmt::Spawn { func, args } => {
                let id = *next_id;
                *next_id += 1;
                let sc = active_scope.expect("spawn requires active scope");
                let callee = ctx.funcs[func.as_str()];
                let _ = writeln!(out, "{pad}{{");
                if callee.params.is_empty() {
                    let _ = writeln!(
                        out,
                        "{pad}    mg_fiber *mg_fb_{id} = mg_fiber_spawn(mg_spawn_entry_{func}, NULL, \"spawn\", INT64_C(0));"
                    );
                    let _ = writeln!(out, "{pad}    mg_scope_add(&{sc}, mg_fb_{id});");
                } else {
                    let any_try = args.iter().any(rc::expr_has_try);
                    let mut staged = Vec::with_capacity(args.len());
                    if any_try {
                        for (i, a) in args.iter().enumerate() {
                            let (aval, _) = emit_expr(a, f, ctx, next_id);
                            let pty = CType::from_mir(&callee.params[i].ty);
                            let v = format!("mg_st_{id}_{i}");
                            let _ = writeln!(out, "{pad}    {} {v}{} = ({aval});", pty.c_decl(), ctx.drop_attr(&pty));
                            staged.push((v, pty));
                        }
                    }
                    let _ = writeln!(
                        out,
                        "{pad}    mg_spawn_args_{func} *mg_sa_{id} = (mg_spawn_args_{func} *)malloc(sizeof(mg_spawn_args_{func}));"
                    );
                    let _ = writeln!(out, "{pad}    if (__builtin_expect(!mg_sa_{id}, 0)) mg_panic(\"out of memory\");");
                    if any_try {
                        for (i, (v, pty)) in staged.iter().enumerate() {
                            let _ = writeln!(out, "{pad}    mg_sa_{id}->a{i} = {v};");
                            if ctx.needs_rc(pty) {
                                let _ = writeln!(out, "{pad}    {v} = {};", pty.zero_expr());
                            }
                        }
                    } else {
                        for (i, a) in args.iter().enumerate() {
                            let (aval, _) = emit_expr(a, f, ctx, next_id);
                            let _ = writeln!(out, "{pad}    mg_sa_{id}->a{i} = ({aval});");
                        }
                    }
                    let _ = writeln!(
                        out,
                        "{pad}    mg_fiber *mg_fb_{id} = mg_fiber_spawn(mg_spawn_entry_{func}, mg_sa_{id}, \"spawn\", INT64_C(0));"
                    );
                    let _ = writeln!(out, "{pad}    mg_scope_add(&{sc}, mg_fb_{id});");
                }
                let _ = writeln!(out, "{pad}}}");
            }
            MirStmt::Return { val, .. } => {
                if let Some(e) = val {
                    if f.ret == Type::Void {
                        let (es, ty) = emit_raw_expr(e, f, ctx, next_id);
                        if ctx.needs_rc(&ty) {
                            let id = *next_id;
                            *next_id += 1;
                            let rel = ctx.release_stmt(&ty, &format!("mg_dv_{id}"));
                            let _ = writeln!(out, "{pad}{{ {} mg_dv_{id} = ({es}); {rel}}} return;", ty.c_decl());
                        } else {
                            let _ = writeln!(out, "{pad}(void)({es}); return;");
                        }
                    } else {
                        let ret_ty = CType::from_mir(&f.ret);
                        if ctx.needs_rc(&ret_ty) {
                            if let MirExprKind::Local(lid) = e.kind {
                                if !ctx.is_mut_ptr_local(f, lid) && !borrowed_params.contains(&lid) {
                                    let id = *next_id;
                                    *next_id += 1;
                                    let z = ret_ty.zero_expr();
                                    let _ = writeln!(
                                        out,
                                        "{pad}{{ {} mg_rv_{id} = mg_l_{lid}; mg_l_{lid} = {z}; return mg_rv_{id}; }}",
                                        ret_ty.c_decl()
                                    );
                                    continue;
                                }
                            }
                        }
                        let (es, _) = emit_raw_expr(e, f, ctx, next_id);
                        let _ = writeln!(out, "{pad}return {es};");
                    }
                } else {
                    let _ = writeln!(out, "{pad}return;");
                }
            }
            MirStmt::Expr(e) => {
                let (es, ty) = emit_raw_expr(e, f, ctx, next_id);
                if ctx.needs_rc(&ty) {
                    let id = *next_id;
                    *next_id += 1;
                    let rel = ctx.release_stmt(&ty, &format!("mg_dv_{id}"));
                    let _ = writeln!(out, "{pad}{{ {} mg_dv_{id} = ({es}); {rel}}}", ty.c_decl());
                } else {
                    let _ = writeln!(out, "{pad}(void)({es});");
                }
            }
        }
    }
}

fn emit_arena_cleanup(c: &mut String, uses_threads: bool) {
    let tls = if uses_threads { "_Thread_local " } else { "" };
    let _ = writeln!(
        c,
        "\ntypedef struct mg_buffer {{ struct mg_buffer *prev; void *heap; void (*drop)(struct mg_buffer *); }} mg_buffer;\nstatic {tls}mg_buffer *mg_growth;\ntypedef struct {{ size_t pos; mg_buffer *growth; }} mg_arena_mark;\nstatic inline void mg_arena_restore(mg_arena_mark *mark) {{\n    while (mg_growth != mark->growth) {{\n        mg_buffer *cur = mg_growth;\n        mg_growth = cur->prev;\n        if (cur->drop) cur->drop(cur);\n        free(cur->heap);\n    }}\n    mg_arena_pos = mark->pos;\n}}"
    );
}

fn emit_chan_type(c: &mut String, elem: &CType) {
    let m = elem.mangle();
    let decl = elem.c_decl();
    let _ = writeln!(
        c,
        "struct mg_chan_{m} {{ uint64_t rc; pthread_mutex_t mu; pthread_cond_t not_empty; pthread_cond_t not_full; pthread_cond_t sync_done; mg_waitq wq_empty; mg_waitq wq_full; mg_waitq wq_sync; {decl} *buf; size_t cap; size_t head; size_t tail; size_t count; bool has_sync; mg_context *sync_context; uint64_t sync_seq; uint64_t sync_acked; {decl} sync_val; }};"
    );
}

fn emit_mutex_type(c: &mut String, elem: &CType) {
    let m = elem.mangle();
    let decl = elem.c_decl();
    let _ = writeln!(
        c,
        "struct mg_mutex_{m} {{ uint64_t rc; pthread_mutex_t lock; {decl} val; }};\ntypedef struct {{ mg_mutex_{m} *mu; {decl} *slot; }} mg_lock_guard_{m};"
    );
}

fn collect_deep_clone_expr(
    e: &MirExpr,
    structs: &HashMap<&str, &MirStruct>,
    enums: &HashMap<&str, &MirEnum>,
    out: &mut BTreeSet<CType>,
) {
    match &e.kind {
        MirExprKind::DeepClone(inner) => {
            collect_chan_clone_types(&CType::from_mir(&e.ty), structs, enums, out);
            collect_deep_clone_expr(inner, structs, enums, out);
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
        | MirExprKind::Try { expr, .. } => collect_deep_clone_expr(expr, structs, enums, out),
        MirExprKind::ConstructWrapper { payload: Some(expr), .. } => collect_deep_clone_expr(expr, structs, enums, out),
        MirExprKind::BinOp { lhs, rhs, .. }
        | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
        | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
        | MirExprKind::PoolInsert { pool: lhs, val: rhs }
        | MirExprKind::PoolGet { pool: lhs, id: rhs }
        | MirExprKind::PoolRemove { pool: lhs, id: rhs } => {
            collect_deep_clone_expr(lhs, structs, enums, out);
            collect_deep_clone_expr(rhs, structs, enums, out);
        }
        MirExprKind::PoolSet { pool, id, val } => {
            collect_deep_clone_expr(pool, structs, enums, out);
            collect_deep_clone_expr(id, structs, enums, out);
            collect_deep_clone_expr(val, structs, enums, out);
        }
        MirExprKind::If { cond, then_expr, else_expr } => {
            collect_deep_clone_expr(cond, structs, enums, out);
            collect_deep_clone_expr(then_expr, structs, enums, out);
            collect_deep_clone_expr(else_expr, structs, enums, out);
        }
        MirExprKind::Construct { fields, .. }
        | MirExprKind::ConstructEnum { fields, .. }
        | MirExprKind::Intrinsic { args: fields, .. }
        | MirExprKind::ListLit(fields)
        | MirExprKind::Interp(fields) => {
            for f in fields {
                collect_deep_clone_expr(f, structs, enums, out);
            }
        }
        MirExprKind::MapLit(entries) => {
            for (k, v) in entries {
                collect_deep_clone_expr(k, structs, enums, out);
                collect_deep_clone_expr(v, structs, enums, out);
            }
        }
        MirExprKind::Call { args, .. } => {
            for a in args {
                collect_deep_clone_expr(&a.expr, structs, enums, out);
            }
        }
        _ => {}
    }
}

fn collect_deep_clone_stmts(
    stmts: &[MirStmt],
    structs: &HashMap<&str, &MirStruct>,
    enums: &HashMap<&str, &MirEnum>,
    out: &mut BTreeSet<CType>,
) {
    for s in stmts {
        match s {
            MirStmt::Assign { expr, .. }
            | MirStmt::Expr(expr)
            | MirStmt::Assert { cond: expr, .. } => collect_deep_clone_expr(expr, structs, enums, out),
            MirStmt::PlaceSet { val, .. } => collect_deep_clone_expr(val, structs, enums, out),
            MirStmt::SliceSet { slice, idx, val, .. } => {
                collect_deep_clone_expr(slice, structs, enums, out);
                collect_deep_clone_expr(idx, structs, enums, out);
                collect_deep_clone_expr(val, structs, enums, out);
            }
            MirStmt::If { cond, then_body, else_body } => {
                collect_deep_clone_expr(cond, structs, enums, out);
                collect_deep_clone_stmts(then_body, structs, enums, out);
                collect_deep_clone_stmts(else_body, structs, enums, out);
            }
            MirStmt::While { cond, step, body } => {
                collect_deep_clone_expr(cond, structs, enums, out);
                collect_deep_clone_stmts(step, structs, enums, out);
                collect_deep_clone_stmts(body, structs, enums, out);
            }
            MirStmt::Match { scrutinee, arms } => {
                collect_deep_clone_expr(scrutinee, structs, enums, out);
                for a in arms {
                    collect_deep_clone_stmts(&a.body, structs, enums, out);
                }
            }
            MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } => {
                collect_deep_clone_stmts(body, structs, enums, out);
            }
            MirStmt::LockScope { mutex, body, .. } => {
                collect_deep_clone_expr(mutex, structs, enums, out);
                collect_deep_clone_stmts(body, structs, enums, out);
            }
            MirStmt::Spawn { args, .. } => {
                for a in args {
                    collect_deep_clone_expr(a, structs, enums, out);
                }
            }
            MirStmt::Return { val: Some(e), .. } => collect_deep_clone_expr(e, structs, enums, out),
            _ => {}
        }
    }
}

fn collect_lock_bindings(stmts: &[MirStmt], out: &mut HashSet<usize>) {
    for s in stmts {
        match s {
            MirStmt::LockScope { binding, body, .. } => {
                out.insert(*binding);
                collect_lock_bindings(body, out);
            }
            MirStmt::If { then_body, else_body, .. } => {
                collect_lock_bindings(then_body, out);
                collect_lock_bindings(else_body, out);
            }
            MirStmt::While { step, body, .. } => {
                collect_lock_bindings(step, out);
                collect_lock_bindings(body, out);
            }
            MirStmt::Match { arms, .. } => {
                for a in arms {
                    collect_lock_bindings(&a.body, out);
                }
            }
            MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } => collect_lock_bindings(body, out),
            _ => {}
        }
    }
}

fn collect_chan_clone_types(
    ty: &CType,
    structs: &HashMap<&str, &MirStruct>,
    enums: &HashMap<&str, &MirEnum>,
    out: &mut BTreeSet<CType>,
) {
    if !out.insert(ty.clone()) {
        return;
    }
    match ty {
        CType::Slice(inner) | CType::Option(inner) | CType::Pool(inner) | CType::Table(inner) => {
            collect_chan_clone_types(inner, structs, enums, out);
        }
        CType::Result(ok, err) => {
            collect_chan_clone_types(ok, structs, enums, out);
            collect_chan_clone_types(err, structs, enums, out);
        }
        CType::Map(k, v) => {
            collect_chan_clone_types(k, structs, enums, out);
            collect_chan_clone_types(v, structs, enums, out);
        }
        CType::Set(k) => {
            collect_chan_clone_types(k, structs, enums, out);
        }
        CType::Struct(sname) => {
            if let Some(sd) = structs.get(sname.as_str()) {
                for (_, ft) in &sd.fields {
                    collect_chan_clone_types(&CType::from_mir(ft), structs, enums, out);
                }
            }
        }
        CType::Enum(ename) => {
            if let Some(ed) = enums.get(ename.as_str()) {
                for (_, fields) in &ed.variants {
                    for ft in fields {
                        collect_chan_clone_types(&CType::from_mir(ft), structs, enums, out);
                    }
                }
            }
        }
        _ => {}
    }
}

fn emit_transfer_predicate(c: &mut String, ty: &CType, ctx: &CEmitCtx) {
    let m = ty.mangle();
    let decl = ty.c_decl();
    let _ = writeln!(c, "static inline bool mg_transferable_{m}({decl} v) {{");
    match ty {
        CType::Map(_, val) => {
            let vm = val.mangle();
            let _ = writeln!(c, "    if (!v) return true;");
            let _ = writeln!(c, "    if (MG_RC_LOAD(v) != 1u) return false;");
            if !is_transfer_leaf(val, ctx) {
                let _ = writeln!(c, "    for (uint32_t i = 0; i < v->cap; ++i) {{");
                let _ = writeln!(c, "        if (v->ctrl[i] < 0x80u && !mg_transferable_{vm}(v->vals[i])) return false;");
                let _ = writeln!(c, "    }}");
            }
            let _ = writeln!(c, "    return true;");
        }
        CType::Struct(name) => {
            for (field, ty) in &ctx.structs[name.as_str()].fields {
                let fm = CType::from_mir(ty).mangle();
                let _ = writeln!(c, "    if (!mg_transferable_{fm}(v.mg_f_{field})) return false;");
            }
            let _ = writeln!(c, "    return true;");
        }
        CType::Option(inner) if is_nullable_option(ty) => {
            let _ = writeln!(c, "    return !v || mg_transferable_{}(v);", inner.mangle());
        }
        CType::Option(inner) => {
            let _ = writeln!(c, "    return !v.is_some || mg_transferable_{}(v.val);", inner.mangle());
        }
        CType::Result(ok, err) => {
            let _ = writeln!(c, "    return v.is_ok ? mg_transferable_{}(v.val) : mg_transferable_{}(v.err);", ok.mangle(), err.mangle());
        }
        _ => {
            let leaf = is_transfer_leaf(ty, ctx);
            let _ = writeln!(c, "    (void)v; return {leaf};");
        }
    }
    let _ = writeln!(c, "}}");
}

fn is_transfer_leaf(ty: &CType, ctx: &CEmitCtx) -> bool {
    match ty {
        CType::Struct(name) => ctx.structs[name.as_str()].fields.iter()
            .all(|(_, field)| is_transfer_leaf(&CType::from_mir(field), ctx)),
        CType::Enum(name) => !ctx.enums[name.as_str()].has_payload(),
        CType::Map(..) | CType::Set(_) | CType::Slice(_) | CType::Table(_)
        | CType::Pool(_) | CType::StrBuf | CType::Option(_) | CType::Result(..) => false,
        _ => true,
    }
}

fn emit_deep_clone_helpers(
    c: &mut String,
    mir: &MirProgram,
    eligible: &HashSet<&str>,
    compound_types: &[CType],
    ctx: &CEmitCtx,
) {
    let mut clone_types = BTreeSet::new();
    for ty in compound_types {
        if let CType::Chan(inner) | CType::Mutex(inner) = ty {
            collect_chan_clone_types(inner, ctx.structs, ctx.enums, &mut clone_types);
        }
    }
    for f in &mir.funcs {
        if eligible.contains(f.name.as_str()) {
            collect_deep_clone_stmts(&f.body, ctx.structs, ctx.enums, &mut clone_types);
        }
    }
    for ty in &clone_types {
        let m = ty.mangle();
        let decl = ty.c_decl();
        let _ = writeln!(c, "static inline {decl} mg_deep_clone_{m}({decl} v);");
        let _ = writeln!(c, "static inline bool mg_transferable_{m}({decl} v);");
    }
    for ty in &clone_types {
        emit_transfer_predicate(c, ty, ctx);
    }
    for ty in &clone_types {
        let m = ty.mangle();
        let decl = ty.c_decl();
        match ty {
            CType::Slice(inner) if ctx.growing.contains(inner) => {
                let im = inner.mangle();
                let idecl = inner.c_decl();
                let _ = writeln!(c, "static inline {decl} mg_deep_clone_{m}({decl} v) {{");
                let _ = writeln!(c, "    if (!v.shared) return (mg_slice_{im}){{ NULL }};");
                let _ = writeln!(c, "    int64_t n = v.shared->len;");
                let _ = writeln!(c, "    if (n <= 0) return mg_list_{im}_new(NULL, 0, false, \"<chan>\", INT64_C(0));");
                let _ = writeln!(c, "    {idecl} *data = ({idecl} *)malloc((size_t)n * sizeof({idecl}));");
                let _ = writeln!(c, "    if (__builtin_expect(!data, 0)) mg_panic(\"out of memory\");");
                let _ = writeln!(c, "    for (int64_t i = 0; i < n; ++i) data[i] = mg_deep_clone_{im}(v.shared->data[i]);");
                let _ = writeln!(c, "    return mg_list_{im}_new(data, n, false, \"<chan>\", INT64_C(0));");
                let _ = writeln!(c, "}}");
            }
            CType::Slice(inner) => {
                let im = inner.mangle();
                let _ = writeln!(c, "static inline {decl} mg_deep_clone_{m}({decl} v) {{");
                let _ = writeln!(c, "    if (v.len <= 0 || !v.data) return (mg_slice_{im}){{ NULL, 0, NULL }};");
                let _ = writeln!(c, "    mg_slhdr_{im} *h = mg_slhdr_{im}_alloc(v.len);");
                let _ = writeln!(c, "    for (int64_t i = 0; i < v.len; ++i) h->data[i] = mg_deep_clone_{im}(v.data[i]);");
                let _ = writeln!(c, "    return (mg_slice_{im}){{ h->data, v.len, h }};");
                let _ = writeln!(c, "}}");
            }
            CType::Map(k, v) => {
                let km = k.mangle();
                let vm = v.mangle();
                let kdecl = k.c_decl();
                let vdecl = v.c_decl();
                let k_rel = ctx.release_stmt(k, "ck");
                let v_rel = ctx.release_stmt(v, "cv");
                let _ = writeln!(c, "static inline {decl} mg_deep_clone_{m}({decl} v) {{");
                let _ = writeln!(c, "    if (!v) return NULL;");
                let _ = writeln!(c, "    {decl} dst = mg_map_new_{km}_{vm}();");
                let _ = writeln!(c, "    if (mg_map_reserve_{km}_{vm}(dst, (int64_t)v->len)) mg_panic(\"out of memory\");");
                let _ = writeln!(c, "    for (uint32_t i = 0; i < v->cap; ++i) {{");
                let _ = writeln!(c, "        if (v->ctrl[i] < 0x80u) {{");
                let _ = writeln!(c, "            {kdecl} ck = mg_deep_clone_{km}(v->keys[i]);");
                let _ = writeln!(c, "            {vdecl} cv = mg_deep_clone_{vm}(v->vals[i]);");
                let _ = writeln!(c, "            mg_map_set_{km}_{vm}(dst, ck, cv);");
                if !k_rel.is_empty() || !v_rel.is_empty() {
                    let _ = writeln!(c, "            {k_rel}{v_rel}");
                }
                let _ = writeln!(c, "        }}");
                let _ = writeln!(c, "    }}");
                let _ = writeln!(c, "    return dst;");
                let _ = writeln!(c, "}}");
            }
            CType::Set(k) => {
                let km = k.mangle();
                let kdecl = k.c_decl();
                let k_rel = ctx.release_stmt(k, "ck");
                let _ = writeln!(c, "static inline {decl} mg_deep_clone_{m}({decl} v) {{");
                let _ = writeln!(c, "    if (!v) return NULL;");
                let _ = writeln!(c, "    {decl} dst = mg_set_new_{km}();");
                let _ = writeln!(c, "    for (uint32_t i = 0; i < v->cap; ++i) {{");
                let _ = writeln!(c, "        if (v->ctrl[i] < 0x80u) {{");
                let _ = writeln!(c, "            {kdecl} ck = mg_deep_clone_{km}(v->keys[i]);");
                let _ = writeln!(c, "            (void)mg_set_insert_{km}(dst, ck);");
                if !k_rel.is_empty() {
                    let _ = writeln!(c, "            {k_rel}");
                }
                let _ = writeln!(c, "        }}");
                let _ = writeln!(c, "    }}");
                let _ = writeln!(c, "    return dst;");
                let _ = writeln!(c, "}}");
            }
            CType::Table(inner) => {
                let im = inner.mangle();
                let idecl = inner.c_decl();
                let _ = writeln!(c, "static inline {decl} mg_deep_clone_{m}({decl} v) {{");
                let _ = writeln!(c, "    if (!v) return NULL;");
                let _ = writeln!(c, "    {decl} dst = mg_table_new_{im}();");
                let _ = writeln!(c, "    if (v->len <= 0) return dst;");
                let _ = writeln!(c, "    dst->data = ({idecl} *)malloc((size_t)v->len * sizeof({idecl}));");
                let _ = writeln!(c, "    if (__builtin_expect(!dst->data, 0)) mg_panic(\"out of memory\");");
                let _ = writeln!(c, "    dst->len = v->len; dst->cap = v->len;");
                let _ = writeln!(c, "    for (int64_t i = 0; i < v->len; ++i) dst->data[i] = mg_deep_clone_{im}(v->data[i]);");
                let _ = writeln!(c, "    return dst;");
                let _ = writeln!(c, "}}");
            }
            CType::Struct(sname) => {
                let sd = ctx.structs[sname.as_str()];
                let _ = writeln!(c, "static inline {decl} mg_deep_clone_{m}({decl} v) {{");
                let _ = writeln!(c, "    {decl} out = v;");
                for (fname, ft) in &sd.fields {
                    let fcty = CType::from_mir(ft);
                    let fm = fcty.mangle();
                    let _ = writeln!(c, "    out.mg_f_{fname} = mg_deep_clone_{fm}(v.mg_f_{fname});");
                }
                let _ = writeln!(c, "    return out;");
                let _ = writeln!(c, "}}");
            }
            CType::Enum(ename) if ctx.enums.get(ename.as_str()).is_some_and(|ed| ed.has_payload()) => {
                let ed = ctx.enums[ename.as_str()];
                let _ = writeln!(c, "static inline {decl} mg_deep_clone_{m}({decl} v) {{");
                let _ = writeln!(c, "    {decl} out = {{ .tag = v.tag }};");
                c.push_str("    switch (v.tag) {\n");
                for (vi, (_, fields)) in ed.variants.iter().enumerate() {
                    if fields.is_empty() {
                        continue;
                    }
                    let _ = writeln!(c, "        case UINT32_C({vi}):");
                    for (fi, ft) in fields.iter().enumerate() {
                        let fcty = CType::from_mir(ft);
                        let fm = fcty.mangle();
                        let _ = writeln!(c, "            out.u.v{vi}.f{fi} = mg_deep_clone_{fm}(v.u.v{vi}.f{fi});");
                    }
                    c.push_str("            break;\n");
                }
                c.push_str("        default: break;\n    }\n    return out;\n}\n");
            }
            CType::Option(inner) if matches!(**inner, CType::ArenaRef(_)) => {
                let _ = writeln!(c, "static inline {decl} mg_deep_clone_{m}({decl} v) {{ return v; }}");
            }
            CType::Option(inner) => {
                let im = inner.mangle();
                let iz = inner.zero_expr();
                let _ = writeln!(
                    c,
                    "static inline {decl} mg_deep_clone_{m}({decl} v) {{ if (!v.is_some) return (mg_opt_{im}){{ false, {iz} }}; return (mg_opt_{im}){{ true, mg_deep_clone_{im}(v.val) }}; }}"
                );
            }
            CType::Result(ok, err) => {
                let okm = ok.mangle();
                let errm = err.mangle();
                let _ = writeln!(c, "static inline {decl} mg_deep_clone_{m}({decl} v) {{");
                let _ = writeln!(c, "    {decl} out = {{ 0 }};");
                let _ = writeln!(c, "    out.is_ok = v.is_ok;");
                let _ = writeln!(c, "    if (v.is_ok) out.val = mg_deep_clone_{okm}(v.val);");
                let _ = writeln!(c, "    else out.err = mg_deep_clone_{errm}(v.err);");
                let _ = writeln!(c, "    return out;");
                let _ = writeln!(c, "}}");
            }
            CType::Pool(inner) => {
                let im = inner.mangle();
                let _ = writeln!(c, "static inline {decl} mg_deep_clone_{m}({decl} v) {{");
                let _ = writeln!(c, "    if (!v) return NULL;");
                let _ = writeln!(c, "    {decl} dst = mg_pool_new_{im}((int64_t)v->cap, \"<mutex>\", INT64_C(0));");
                let _ = writeln!(c, "    dst->free_top = v->free_top; dst->bump = v->bump; dst->len = v->len;");
                let _ = writeln!(c, "    for (uint32_t i = 0; i < v->cap; ++i) {{");
                let _ = writeln!(c, "        dst->gens[i] = v->gens[i]; dst->occupied[i] = v->occupied[i]; dst->free_list[i] = v->free_list[i];");
                let _ = writeln!(c, "        if (v->occupied[i]) dst->slots[i] = mg_deep_clone_{im}(v->slots[i]);");
                let _ = writeln!(c, "    }}");
                let _ = writeln!(c, "    return dst;");
                let _ = writeln!(c, "}}");
            }
            CType::StrBuf => {
                let _ = writeln!(c, "static inline mg_strbuf * mg_deep_clone_strbuf(mg_strbuf * v) {{");
                let _ = writeln!(c, "    if (!v) return NULL;");
                let _ = writeln!(c, "    mg_strbuf *dst = mg_strbuf_new(v->len > 16 ? v->len : 16);");
                let _ = writeln!(c, "    mg_strbuf_push_strbuf(dst, v);");
                let _ = writeln!(c, "    return dst;");
                let _ = writeln!(c, "}}");
            }
            _ => {
                let ret = ctx.retain(ty, "v");
                let _ = writeln!(c, "static inline {decl} mg_deep_clone_{m}({decl} v) {{ return {ret}; }}");
            }
        }
    }
}

fn emit_mutex_helper(c: &mut String, elem: &CType) {
    let m = elem.mangle();
    let decl = elem.c_decl();
    let z = elem.zero_expr();
    let _ = writeln!(c, "static inline mg_mutex_{m} * mg_mutex_new_{m}({decl} val, const char *file, int64_t line) {{");
    let _ = writeln!(c, "    mg_mutex_{m} *mu = (mg_mutex_{m} *)calloc(1u, sizeof(mg_mutex_{m}));");
    let _ = writeln!(c, "    if (__builtin_expect(!mu, 0)) mg_panic_at(file, line, \"out of memory\");");
    let _ = writeln!(c, "    mu->rc = 1;");
    let _ = writeln!(c, "    pthread_mutex_init(&mu->lock, NULL);");
    let _ = writeln!(c, "    mu->val = val;");
    let _ = writeln!(c, "    return mu;");
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static inline void mg_lock_unlock_{m}(mg_lock_guard_{m} *g) {{");
    let _ = writeln!(c, "    g->mu->val = *g->slot;");
    let _ = writeln!(c, "    *g->slot = {z};");
    let _ = writeln!(c, "    pthread_mutex_unlock(&g->mu->lock);");
    let _ = writeln!(c, "    mg_release_mutex_{m}(g->mu);");
    let _ = writeln!(c, "}}");
}

fn emit_chan_helper(c: &mut String, elem: &CType, ctx: &CEmitCtx) {
    let m = elem.mangle();
    let decl = elem.c_decl();
    let z = elem.zero_expr();
    let _ = writeln!(c, "static inline mg_chan_{m} * mg_chan_new_{m}(int64_t raw_cap, const char *file, int64_t line) {{");
    let _ = writeln!(c, "    if (__builtin_expect(raw_cap < 0 || (uint64_t)raw_cap > UINT32_MAX, 0)) mg_panic_at(file, line, \"invalid channel capacity\");");
    let _ = writeln!(c, "    mg_chan_{m} *ch = (mg_chan_{m} *)calloc(1u, sizeof(mg_chan_{m}));");
    let _ = writeln!(c, "    if (__builtin_expect(!ch, 0)) mg_panic_at(file, line, \"out of memory\");");
    let _ = writeln!(c, "    ch->rc = 1;");
    let _ = writeln!(c, "    pthread_mutex_init(&ch->mu, NULL);");
    let _ = writeln!(c, "#if defined(__linux__)");
    let _ = writeln!(c, "    pthread_condattr_t attr;");
    let _ = writeln!(c, "    pthread_condattr_init(&attr);");
    let _ = writeln!(c, "    pthread_condattr_setclock(&attr, CLOCK_MONOTONIC);");
    let _ = writeln!(c, "    pthread_cond_init(&ch->not_empty, &attr);");
    let _ = writeln!(c, "    pthread_condattr_destroy(&attr);");
    let _ = writeln!(c, "#else");
    let _ = writeln!(c, "    pthread_cond_init(&ch->not_empty, NULL);");
    let _ = writeln!(c, "#endif");
    let _ = writeln!(c, "    pthread_cond_init(&ch->not_full, NULL);");
    let _ = writeln!(c, "    pthread_cond_init(&ch->sync_done, NULL);");
    let _ = writeln!(c, "    ch->cap = (size_t)raw_cap;");
    let _ = writeln!(c, "    if (ch->cap > 0u) {{");
    let _ = writeln!(c, "        ch->buf = ({decl} *)calloc(ch->cap, sizeof({decl}));");
    let _ = writeln!(c, "        if (__builtin_expect(!ch->buf, 0)) mg_panic_at(file, line, \"out of memory\");");
    let _ = writeln!(c, "    }}");
    let _ = writeln!(c, "    return ch;");
    let _ = writeln!(c, "}}");
    let release_owned = ctx.release_stmt(elem, "owned");
    let _ = writeln!(c, r#"
static inline const char *mg_chan_send_owned_{m}(mg_context *ctx, mg_chan_{m} *ch, {decl} owned) {{
    const char *error = NULL;
    pthread_mutex_lock(&ch->mu);
    for (;;) {{
        if (ctx) mg_context_lock();
        error = mg_context_error_locked(ctx);
        bool ready = ch->cap ? ch->count < ch->cap : !ch->has_sync;
        if (error || ready) break;
        if (ctx) {{
            mg_context_unlock();
            mg_context_park(ctx, &ch->mu, &ch->wq_full);
        }} else if (mg_in_fiber()) mg_chan_park(&ch->mu, &ch->wq_full);
        else pthread_cond_wait(&ch->not_full, &ch->mu);
    }}
    if (error) {{
        if (ctx) mg_context_unlock();
        pthread_mutex_unlock(&ch->mu);
        {release_owned}
        return error;
    }}
    if (ch->cap) {{
        ch->buf[ch->tail] = owned;
        ch->tail = (ch->tail + 1u) % ch->cap;
        ch->count++;
        if (ctx) mg_context_unlock();
        mg_chan_wake_one(&ch->wq_empty, &ch->not_empty);
    }} else {{
        uint64_t seq = ++ch->sync_seq;
        ch->sync_val = owned;
        ch->sync_context = ctx;
        ch->has_sync = true;
        if (ctx) mg_context_unlock();
        mg_chan_wake(&ch->wq_empty, &ch->not_empty);
        while (ch->sync_acked < seq) {{
            if (ctx) {{
                error = mg_context_error(ctx);
                if (error) {{
                    ch->sync_val = {z};
                    ch->sync_context = NULL;
                    ch->has_sync = false;
                    mg_chan_wake(&ch->wq_full, &ch->not_full);
                    break;
                }}
                mg_context_park(ctx, &ch->mu, &ch->wq_sync);
            }} else if (mg_in_fiber()) mg_chan_park(&ch->mu, &ch->wq_sync);
            else pthread_cond_wait(&ch->sync_done, &ch->mu);
        }}
    }}
    pthread_mutex_unlock(&ch->mu);
    if (error) {{ {release_owned} }}
    return error;
}}

static inline const char *mg_chan_send_ctx_{m}(mg_context *ctx, mg_chan_{m} *ch, {decl} val) {{
    const char *error = mg_context_error(ctx);
    return error ? error : mg_chan_send_owned_{m}(ctx, ch, mg_deep_clone_{m}(val));
}}

static inline void mg_chan_send_{m}(mg_chan_{m} *ch, {decl} val) {{
    (void)mg_chan_send_ctx_{m}(NULL, ch, val);
}}

static inline void mg_chan_send_fresh_{m}(mg_chan_{m} *ch, {decl} val) {{
    (void)mg_chan_send_owned_{m}(NULL, ch, val);
}}

static inline const char *mg_chan_take_{m}(mg_context *ctx, mg_chan_{m} *ch, {decl} *out, bool immediate) {{
    const char *error = NULL;
    pthread_mutex_lock(&ch->mu);
    for (;;) {{
        bool lock_context = ctx || ch->sync_context;
        if (lock_context) mg_context_lock();
        error = mg_context_error_locked(ctx);
        if (!error && ch->cap && ch->count) {{
            *out = ch->buf[ch->head];
            ch->buf[ch->head] = {z};
            ch->head = (ch->head + 1u) % ch->cap;
            ch->count--;
            if (lock_context) mg_context_unlock();
            mg_chan_wake_one(&ch->wq_full, &ch->not_full);
            break;
        }}
        if (!error && ch->has_sync && !mg_context_error_locked(ch->sync_context)) {{
            *out = ch->sync_val;
            ch->sync_val = {z};
            ch->sync_context = NULL;
            ch->has_sync = false;
            ch->sync_acked = ch->sync_seq;
            if (lock_context) mg_context_unlock();
            mg_chan_wake(&ch->wq_sync, &ch->sync_done);
            mg_chan_wake(&ch->wq_full, &ch->not_full);
            break;
        }}
        if (lock_context) mg_context_unlock();
        if (error) break;
        if (immediate) {{ error = "timeout"; break; }}
        if (ctx) mg_context_park(ctx, &ch->mu, &ch->wq_empty);
        else if (mg_in_fiber()) mg_chan_park(&ch->mu, &ch->wq_empty);
        else pthread_cond_wait(&ch->not_empty, &ch->mu);
    }}
    pthread_mutex_unlock(&ch->mu);
    return error;
}}

static inline const char *mg_chan_recv_ctx_{m}(mg_context *ctx, mg_chan_{m} *ch, {decl} *out) {{
    return mg_chan_take_{m}(ctx, ch, out, false);
}}

static inline {decl} mg_chan_recv_{m}(mg_chan_{m} *ch) {{
    {decl} out = {z};
    (void)mg_chan_take_{m}(NULL, ch, &out, false);
    return out;
}}

static inline bool mg_chan_recv_timeout_{m}(mg_chan_{m} *ch, int64_t timeout_ms, {decl} *out) {{
    if (timeout_ms <= 0) return mg_chan_take_{m}(NULL, ch, out, true) == NULL;
    mg_context *ctx = mg_context_new(NULL, true, timeout_ms);
    const char *error = mg_chan_take_{m}(ctx, ch, out, false);
    mg_release_context(ctx);
    return !error;
}}
"#);
}

fn emit_scope_helpers(c: &mut String) {
    c.push_str(r#"typedef struct mg_scope {
    mg_fiber **fibers;
    size_t len;
    size_t cap;
} mg_scope;

static inline void mg_scope_add(mg_scope *sc, mg_fiber *f) {
    if (sc->len == sc->cap) {
        size_t ncap = sc->cap ? sc->cap * 2u : 8u;
        mg_fiber **next = (mg_fiber **)realloc(sc->fibers, ncap * sizeof(mg_fiber *));
        if (__builtin_expect(!next, 0)) mg_panic("out of memory");
        sc->fibers = next;
        sc->cap = ncap;
    }
    sc->fibers[sc->len++] = f;
}

static inline void mg_scope_join(mg_scope *sc) {
    for (size_t i = 0; i < sc->len; ++i) {
        mg_fiber_join(sc->fibers[i]);
    }
    free(sc->fibers);
    sc->fibers = NULL;
    sc->len = 0;
    sc->cap = 0;
}
"#);
}

fn collect_spawned_stmts<'a>(stmts: &'a [MirStmt], out: &mut BTreeSet<&'a str>, has_scope: &mut bool) {
    for s in stmts {
        match s {
            MirStmt::TaskScope { body } => {
                *has_scope = true;
                collect_spawned_stmts(body, out, has_scope);
            }
            MirStmt::Spawn { func, .. } => {
                *has_scope = true;
                out.insert(func.as_str());
            }
            MirStmt::If { then_body, else_body, .. } => {
                collect_spawned_stmts(then_body, out, has_scope);
                collect_spawned_stmts(else_body, out, has_scope);
            }
            MirStmt::While { step, body, .. } => {
                collect_spawned_stmts(step, out, has_scope);
                collect_spawned_stmts(body, out, has_scope);
            }
            MirStmt::Match { arms, .. } => {
                for a in arms {
                    collect_spawned_stmts(&a.body, out, has_scope);
                }
            }
            MirStmt::ArenaScope { body } | MirStmt::LockScope { body, .. } => collect_spawned_stmts(body, out, has_scope),
            _ => {}
        }
    }
}

fn collect_pmap_stmts<'a>(stmts: &'a [MirStmt], src_file: &Option<String>, out: &mut Vec<PmapSite<'a>>) {
    for s in stmts {
        match s {
            MirStmt::Assign { expr, .. } | MirStmt::Expr(expr) | MirStmt::Assert { cond: expr, .. }
            | MirStmt::Return { val: Some(expr), .. } => collect_pmap_expr(expr, src_file, out),
            MirStmt::PlaceSet { place, val, .. } => {
                collect_pmap_place(place, src_file, out);
                collect_pmap_expr(val, src_file, out);
            }
            MirStmt::SliceSet { slice, idx, val, .. } => {
                collect_pmap_expr(slice, src_file, out);
                collect_pmap_expr(idx, src_file, out);
                collect_pmap_expr(val, src_file, out);
            }
            MirStmt::If { cond, then_body, else_body } => {
                collect_pmap_expr(cond, src_file, out);
                collect_pmap_stmts(then_body, src_file, out);
                collect_pmap_stmts(else_body, src_file, out);
            }
            MirStmt::While { cond, step, body } => {
                collect_pmap_expr(cond, src_file, out);
                collect_pmap_stmts(step, src_file, out);
                collect_pmap_stmts(body, src_file, out);
            }
            MirStmt::Match { scrutinee, arms } => {
                collect_pmap_expr(scrutinee, src_file, out);
                for a in arms {
                    collect_pmap_stmts(&a.body, src_file, out);
                }
            }
            MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } | MirStmt::LockScope { body, .. } => {
                collect_pmap_stmts(body, src_file, out);
            }
            MirStmt::Spawn { args, .. } => {
                for a in args {
                    collect_pmap_expr(a, src_file, out);
                }
            }
            _ => {}
        }
    }
}

fn collect_pmap_place<'a>(place: &'a MirPlace, src_file: &Option<String>, out: &mut Vec<PmapSite<'a>>) {
    match place {
        MirPlace::Local(_) => {}
        MirPlace::Field(base, ..) => collect_pmap_place(base, src_file, out),
        MirPlace::Index(base, idx, ..) => {
            collect_pmap_place(base, src_file, out);
            collect_pmap_expr(idx, src_file, out);
        }
    }
}

fn collect_pmap_expr<'a>(e: &'a MirExpr, src_file: &Option<String>, out: &mut Vec<PmapSite<'a>>) {
    match &e.kind {
        MirExprKind::Intrinsic { name, args } if name == "parallel_map_with" && args.len() == 3 => {
            if let (Type::List(el), Type::List(rt)) = (&args[0].ty, &e.ty) {
                let elem = CType::from_mir(el);
                let ret = CType::from_mir(rt);
                let (callee, captures, lambda) = match &args[2].kind {
                    MirExprKind::FnRef(n) => (Some(n.clone()), Vec::new(), None),
                    MirExprKind::Lambda { captures, .. } => (
                        None,
                        captures.iter().map(|(id, ty)| (*id, ty.clone(), CType::from_mir(ty))).collect(),
                        Some(&args[2]),
                    ),
                    _ => (None, Vec::new(), None),
                };
                out.push(PmapSite {
                    id: out.len(),
                    expr_ptr: e as *const MirExpr,
                    elem,
                    ret,
                    callee,
                    captures,
                    lambda,
                    source_file: src_file.clone(),
                });
            }
            for a in args {
                collect_pmap_expr(a, src_file, out);
            }
        }
        MirExprKind::UnaryOp { expr, .. }
        | MirExprKind::Cast { expr, .. }
        | MirExprKind::FieldGet { base: expr, .. }
        | MirExprKind::SliceLen { slice: expr }
        | MirExprKind::PoolLen { pool: expr }
        | MirExprKind::PoolCap { pool: expr }
        | MirExprKind::IdIndex { id: expr }
        | MirExprKind::IdGen { id: expr }
        | MirExprKind::Try { expr, .. }
        | MirExprKind::DeepClone(expr) => collect_pmap_expr(expr, src_file, out),
        MirExprKind::PoolNew { cap, .. } => collect_pmap_expr(cap, src_file, out),
        MirExprKind::BinOp { lhs, rhs, .. }
        | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
        | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
        | MirExprKind::PoolInsert { pool: lhs, val: rhs }
        | MirExprKind::PoolGet { pool: lhs, id: rhs }
        | MirExprKind::PoolRemove { pool: lhs, id: rhs } => {
            collect_pmap_expr(lhs, src_file, out);
            collect_pmap_expr(rhs, src_file, out);
        }
        MirExprKind::PoolSet { pool, id, val } => {
            collect_pmap_expr(pool, src_file, out);
            collect_pmap_expr(id, src_file, out);
            collect_pmap_expr(val, src_file, out);
        }
        MirExprKind::If { cond, then_expr, else_expr } => {
            collect_pmap_expr(cond, src_file, out);
            collect_pmap_expr(then_expr, src_file, out);
            collect_pmap_expr(else_expr, src_file, out);
        }
        MirExprKind::Construct { fields, .. }
        | MirExprKind::ConstructEnum { fields, .. }
        | MirExprKind::ListLit(fields)
        | MirExprKind::Interp(fields)
        | MirExprKind::Intrinsic { args: fields, .. } => {
            for f in fields {
                collect_pmap_expr(f, src_file, out);
            }
        }
        MirExprKind::MapLit(entries) => {
            for (k, v) in entries {
                collect_pmap_expr(k, src_file, out);
                collect_pmap_expr(v, src_file, out);
            }
        }
        MirExprKind::ConstructWrapper { payload, .. } => {
            if let Some(p) = payload {
                collect_pmap_expr(p, src_file, out);
            }
        }
        MirExprKind::Call { args, .. } => {
            for a in args {
                collect_pmap_expr(&a.expr, src_file, out);
            }
        }
        MirExprKind::Lambda { pre, body, .. } => {
            collect_pmap_stmts(pre, src_file, out);
            collect_pmap_expr(body, src_file, out);
        }
        _ => {}
    }
}

fn collect_pmap_sites<'a>(mir: &'a MirProgram, eligible: &HashSet<&str>) -> Vec<PmapSite<'a>> {
    let mut sites = Vec::new();
    for f in &mir.funcs {
        if eligible.contains(f.name.as_str()) {
            collect_pmap_stmts(&f.body, &f.source_file, &mut sites);
        }
    }
    sites
}

fn emit_c_numeric_helpers(c: &mut String) {
    c.push_str(
        "static inline uint32_t mg_f32_to_bits(float v) { uint32_t b; memcpy(&b, &v, sizeof(b)); return b; }\n\
static inline uint64_t mg_f64_to_bits(double v) { uint64_t b; memcpy(&b, &v, sizeof(b)); return b; }\n\
static inline float mg_f32_from_bits(uint32_t b) { float v; memcpy(&v, &b, sizeof(v)); return v; }\n\
static inline double mg_f64_from_bits(uint64_t b) { double v; memcpy(&v, &b, sizeof(v)); return v; }\n\
static inline void mg_view_check(int64_t len, int64_t start, int64_t end, const char *file, int64_t line) { if (__builtin_expect(start < 0 || start > len || end < start || end > len, 0)) mg_panic_at(file, line, \"slice out of bounds\"); }\n",
    );
    let signed: [(&str, &str, &str, &str, u32); 4] = [
        ("i8", "int8_t", "uint8_t", "INT8_MIN", 8),
        ("i16", "int16_t", "uint16_t", "INT16_MIN", 16),
        ("32", "int32_t", "uint32_t", "INT32_MIN", 32),
        ("", "int64_t", "uint64_t", "INT64_MIN", 64),
    ];
    for (sfx, ty, uty, min_c, bits) in signed {
        let _ = writeln!(c, "static inline {ty} mg_min{sfx}({ty} a, {ty} b) {{ return a < b ? a : b; }}");
        let _ = writeln!(c, "static inline {ty} mg_max{sfx}({ty} a, {ty} b) {{ return a > b ? a : b; }}");
        let _ = writeln!(c, "static inline {ty} mg_abs{sfx}({ty} x, const char *file, int64_t line) {{ if (__builtin_expect(x == {min_c}, 0)) mg_panic_at(file, line, \"integer overflow\"); return x < 0 ? ({ty})(-x) : x; }}");
        let _ = writeln!(c, "static inline {ty} mg_black_box{sfx}({ty} x) {{ __asm__ volatile(\"\" : \"+r\"(x) : : \"memory\"); return x; }}");
        let _ = writeln!(c, "static inline {ty} mg_add{sfx}_chk({ty} a, {ty} b, const char *file, int64_t line) {{ {ty} r; if (__builtin_expect(__builtin_add_overflow(a, b, &r), 0)) mg_panic_at(file, line, \"integer overflow\"); return r; }}");
        let _ = writeln!(c, "static inline {ty} mg_sub{sfx}_chk({ty} a, {ty} b, const char *file, int64_t line) {{ {ty} r; if (__builtin_expect(__builtin_sub_overflow(a, b, &r), 0)) mg_panic_at(file, line, \"integer overflow\"); return r; }}");
        let _ = writeln!(c, "static inline {ty} mg_mul{sfx}_chk({ty} a, {ty} b, const char *file, int64_t line) {{ {ty} r; if (__builtin_expect(__builtin_mul_overflow(a, b, &r), 0)) mg_panic_at(file, line, \"integer overflow\"); return r; }}");
        let _ = writeln!(c, "static inline {ty} mg_neg{sfx}_chk({ty} a, const char *file, int64_t line) {{ {ty} r; if (__builtin_expect(__builtin_sub_overflow(({ty})0, a, &r), 0)) mg_panic_at(file, line, \"integer overflow\"); return r; }}");
        let _ = writeln!(c, "static inline {ty} mg_band{sfx}({ty} a, {ty} b) {{ return ({ty})(({uty})a & ({uty})b); }}");
        let _ = writeln!(c, "static inline {ty} mg_bor{sfx}({ty} a, {ty} b) {{ return ({ty})(({uty})a | ({uty})b); }}");
        let _ = writeln!(c, "static inline {ty} mg_bxor{sfx}({ty} a, {ty} b) {{ return ({ty})(({uty})a ^ ({uty})b); }}");
        let _ = writeln!(c, "static inline {ty} mg_shl{sfx}_chk({ty} a, {ty} b, const char *file, int64_t line) {{ if (__builtin_expect(b < 0 || b >= {bits}, 0)) mg_panic_at(file, line, \"shift amount out of range\"); return ({ty})(({uty})a << (unsigned)b); }}");
        let _ = writeln!(c, "static inline {ty} mg_shr{sfx}_chk({ty} a, {ty} b, const char *file, int64_t line) {{ if (__builtin_expect(b < 0 || b >= {bits}, 0)) mg_panic_at(file, line, \"shift amount out of range\"); if (b == 0) return a; {uty} r = ({uty})a >> (unsigned)b; if (a < 0) r |= ({uty})((~({uty})0) << ({bits}u - (unsigned)b)); return ({ty})r; }}");
        for (op, symbol, zero_msg) in [("div", "/", "division by zero"), ("mod", "%", "modulo by zero")] {
            let _ = writeln!(c, "static inline {ty} mg_{op}{sfx}_nz({ty} a, {ty} b, const char *file, int64_t line) {{ if (__builtin_expect(a == {min_c} && b == -1, 0)) mg_panic_at(file, line, \"integer overflow\"); return ({ty})(a {symbol} b); }}");
            let _ = writeln!(c, "static inline {ty} mg_{op}{sfx}_chk({ty} a, {ty} b, const char *file, int64_t line) {{ if (__builtin_expect(b == 0, 0)) mg_panic_at(file, line, \"{zero_msg}\"); return mg_{op}{sfx}_nz(a, b, file, line); }}");
        }
    }
    let unsigned: [(&str, &str, u32); 4] = [
        ("u8", "uint8_t", 8),
        ("u16", "uint16_t", 16),
        ("u32", "uint32_t", 32),
        ("u64", "uint64_t", 64),
    ];
    for (sfx, ty, bits) in unsigned {
        let _ = writeln!(c, "static inline {ty} mg_min{sfx}({ty} a, {ty} b) {{ return a < b ? a : b; }}");
        let _ = writeln!(c, "static inline {ty} mg_max{sfx}({ty} a, {ty} b) {{ return a > b ? a : b; }}");
        let _ = writeln!(c, "static inline {ty} mg_black_box{sfx}({ty} x) {{ __asm__ volatile(\"\" : \"+r\"(x) : : \"memory\"); return x; }}");
        let _ = writeln!(c, "static inline {ty} mg_add{sfx}_chk({ty} a, {ty} b, const char *file, int64_t line) {{ {ty} r; if (__builtin_expect(__builtin_add_overflow(a, b, &r), 0)) mg_panic_at(file, line, \"integer overflow\"); return r; }}");
        let _ = writeln!(c, "static inline {ty} mg_sub{sfx}_chk({ty} a, {ty} b, const char *file, int64_t line) {{ {ty} r; if (__builtin_expect(__builtin_sub_overflow(a, b, &r), 0)) mg_panic_at(file, line, \"integer overflow\"); return r; }}");
        let _ = writeln!(c, "static inline {ty} mg_mul{sfx}_chk({ty} a, {ty} b, const char *file, int64_t line) {{ {ty} r; if (__builtin_expect(__builtin_mul_overflow(a, b, &r), 0)) mg_panic_at(file, line, \"integer overflow\"); return r; }}");
        let _ = writeln!(c, "static inline {ty} mg_band{sfx}({ty} a, {ty} b) {{ return ({ty})(a & b); }}");
        let _ = writeln!(c, "static inline {ty} mg_bor{sfx}({ty} a, {ty} b) {{ return ({ty})(a | b); }}");
        let _ = writeln!(c, "static inline {ty} mg_bxor{sfx}({ty} a, {ty} b) {{ return ({ty})(a ^ b); }}");
        let _ = writeln!(c, "static inline {ty} mg_shl{sfx}_chk({ty} a, {ty} b, const char *file, int64_t line) {{ if (__builtin_expect(b >= {bits}u, 0)) mg_panic_at(file, line, \"shift amount out of range\"); return ({ty})(a << (unsigned)b); }}");
        let _ = writeln!(c, "static inline {ty} mg_shr{sfx}_chk({ty} a, {ty} b, const char *file, int64_t line) {{ if (__builtin_expect(b >= {bits}u, 0)) mg_panic_at(file, line, \"shift amount out of range\"); return ({ty})(a >> (unsigned)b); }}");
        let _ = writeln!(c, "static inline {ty} mg_div{sfx}_chk({ty} a, {ty} b, const char *file, int64_t line) {{ if (__builtin_expect(b == 0, 0)) mg_panic_at(file, line, \"division by zero\"); return ({ty})(a / b); }}");
        let _ = writeln!(c, "static inline {ty} mg_mod{sfx}_chk({ty} a, {ty} b, const char *file, int64_t line) {{ if (__builtin_expect(b == 0, 0)) mg_panic_at(file, line, \"modulo by zero\"); return ({ty})(a % b); }}");
    }
    for target in [Type::I8, Type::I16, Type::I32, Type::I64, Type::U8, Type::U16, Type::U32, Type::U64] {
        let (low, high) = target.int_bounds().unwrap();
        let cty = CType::from_mir(&target);
        let ty = cty.c_decl();
        let dest = cty.mangle();
        let lo = fmt_typed_int(low, &cty);
        let hi = fmt_typed_int(high, &cty);
        let _ = writeln!(c, "static inline {ty} mg_float_to_{dest}(double x) {{");
        let _ = writeln!(c, "    if (__builtin_isnan(x)) return 0;");
        let _ = writeln!(c, "    if (x <= (double){lo}) return {lo};");
        let _ = writeln!(c, "    if (x >= (double){hi}) return {hi};");
        let _ = writeln!(c, "    return ({ty})x;\n}}");
    }
    let floats: [(&str, &str); 2] = [("f32", "float"), ("f64", "double")];
    for (sfx, ty) in floats {
        let _ = writeln!(c, "static inline {ty} mg_min{sfx}({ty} a, {ty} b) {{ return a < b || __builtin_isnan(b) || (a == b && __builtin_signbit(a)) ? a : b; }}");
        let _ = writeln!(c, "static inline {ty} mg_max{sfx}({ty} a, {ty} b) {{ return a > b || __builtin_isnan(b) || (a == b && !__builtin_signbit(a)) ? a : b; }}");
        let _ = writeln!(c, "static inline {ty} mg_black_box{sfx}({ty} x) {{ __asm__ volatile(\"\" : \"+x\"(x) : : \"memory\"); return x; }}");
    }
}

fn emit_slice_type(c: &mut String, elem: &CType, ctx: &CEmitCtx) {
    let m = elem.mangle();
    let decl = elem.c_decl();
    let _ = writeln!(c, "typedef struct mg_slice_{m} mg_slice_{m};");
    if ctx.growing.contains(elem) {
        let _ = writeln!(c, r#"typedef struct {{ mg_buffer cleanup; {decl} *data; int64_t len, cap; uint64_t rc; bool bounded; }} mg_list_{m};
struct mg_slice_{m} {{ mg_list_{m} *shared; }};"#);
        let _ = writeln!(c, r#"static inline bool mg_slice_eq_{m}(mg_slice_{m} a, mg_slice_{m} b) {{
    return a.shared == b.shared || (a.shared && b.shared && a.shared->len == 0 && b.shared->len == 0);
}}"#);
        return;
    }
    if ctx.heap_slices.contains(elem) {
        let _ = writeln!(c, "typedef struct mg_slhdr_{m} mg_slhdr_{m};");
        let _ = writeln!(c, "struct mg_slice_{m} {{ {decl} *data; int64_t len; mg_slhdr_{m} *owner; }};");
    } else {
        let _ = writeln!(c, "struct mg_slice_{m} {{ {decl} *data; int64_t len; }};");
    }
    let _ = writeln!(c, "static inline bool mg_slice_eq_{m}(mg_slice_{m} a, mg_slice_{m} b) {{ return a.data == b.data && a.len == b.len; }}");
}

fn emit_list_eq_helper(c: &mut String, elem: &CType, ctx: &CEmitCtx) {
    let m = elem.mangle();
    if ctx.growing.contains(elem) {
        let elem_eq = emit_list_elem_eq_expr(elem, "(*a.shared)", "(*b.shared)");
        let _ = writeln!(c, "static inline bool mg_list_eq_{m}(mg_slice_{m} a, mg_slice_{m} b) {{");
        let _ = writeln!(c, "    if (a.shared == b.shared) return true;");
        let _ = writeln!(c, "    int64_t la = a.shared ? a.shared->len : 0;");
        let _ = writeln!(c, "    int64_t lb = b.shared ? b.shared->len : 0;");
        let _ = writeln!(c, "    if (la != lb) return false;");
        let _ = writeln!(c, "    if (la == 0) return true;");
        let _ = writeln!(c, "    for (int64_t i = 0; i < la; i++) {{");
        let _ = writeln!(c, "        if (!({elem_eq})) return false;");
        let _ = writeln!(c, "    }}");
        let _ = writeln!(c, "    return true;");
        let _ = writeln!(c, "}}");
        return;
    }
    let elem_eq = emit_list_elem_eq_expr(elem, "a", "b");
    let _ = writeln!(c, "static inline bool mg_list_eq_{m}(mg_slice_{m} a, mg_slice_{m} b) {{");
    let _ = writeln!(c, "    if (a.len != b.len) return false;");
    let _ = writeln!(c, "    if (a.len == 0) return true;");
    let _ = writeln!(c, "    if (a.data == b.data) return true;");
    let _ = writeln!(c, "    if (!a.data || !b.data) return false;");
    let _ = writeln!(c, "    for (int64_t i = 0; i < a.len; i++) {{");
    let _ = writeln!(c, "        if (!({elem_eq})) return false;");
    let _ = writeln!(c, "    }}");
    let _ = writeln!(c, "    return true;");
    let _ = writeln!(c, "}}");
}

fn emit_list_elem_eq_expr(elem: &CType, a: &str, b: &str) -> String {
    match elem {
        CType::Str => format!("mg_str_eq(({a}).data[i], ({b}).data[i])"),
        CType::StrBuf => format!("mg_strbuf_eq(({a}).data[i], ({b}).data[i])"),
        CType::Result(..) => format!("mg_eq_{}(({a}).data[i], ({b}).data[i])", elem.mangle()),
        CType::Option(inner) if matches!(**inner, CType::ArenaRef(_)) => format!("(({a}).data[i] == ({b}).data[i])"),
        CType::Option(inner) => format!("mg_opt_eq_{}(({a}).data[i], ({b}).data[i])", inner.mangle()),
        CType::Struct(s) => format!("mg_s_eq_{s}(({a}).data[i], ({b}).data[i])"),
        CType::ArenaRef(_) => format!("(({a}).data[i] == ({b}).data[i])"),
        CType::Enum(e) => format!("mg_e_eq_{e}(({a}).data[i], ({b}).data[i])"),
        CType::Slice(inner) => format!("mg_list_eq_{}(({a}).data[i], ({b}).data[i])", inner.mangle()),
        CType::Set(k) => format!("mg_set_eq_{}(({a}).data[i], ({b}).data[i])", k.mangle()),
        CType::Table(inner) => format!("mg_table_eq_{}(({a}).data[i], ({b}).data[i])", inner.mangle()),
        CType::View | CType::Array(..) => emit_val_eq_expr(elem, &format!("({a}).data[i]"), &format!("({b}).data[i]")),
        CType::F32 => format!("mg_val_eq_f32(({a}).data[i], ({b}).data[i])"),
        CType::F64 => format!("mg_val_eq_f64(({a}).data[i], ({b}).data[i])"),
        _ => format!("mg_val_eq((int64_t)(({a}).data[i]), (int64_t)(({b}).data[i]))"),
    }
}

fn emit_slice_hdr_type(c: &mut String, elem: &CType, ctx: &CEmitCtx) {
    if ctx.growing.contains(elem) || !ctx.heap_slices.contains(elem) {
        return;
    }
    let m = elem.mangle();
    let decl = elem.c_decl();
    if *elem == CType::U8 {
        c.push_str("struct mg_slhdr_u8 { uint64_t rc; int64_t len; uint8_t *data; };\n");
        c.push_str("static inline mg_slhdr_u8 *mg_slhdr_u8_adopt(uint8_t *data, int64_t len) { mg_slhdr_u8 *h = malloc(sizeof(*h)); if (!h) mg_panic(\"out of memory\"); *h = (mg_slhdr_u8){ 1, len, data }; return h; }\n");
    } else {
        let _ = writeln!(c, "struct mg_slhdr_{m} {{ uint64_t rc; int64_t len; {decl} data[]; }};");
    }
    let allocator = if ctx.small_slices && *elem != CType::U8 { "mg_small_alloc" } else { "malloc" };
    let _ = writeln!(c, "static inline mg_slhdr_{m} *mg_slhdr_{m}_alloc(int64_t len) {{");
    let _ = writeln!(c, "    if (__builtin_expect(len < 0 || (uint64_t)len > (SIZE_MAX - sizeof(mg_slhdr_{m})) / sizeof({decl}), 0)) mg_panic(\"slice allocation overflow\");");
    let _ = writeln!(c, "    mg_slhdr_{m} *h = {allocator}(sizeof(*h) + (size_t)len * sizeof({decl}));");
    let _ = writeln!(c, "    if (__builtin_expect(!h, 0)) mg_panic(\"out of memory\");");
    let _ = writeln!(c, "    h->rc = 1; h->len = len;");
    if *elem == CType::U8 {
        c.push_str("    h->data = (uint8_t *)(h + 1);\n");
    }
    let _ = writeln!(c, "    return h;\n}}");
    let free = if ctx.small_slices && *elem != CType::U8 {
        let _ = writeln!(c, r#"static inline mg_slhdr_{m} *mg_slhdr_{m}_reserve(int64_t len) {{
    if (len < 0 || (uint64_t)len > (SIZE_MAX - sizeof(mg_slhdr_{m})) / sizeof({decl})) return NULL;
    mg_slhdr_{m} *h = mg_small_reserve(sizeof(*h) + (size_t)len * sizeof({decl}));
    if (h) {{ h->rc = 1; h->len = len; }}
    return h;
}}"#);
        format!("mg_small_free(h, sizeof(*h) + (size_t)h->len * sizeof({decl}));")
    } else {
        "free(h);".into()
    };
    let _ = writeln!(c, "static inline void mg_slhdr_{m}_free(mg_slhdr_{m} *h) {{ {free} }}");
}

fn emit_slice_helper(c: &mut String, elem: &CType, ctx: &CEmitCtx) {
    let m = elem.mangle();
    let decl = elem.c_decl();
    let elem_rc = ctx.needs_rc(elem);
    if ctx.growing.contains(elem) {
        if elem_rc {
            let _ = writeln!(
                c,
                "static void mg_list_drop_arena_{m}(mg_buffer *b) {{ mg_list_{m} *s = (mg_list_{m} *)b; for (int64_t i = 0; i < s->len; ++i) mg_release_{m}(s->data[i]); }}"
            );
        }
        let drop_fn = if elem_rc { format!("mg_list_drop_arena_{m}") } else { "NULL".into() };
        let _ = writeln!(c, r#"static inline mg_slice_{m} mg_list_{m}_new({decl} *data, int64_t len, bool arena, const char *file, int64_t line) {{
    mg_list_{m} *p = arena ? mg_arena_bump(sizeof(*p), _Alignof(mg_list_{m}), file, line) : malloc(sizeof(*p));
    if (__builtin_expect(!p, 0)) mg_panic("out of memory");
    *p = (mg_list_{m}){{ {{ mg_growth, NULL, arena ? {drop_fn} : NULL }}, data, len, arena ? -1 : len, arena ? 0 : 1, false }};
    if (arena) mg_growth = &p->cleanup;
    return (mg_slice_{m}){{ p }};
}}
static inline mg_slice_{m} mg_list_{m}_bounded(int64_t cap, const char *file, int64_t line) {{
    if (__builtin_expect(cap < 0, 0)) mg_panic_at(file, line, "arena list capacity");
    if (__builtin_expect((uint64_t)cap > MG_ARENA_CAP / sizeof({decl}), 0)) mg_panic_at(file, line, "arena out of memory");
    mg_list_{m} *p = mg_arena_bump(sizeof(*p), _Alignof(mg_list_{m}), file, line);
    {decl} *data = mg_arena_bump((size_t)cap * sizeof({decl}), _Alignof({decl}), file, line);
    *p = (mg_list_{m}){{ .data = data, .cap = cap, .bounded = true }};
    return (mg_slice_{m}){{ p }};
}}"#);
    } else if elem_rc {
        let _ = writeln!(c, "typedef struct {{ mg_buffer link; {decl} *data; int64_t len; }} mg_arena_drop_{m};");
        let _ = writeln!(
            c,
            "static void mg_arena_drop_fn_{m}(mg_buffer *b) {{ mg_arena_drop_{m} *d = (mg_arena_drop_{m} *)b; for (int64_t i = 0; i < d->len; ++i) mg_release_{m}(d->data[i]); }}"
        );
    }
    let _ = writeln!(c, "static inline mg_slice_{m} mg_arena_slice_{m}(int64_t n, {decl} init, const char *file, int64_t line) {{");
    let _ = writeln!(c, "    if (__builtin_expect(n < 0, 0)) mg_panic_at(file, line, \"negative slice length\");");
    let _ = writeln!(c, "    if (__builtin_expect((uint64_t)n > MG_ARENA_CAP / sizeof({decl}), 0)) mg_panic_at(file, line, \"arena out of memory\");");
    let _ = writeln!(c, "    if (n == 0) return {};", ctx.slice_at(elem, "NULL", "0", true, "file", "line"));
    let _ = writeln!(c, "    size_t bytes = (size_t)n * sizeof({decl});");
    let _ = writeln!(c, "    {decl} * restrict p = ({decl} *)mg_arena_bump(bytes, _Alignof({decl}), file, line);");
    if elem_rc {
        let _ = writeln!(c, "    for (int64_t i = 0; i < n; ++i) p[i] = mg_retain_{m}(init);");
        if !ctx.growing.contains(elem) {
            let _ = writeln!(c, "    mg_arena_drop_{m} *drop_node = (mg_arena_drop_{m} *)mg_arena_bump(sizeof(*drop_node), _Alignof(mg_arena_drop_{m}), file, line);");
            let _ = writeln!(c, "    *drop_node = (mg_arena_drop_{m}){{ {{ mg_growth, NULL, mg_arena_drop_fn_{m} }}, p, n }};");
            let _ = writeln!(c, "    mg_growth = &drop_node->link;");
        }
    } else if elem.is_scalar_zero_cmp() {
        let _ = writeln!(c, "    if (init == 0) {{ memset(p, 0, bytes); }} else {{ for (int64_t i = 0; i < n; ++i) p[i] = init; }}");
    } else {
        let _ = writeln!(c, "    for (int64_t i = 0; i < n; ++i) p[i] = init;");
    }
    let _ = writeln!(c, "    return {};", ctx.slice_at(elem, "p", "n", true, "file", "line"));
    let _ = writeln!(c, "}}");
    if ctx.growing.contains(elem) {
        let store_val = ctx.retain(elem, "value");
        let _ = writeln!(c, r#"static __attribute__((noinline, cold)) void mg_list_{m}_grow(mg_list_{m} *s) {{
    if (__builtin_expect(s->bounded, 0)) mg_panic("arena list capacity");
    if (__builtin_expect(s->len > INT64_MAX / 2, 0)) mg_panic("list capacity overflow");
    int64_t cap = s->len ? s->len * 2 : 4;
    if (__builtin_expect((uint64_t)cap > SIZE_MAX / sizeof({decl}), 0)) mg_panic("list capacity overflow");
    bool arena = s->rc == 0;
    {decl} *p = realloc(s->cap < 0 ? NULL : s->data, (size_t)cap * sizeof({decl}));
    if (__builtin_expect(!p, 0)) mg_panic("out of memory");
    if (s->cap < 0 && s->len) memcpy(p, s->data, (size_t)s->len * sizeof({decl}));
    if (arena) s->cleanup.heap = p;
    s->data = p;
    s->cap = cap;
}}
static inline void mg_list_{m}_push(mg_slice_{m} list, {decl} value) {{
    mg_list_{m} *s = list.shared;
    if (__builtin_expect(s->len >= s->cap, 0)) mg_list_{m}_grow(s);
    s->data[s->len++] = {store_val};
}}
static inline void mg_list_{m}_push_bounded(mg_slice_{m} list, {decl} value) {{
    mg_list_{m} *s = list.shared;
    if (__builtin_expect(s->len >= s->cap, 0)) mg_panic("arena list capacity");
    s->data[s->len++] = {store_val};
}}"#);
        let copy_loop = if elem_rc {
            format!("for (int64_t i = 0; i < add; ++i) d->data[old_len + i] = mg_retain_{m}(src_data[i]);")
        } else {
            format!("memcpy(d->data + old_len, src_data, (size_t)add * sizeof({decl}));")
        };
        let _ = writeln!(c, r#"static inline void mg_list_{m}_extend(mg_slice_{m} dst, mg_slice_{m} src) {{
    mg_list_{m} *d = dst.shared;
    mg_list_{m} *s = src.shared;
    int64_t add = s ? s->len : 0;
    if (add <= 0) return;
    int64_t old_len = d->len;
    if (__builtin_expect(d->bounded && add > d->cap - old_len, 0)) mg_panic("arena list capacity");
    if (__builtin_expect(old_len > INT64_MAX - add, 0)) mg_panic("list capacity overflow");
    int64_t need = old_len + add;
    if (need > d->cap) {{
        int64_t cap = d->cap > 0 ? d->cap : 4;
        while (cap < need) {{
            if (__builtin_expect(cap > INT64_MAX / 2, 0)) {{ cap = need; break; }}
            cap *= 2;
        }}
        if (__builtin_expect((uint64_t)cap > SIZE_MAX / sizeof({decl}), 0)) mg_panic("list capacity overflow");
        bool arena = d->rc == 0;
        {decl} *p = realloc(d->cap < 0 ? NULL : d->data, (size_t)cap * sizeof({decl}));
        if (__builtin_expect(!p, 0)) mg_panic("out of memory");
        if (d->cap < 0 && old_len) memcpy(p, d->data, (size_t)old_len * sizeof({decl}));
        if (arena) d->cleanup.heap = p;
        d->data = p;
        d->cap = cap;
    }}
    {decl} const *src_data = s->data;
    {copy_loop}
    d->len = need;
}}"#);
    }
    let view = ctx.view(elem, "s");
    let ret_val = ctx.retain(elem, &format!("{view}.data[i]"));
    let _ = writeln!(
        c,
        "static inline {decl} mg_slice_get_{m}(mg_slice_{m} s, int64_t i, const char *file, int64_t line) {{ if (__builtin_expect((uint64_t)i >= (uint64_t){view}.len, 0)) mg_panic_oob(file, line, i, {view}.len); return {ret_val}; }}"
    );
    let _ = writeln!(
        c,
        "static inline {decl} *mg_slice_elem_ptr_{m}(mg_slice_{m} s, int64_t i, const char *file, int64_t line) {{ if (__builtin_expect((uint64_t)i >= (uint64_t){view}.len, 0)) mg_panic_oob(file, line, i, {view}.len); return &{view}.data[i]; }}"
    );
    if elem_rc {
        let _ = writeln!(
            c,
            "static inline void mg_slice_store_{m}(mg_slice_{m} s, int64_t i, {decl} v, const char *file, int64_t line) {{ if (__builtin_expect((uint64_t)i >= (uint64_t){view}.len, 0)) mg_panic_oob(file, line, i, {view}.len); {decl} mg_old = {view}.data[i]; {view}.data[i] = mg_retain_{m}(v); mg_release_{m}(mg_old); }}"
        );
    } else {
        let _ = writeln!(
            c,
            "static inline void mg_slice_store_{m}(mg_slice_{m} s, int64_t i, {decl} v, const char *file, int64_t line) {{ if (__builtin_expect((uint64_t)i >= (uint64_t){view}.len, 0)) mg_panic_oob(file, line, i, {view}.len); {view}.data[i] = v; }}"
        );
    }
    if ctx.growing.contains(elem) || ctx.heap_slices.contains(elem) {
        let empty = ctx.slice(elem, "NULL", "0", false);
        let _ = writeln!(c, "static inline mg_slice_{m} mg_slice_sub_{m}(mg_slice_{m} s, int64_t start, int64_t end, const char *file, int64_t line) {{");
        let _ = writeln!(c, "    int64_t slen = {view}.len;");
        let _ = writeln!(c, "    if (__builtin_expect(start < 0 || start > slen, 0)) mg_panic_oob(file, line, start, slen);");
        let _ = writeln!(c, "    if (__builtin_expect(end < start || end > slen, 0)) mg_panic_oob(file, line, end, slen);");
        let _ = writeln!(c, "    int64_t n = end - start;");
        let _ = writeln!(c, "    if (n == 0) return {empty};");
        if ctx.growing.contains(elem) {
            let _ = writeln!(c, "    {decl} *data = ({decl} *)malloc((size_t)n * sizeof({decl}));");
            let _ = writeln!(c, "    if (__builtin_expect(!data, 0)) mg_panic(\"out of memory\");");
            if elem_rc {
                let _ = writeln!(c, "    for (int64_t i = 0; i < n; ++i) data[i] = mg_retain_{m}({view}.data[start + i]);");
            } else {
                let _ = writeln!(c, "    memcpy(data, {view}.data + start, (size_t)n * sizeof({decl}));");
            }
            let _ = writeln!(c, "    return mg_list_{m}_new(data, n, false, file, line);");
        } else {
            let _ = writeln!(c, "    mg_slhdr_{m} *h = mg_slhdr_{m}_alloc(n);");
            if elem_rc {
                let _ = writeln!(c, "    for (int64_t i = 0; i < n; ++i) h->data[i] = mg_retain_{m}({view}.data[start + i]);");
            } else {
                let _ = writeln!(c, "    memcpy(h->data, {view}.data + start, (size_t)n * sizeof({decl}));");
            }
            let _ = writeln!(c, "    return (mg_slice_{m}){{ h->data, n, h }};");
        }
        let _ = writeln!(c, "}}");
        let _ = writeln!(c, "static inline mg_slice_{m} mg_slice_copy_{m}(mg_slice_{m} s, const char *file, int64_t line) {{");
        let _ = writeln!(c, "    int64_t n = {view}.len;");
        if ctx.growing.contains(elem) {
            let _ = writeln!(c, "    if (n <= 0) return mg_list_{m}_new(NULL, 0, false, file, line);");
            let _ = writeln!(c, "    {decl} *data = ({decl} *)malloc((size_t)n * sizeof({decl}));");
            let _ = writeln!(c, "    if (__builtin_expect(!data, 0)) mg_panic(\"out of memory\");");
            if elem_rc {
                let _ = writeln!(c, "    for (int64_t i = 0; i < n; ++i) data[i] = mg_retain_{m}({view}.data[i]);");
            } else {
                let _ = writeln!(c, "    memcpy(data, {view}.data, (size_t)n * sizeof({decl}));");
            }
            let _ = writeln!(c, "    return mg_list_{m}_new(data, n, false, file, line);");
        } else {
            let _ = writeln!(c, "    (void)file; (void)line;");
            let _ = writeln!(c, "    if (n <= 0) return (mg_slice_{m}){{ NULL, 0, NULL }};");
            let _ = writeln!(c, "    mg_slhdr_{m} *h = mg_slhdr_{m}_alloc(n);");
            if elem_rc {
                let _ = writeln!(c, "    for (int64_t i = 0; i < n; ++i) h->data[i] = mg_retain_{m}({view}.data[i]);");
            } else {
                let _ = writeln!(c, "    memcpy(h->data, {view}.data, (size_t)n * sizeof({decl}));");
            }
            let _ = writeln!(c, "    return (mg_slice_{m}){{ h->data, n, h }};");
        }
        let _ = writeln!(c, "}}");
    }
}

fn emit_val_eq_expr(ty: &CType, a: &str, b: &str) -> String {
    match ty {
        CType::View => format!("mg_view_eq({a}, {b})"),
        CType::Array(..) => format!("mg_eq_{}({a}, {b})", ty.c_decl()),
        CType::Str => format!("mg_str_eq({a}, {b})"),
        CType::StrBuf => format!("mg_strbuf_eq({a}, {b})"),
        CType::Result(..) => format!("mg_eq_{}({a}, {b})", ty.mangle()),
        CType::Option(inner) if matches!(**inner, CType::ArenaRef(_)) => format!("(({a}) == ({b}))"),
        CType::Option(inner) => format!("mg_opt_eq_{}({a}, {b})", inner.mangle()),
        CType::Struct(s) => format!("mg_s_eq_{s}({a}, {b})"),
        CType::Enum(e) => format!("mg_e_eq_{e}({a}, {b})"),
        CType::Slice(inner) => format!("mg_list_eq_{}({a}, {b})", inner.mangle()),
        CType::Set(k) => format!("mg_set_eq_{}({a}, {b})", k.mangle()),
        CType::Table(inner) => format!("mg_table_eq_{}({a}, {b})", inner.mangle()),
        _ => format!("(({a}) == ({b}))"),
    }
}

fn emit_map_key_hash_expr(k: &CType, var: &str) -> String {
    match k {
        CType::Str => format!("mg_hash_str({var})"),
        _ => format!("mg_hash_u64((uint64_t)({var}))"),
    }
}

fn emit_swiss_ctrl_helpers(c: &mut String) {
    c.push_str("#define MG_CTRL_EMPTY ((uint8_t)0x80u)\n");
    c.push_str("#define MG_CTRL_DELETED ((uint8_t)0xFEu)\n");
    c.push_str("#define MG_CTRL_SENTINEL ((uint8_t)0xFFu)\n");
    c.push_str("#define MG_GROUP ((uint32_t)16u)\n");
    c.push_str("static inline void mg_ctrl_init(uint8_t *c, uint32_t cap) {\n");
    c.push_str("    memset(c, MG_CTRL_EMPTY, (size_t)cap + (size_t)MG_GROUP);\n");
    c.push_str("    memcpy(c + cap, c, (size_t)MG_GROUP);\n");
    c.push_str("}\n");
    c.push_str("static inline void mg_ctrl_set(uint8_t *c, uint32_t cap, uint32_t idx, uint8_t v) {\n");
    c.push_str("    c[idx] = v;\n");
    c.push_str("    if (idx < MG_GROUP) c[idx + cap] = v;\n");
    c.push_str("}\n");
    c.push_str("static inline uint32_t mg_swar_gather(uint64_t v) {\n");
    c.push_str("    v = (v | (v >> 7)) & UINT64_C(0x0003000300030003);\n");
    c.push_str("    v = (v | (v >> 14)) & UINT64_C(0x0000000F0000000F);\n");
    c.push_str("    v = (v | (v >> 28)) & UINT64_C(0x00000000000000FF);\n");
    c.push_str("    return (uint32_t)v;\n");
    c.push_str("}\n");
    c.push_str("static inline uint32_t mg_swar_eq8(uint64_t w, uint8_t by) {\n");
    c.push_str("    uint64_t x = w ^ ((uint64_t)by * UINT64_C(0x0101010101010101));\n");
    c.push_str("    uint64_t t = (x | (x >> 4)) & UINT64_C(0x0F0F0F0F0F0F0F0F);\n");
    c.push_str("    t = (t | (t >> 2)) & UINT64_C(0x0303030303030303);\n");
    c.push_str("    t = (t | (t >> 1)) & UINT64_C(0x0101010101010101);\n");
    c.push_str("    return mg_swar_gather((~t) & UINT64_C(0x0101010101010101));\n");
    c.push_str("}\n");
    c.push_str("static inline uint32_t mg_ctrl_match(const uint8_t *g, uint8_t h2) {\n");
    c.push_str("#if defined(MG_USE_SSE2) && defined(__x86_64__)\n");
    c.push_str("    __m128i ctrl = _mm_loadu_si128((const __m128i *)(const void *)g);\n");
    c.push_str("    __m128i t = _mm_set1_epi8((char)h2);\n");
    c.push_str("    return (uint32_t)_mm_movemask_epi8(_mm_cmpeq_epi8(ctrl, t));\n");
    c.push_str("#else\n");
    c.push_str("    uint64_t w0 = 0, w1 = 0;\n");
    c.push_str("    memcpy(&w0, g, 8);\n");
    c.push_str("    memcpy(&w1, g + 8, 8);\n");
    c.push_str("    return mg_swar_eq8(w0, h2) | (mg_swar_eq8(w1, h2) << 8);\n");
    c.push_str("#endif\n");
    c.push_str("}\n");
    c.push_str("static inline uint32_t mg_ctrl_mask(const uint8_t *g) {\n");
    c.push_str("    return mg_ctrl_match(g, MG_CTRL_EMPTY);\n");
    c.push_str("}\n");
    c.push_str("static inline uint32_t mg_probe_start(uint64_t h, uint32_t cap) {\n");
    c.push_str("    return (uint32_t)(h >> 7) & (cap - 1u);\n");
    c.push_str("}\n");
    c.push_str("static inline bool mg_val_eq(int64_t a, int64_t b) { return a == b; }\n");
    c.push_str("static inline bool mg_val_eq_f32(float a, float b) { return a == b; }\n");
    c.push_str("static inline bool mg_val_eq_f64(double a, double b) { return a == b; }\n");
}

fn emit_map_type(c: &mut String, k: &CType, v: &CType) {
    let km = k.mangle();
    let vm = v.mangle();
    let kdecl = k.c_decl();
    let vdecl = v.c_decl();
    let _ = writeln!(
        c,
        "struct mg_map_{km}_{vm} {{ uint64_t rc; {kdecl} *keys; {vdecl} *vals; uint8_t *ctrl; uint32_t cap; uint32_t mask; uint32_t len; uint32_t growth_left; }};"
    );
}

fn emit_map_helper(c: &mut String, k: &CType, v: &CType, ctx: &CEmitCtx) {
    let km = k.mangle();
    let vm = v.mangle();
    let kdecl = k.c_decl();
    let vdecl = v.c_decl();
    let kz = k.zero_expr();
    let vz = v.zero_expr();
    let khash = emit_map_key_hash_expr(k, "key");
    let keq = emit_val_eq_expr(k, "m->keys[idx]", "key");
    let k_ret = ctx.retain(k, "key");
    let v_ret = ctx.retain(v, "val");
    let v_ret_get = ctx.retain(v, "m->vals[idx]");
    let k_rel_rm = ctx.release_stmt(k, "m->keys[idx]");
    let v_rel_rm = ctx.release_stmt(v, "m->vals[idx]");
    let k_ret_keys = ctx.retain(k, "m->keys[i]");

    let _ = writeln!(c, "static inline uint32_t mg_map_limit_{km}_{vm}(uint32_t cap) {{ return cap - cap / 8u; }}");
    let _ = writeln!(c, "static inline uint32_t mg_map_capacity_{km}_{vm}(mg_map_{km}_{vm} *m) {{ return mg_map_limit_{km}_{vm}(m->cap); }}");
    let _ = writeln!(c, "static __attribute__((noinline, cold)) bool mg_map_rehash_{km}_{vm}(mg_map_{km}_{vm} *m, uint32_t new_cap) {{");
    let _ = writeln!(c, "    uint32_t mask = new_cap - 1u;");
    let _ = writeln!(c, "    {kdecl} *nk = ({kdecl} *)malloc((size_t)new_cap * sizeof({kdecl}));");
    let _ = writeln!(c, "    {vdecl} *nv = ({vdecl} *)malloc((size_t)new_cap * sizeof({vdecl}));");
    let _ = writeln!(c, "    uint8_t *nc = (uint8_t *)malloc((size_t)new_cap + (size_t)MG_GROUP);");
    let _ = writeln!(c, "    if (!nk || !nv || !nc) {{ free(nk); free(nv); free(nc); return false; }}");
    let _ = writeln!(c, "    mg_ctrl_init(nc, new_cap);");
    let _ = writeln!(c, "    for (uint32_t i = 0; i < m->cap; ++i) {{");
    let _ = writeln!(c, "        uint8_t cb = m->ctrl[i];");
    let _ = writeln!(c, "        if (cb < 0x80u) {{");
    let rehash = emit_map_key_hash_expr(k, "m->keys[i]");
    let _ = writeln!(c, "            uint64_t h = {rehash};");
    let _ = writeln!(c, "            uint32_t g = mg_probe_start(h, new_cap);");
    let _ = writeln!(c, "            uint32_t step = 0u;");
    let _ = writeln!(c, "            for (;;) {{");
    let _ = writeln!(c, "                uint32_t em = mg_ctrl_mask(nc + g);");
    let _ = writeln!(c, "                if (em != 0u) {{");
    let _ = writeln!(c, "                    uint32_t idx = (g + (uint32_t)__builtin_ctz(em)) & mask;");
    let _ = writeln!(c, "                    nk[idx] = m->keys[i]; nv[idx] = m->vals[i];");
    let _ = writeln!(c, "                    mg_ctrl_set(nc, new_cap, idx, cb);");
    let _ = writeln!(c, "                    break;");
    let _ = writeln!(c, "                }}");
    let _ = writeln!(c, "                step += MG_GROUP; g = (g + step) & mask;");
    let _ = writeln!(c, "            }}");
    let _ = writeln!(c, "        }}");
    let _ = writeln!(c, "    }}");
    let _ = writeln!(c, "    free(m->keys); free(m->vals); free(m->ctrl);");
    let _ = writeln!(c, "    m->keys = nk; m->vals = nv; m->ctrl = nc; m->cap = new_cap; m->mask = mask;");
    let _ = writeln!(c, "    m->growth_left = mg_map_limit_{km}_{vm}(new_cap) - m->len;");
    let _ = writeln!(c, "    return true;");
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static inline bool mg_map_fits_{km}_{vm}(uint32_t cap) {{");
    let _ = writeln!(c, "    return cap <= SIZE_MAX / sizeof({kdecl}) && cap <= SIZE_MAX / sizeof({vdecl});");
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static inline const char *mg_map_reserve_{km}_{vm}(mg_map_{km}_{vm} *m, int64_t total) {{");
    let _ = writeln!(c, "    if (total < 0 || (uint64_t)total > mg_map_limit_{km}_{vm}(UINT32_C(1) << 31)) return \"invalid map capacity\";");
    let _ = writeln!(c, "    if ((uint64_t)total <= m->len + m->growth_left) return NULL;");
    let _ = writeln!(c, "    uint32_t cap = m->cap ? m->cap : 64u;");
    let _ = writeln!(c, "    while ((uint64_t)total > mg_map_limit_{km}_{vm}(cap)) cap *= 2u;");
    let _ = writeln!(c, "    if (!mg_map_fits_{km}_{vm}(cap)) return \"invalid map capacity\";");
    let _ = writeln!(c, "    return mg_map_rehash_{km}_{vm}(m, cap) ? NULL : \"out of memory\";");
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static inline mg_map_{km}_{vm} *mg_map_new_{km}_{vm}(void) {{");
    let _ = writeln!(c, "    mg_map_{km}_{vm} *m = (mg_map_{km}_{vm} *)calloc(1u, sizeof(mg_map_{km}_{vm}));");
    let _ = writeln!(c, "    if (!m) mg_panic(\"out of memory\");");
    let _ = writeln!(c, "    m->rc = 1;");
    let _ = writeln!(c, "    return m;");
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static __attribute__((noinline, cold)) void mg_map_grow_{km}_{vm}(mg_map_{km}_{vm} *m) {{");
    let _ = writeln!(c, "    uint32_t cap = m->cap;");
    let _ = writeln!(c, "    if (cap == 0u) {{ cap = 64u; }} else if (m->len >= mg_map_limit_{km}_{vm}(cap)) {{");
    let _ = writeln!(c, "        if (cap > UINT32_MAX / 2u || !mg_map_fits_{km}_{vm}(cap * 2u)) mg_panic(\"map capacity overflow\");");
    let _ = writeln!(c, "        cap *= 2u;");
    let _ = writeln!(c, "    }}");
    let _ = writeln!(c, "    if (!mg_map_rehash_{km}_{vm}(m, cap)) mg_panic(\"out of memory\");");
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static inline void mg_map_set_{km}_{vm}(mg_map_{km}_{vm} *m, {kdecl} key, {vdecl} val) {{");
    let _ = writeln!(c, "    if (__builtin_expect(m->cap == 0u, 0)) mg_map_grow_{km}_{vm}(m);\nrestart: ;");
    let _ = writeln!(c, "    uint64_t h = {khash};");
    let _ = writeln!(c, "    uint32_t mask = m->mask;");
    let _ = writeln!(c, "    uint8_t h2 = (uint8_t)(h & 0x7Fu);");
    let _ = writeln!(c, "    uint32_t g = mg_probe_start(h, m->cap);");
    let _ = writeln!(c, "    uint32_t step = 0u;");
    let _ = writeln!(c, "    uint32_t ins = UINT32_MAX;");
    let _ = writeln!(c, "    for (;;) {{");
    let _ = writeln!(c, "        uint32_t mm = mg_ctrl_match(m->ctrl + g, h2);");
    let _ = writeln!(c, "        while (mm != 0u) {{");
    let _ = writeln!(c, "            uint32_t idx = (g + (uint32_t)__builtin_ctz(mm)) & mask;");
    let _ = writeln!(c, "            mm &= mm - 1u;");
    let _ = writeln!(c, "            if ({keq}) {{");
    if ctx.needs_rc(v) {
        let _ = writeln!(c, "                {vdecl} mg_old = m->vals[idx]; m->vals[idx] = {v_ret}; mg_release_{vm}(mg_old); return;");
    } else {
        let _ = writeln!(c, "                m->vals[idx] = val; return;");
    }
    let _ = writeln!(c, "            }}");
    let _ = writeln!(c, "        }}");
    let _ = writeln!(c, "        uint32_t em = mg_ctrl_mask(m->ctrl + g);");
    let _ = writeln!(c, "        if (ins == UINT32_MAX) {{");
    let _ = writeln!(c, "            uint32_t fl = mg_ctrl_match(m->ctrl + g, MG_CTRL_DELETED);");
    let _ = writeln!(c, "            if (fl != 0u) ins = (g + (uint32_t)__builtin_ctz(fl)) & mask;");
    let _ = writeln!(c, "        }}");
    let _ = writeln!(c, "        if (em != 0u) {{");
    let _ = writeln!(c, "            if (ins == UINT32_MAX && m->growth_left == 0u) {{ mg_map_grow_{km}_{vm}(m); goto restart; }}\n            uint32_t dst = ins != UINT32_MAX ? ins : (g + (uint32_t)__builtin_ctz(em)) & mask;");
    let _ = writeln!(c, "            m->keys[dst] = {k_ret}; m->vals[dst] = {v_ret};");
    let _ = writeln!(c, "            mg_ctrl_set(m->ctrl, m->cap, dst, h2);");
    let _ = writeln!(c, "            m->len++;");
    let _ = writeln!(c, "            if (ins == UINT32_MAX) m->growth_left--;");
    let _ = writeln!(c, "            return;");
    let _ = writeln!(c, "        }}");
    let _ = writeln!(c, "        step += MG_GROUP; g = (g + step) & mask;");
    let _ = writeln!(c, "    }}");
    let _ = writeln!(c, "}}");
    if v.is_scalar_zero_cmp() && *v != CType::Bool {
        let _ = writeln!(c, "static inline void mg_map_add_{km}_{vm}(mg_map_{km}_{vm} *m, {kdecl} key, {vdecl} delta, const char *file, int64_t line) {{");
        let _ = writeln!(c, "    if (__builtin_expect(m->cap == 0u, 0)) mg_map_grow_{km}_{vm}(m);\nrestart: ;");
        let _ = writeln!(c, "    uint64_t h = {khash};");
        let _ = writeln!(c, "    uint32_t mask = m->mask;");
        let _ = writeln!(c, "    uint8_t h2 = (uint8_t)(h & 0x7Fu);");
        let _ = writeln!(c, "    uint32_t g = mg_probe_start(h, m->cap);");
        let _ = writeln!(c, "    uint32_t step = 0u;");
        let _ = writeln!(c, "    uint32_t ins = UINT32_MAX;");
        let _ = writeln!(c, "    for (;;) {{");
        let _ = writeln!(c, "        uint32_t mm = mg_ctrl_match(m->ctrl + g, h2);");
        let _ = writeln!(c, "        while (mm != 0u) {{");
        let _ = writeln!(c, "            uint32_t idx = (g + (uint32_t)__builtin_ctz(mm)) & mask;");
        let _ = writeln!(c, "            mm &= mm - 1u;");
        let _ = writeln!(c, "            if ({keq}) {{ m->vals[idx] = mg_add{}_chk(m->vals[idx], delta, file, line); return; }}", v.suffix());
        let _ = writeln!(c, "        }}");
        let _ = writeln!(c, "        uint32_t em = mg_ctrl_mask(m->ctrl + g);");
        let _ = writeln!(c, "        if (ins == UINT32_MAX) {{");
        let _ = writeln!(c, "            uint32_t fl = mg_ctrl_match(m->ctrl + g, MG_CTRL_DELETED);");
        let _ = writeln!(c, "            if (fl != 0u) ins = (g + (uint32_t)__builtin_ctz(fl)) & mask;");
        let _ = writeln!(c, "        }}");
        let _ = writeln!(c, "        if (em != 0u) {{");
        let _ = writeln!(c, "            if (ins == UINT32_MAX && m->growth_left == 0u) {{ mg_map_grow_{km}_{vm}(m); goto restart; }}\n            uint32_t dst = ins != UINT32_MAX ? ins : (g + (uint32_t)__builtin_ctz(em)) & mask;");
        let _ = writeln!(c, "            m->keys[dst] = {k_ret}; m->vals[dst] = delta;");
        let _ = writeln!(c, "            mg_ctrl_set(m->ctrl, m->cap, dst, h2);");
        let _ = writeln!(c, "            m->len++;");
        let _ = writeln!(c, "            if (ins == UINT32_MAX) m->growth_left--;");
        let _ = writeln!(c, "            return;");
        let _ = writeln!(c, "        }}");
        let _ = writeln!(c, "        step += MG_GROUP; g = (g + step) & mask;");
        let _ = writeln!(c, "    }}");
        let _ = writeln!(c, "}}");
        if *k == CType::Str {
            let _ = writeln!(c, "static inline void mg_map_add_span_str_{vm}(mg_map_str_{vm} *m, mg_str s, int64_t start, int64_t end, {vdecl} delta, const char *file, int64_t line) {{");
            let _ = writeln!(c, "    int64_t n = 0;");
            let _ = writeln!(c, "    const char *p = mg_str_slice_ptr(s, start, end, &n);");
            let _ = writeln!(c, "    if (__builtin_expect(p == NULL, 0)) {{ mg_str mg_k = mg_str_slice(s, start, end); mg_map_add_str_{vm}(m, mg_k, delta, file, line); mg_release_str(mg_k); return; }}");
            let _ = writeln!(c, "    if (__builtin_expect(m->cap == 0u, 0)) mg_map_grow_str_{vm}(m);\nrestart: ;");
            let _ = writeln!(c, "    uint64_t h = mg_hash_span(p, (size_t)n);");
            let _ = writeln!(c, "    uint32_t mask = m->mask;");
            let _ = writeln!(c, "    uint8_t h2 = (uint8_t)(h & 0x7Fu);");
            let _ = writeln!(c, "    uint32_t g = mg_probe_start(h, m->cap);");
            let _ = writeln!(c, "    uint32_t step = 0u;");
            let _ = writeln!(c, "    uint32_t ins = UINT32_MAX;");
            let _ = writeln!(c, "    for (;;) {{");
            let _ = writeln!(c, "        uint32_t mm = mg_ctrl_match(m->ctrl + g, h2);");
            let _ = writeln!(c, "        while (mm != 0u) {{");
            let _ = writeln!(c, "            uint32_t idx = (g + (uint32_t)__builtin_ctz(mm)) & mask;");
            let _ = writeln!(c, "            mm &= mm - 1u;");
            let _ = writeln!(c, "            if (mg_str_eq_span(m->keys[idx], p, n)) {{ m->vals[idx] = mg_add{}_chk(m->vals[idx], delta, file, line); return; }}", v.suffix());
            let _ = writeln!(c, "        }}");
            let _ = writeln!(c, "        uint32_t em = mg_ctrl_mask(m->ctrl + g);");
            let _ = writeln!(c, "        if (ins == UINT32_MAX) {{");
            let _ = writeln!(c, "            uint32_t fl = mg_ctrl_match(m->ctrl + g, MG_CTRL_DELETED);");
            let _ = writeln!(c, "            if (fl != 0u) ins = (g + (uint32_t)__builtin_ctz(fl)) & mask;");
            let _ = writeln!(c, "        }}");
            let _ = writeln!(c, "        if (em != 0u) {{");
            let _ = writeln!(c, "            if (ins == UINT32_MAX && m->growth_left == 0u) {{ mg_map_grow_{km}_{vm}(m); goto restart; }}\n            uint32_t dst = ins != UINT32_MAX ? ins : (g + (uint32_t)__builtin_ctz(em)) & mask;");
            let _ = writeln!(c, "            m->keys[dst] = mg_str_from_bytes(p, n); m->vals[dst] = delta;");
            let _ = writeln!(c, "            mg_ctrl_set(m->ctrl, m->cap, dst, h2);");
            let _ = writeln!(c, "            m->len++;");
            let _ = writeln!(c, "            if (ins == UINT32_MAX) m->growth_left--;");
            let _ = writeln!(c, "            return;");
            let _ = writeln!(c, "        }}");
            let _ = writeln!(c, "        step += MG_GROUP; g = (g + step) & mask;");
            let _ = writeln!(c, "    }}");
            let _ = writeln!(c, "}}");
        }
    }
    let opt_ty = CType::Option(Box::new(v.clone()));
    let opt_decl = opt_ty.c_decl();
    let opt_none = opt_ty.zero_expr();
    let opt_some = if is_nullable_option(&opt_ty) {
        v_ret_get.clone()
    } else {
        format!("(mg_opt_{vm}){{ true, {v_ret_get} }}")
    };
    let _ = writeln!(c, "static inline {opt_decl} mg_map_get_{km}_{vm}(mg_map_{km}_{vm} *m, {kdecl} key) {{");
    let _ = writeln!(c, "    if (!m || m->len == 0u) return {opt_none};");
    let _ = writeln!(c, "    uint64_t h = {khash};");
    let _ = writeln!(c, "    uint32_t mask = m->mask;");
    let _ = writeln!(c, "    uint8_t h2 = (uint8_t)(h & 0x7Fu);");
    let _ = writeln!(c, "    uint32_t g = mg_probe_start(h, m->cap);");
    let _ = writeln!(c, "    uint32_t step = 0u;");
    let _ = writeln!(c, "    for (;;) {{");
    let _ = writeln!(c, "        uint32_t mm = mg_ctrl_match(m->ctrl + g, h2);");
    let _ = writeln!(c, "        while (mm != 0u) {{");
    let _ = writeln!(c, "            uint32_t idx = (g + (uint32_t)__builtin_ctz(mm)) & mask;");
    let _ = writeln!(c, "            mm &= mm - 1u;");
    let _ = writeln!(c, "            if ({keq}) return {opt_some};");
    let _ = writeln!(c, "        }}");
    let _ = writeln!(c, "        if (mg_ctrl_mask(m->ctrl + g) != 0u) return {opt_none};");
    let _ = writeln!(c, "        step += MG_GROUP; g = (g + step) & mask;");
    let _ = writeln!(c, "    }}");
    let _ = writeln!(c, "}}");
    if *k == CType::Str {
        let _ = writeln!(c, "static inline {opt_decl} mg_map_get_span_str_{vm}(mg_map_str_{vm} *m, mg_str s, int64_t start, int64_t end) {{");
        let _ = writeln!(c, "    int64_t n = 0;");
        let _ = writeln!(c, "    const char *p = mg_str_slice_ptr(s, start, end, &n);");
        let _ = writeln!(c, "    if (__builtin_expect(p == NULL, 0)) {{ mg_str mg_k = mg_str_slice(s, start, end); {opt_decl} mg_r = mg_map_get_str_{vm}(m, mg_k); mg_release_str(mg_k); return mg_r; }}");
        let _ = writeln!(c, "    if (!m || m->len == 0u) return {opt_none};");
        let _ = writeln!(c, "    uint64_t h = mg_hash_span(p, (size_t)n);");
        let _ = writeln!(c, "    uint32_t mask = m->mask;");
        let _ = writeln!(c, "    uint8_t h2 = (uint8_t)(h & 0x7Fu);");
        let _ = writeln!(c, "    uint32_t g = mg_probe_start(h, m->cap);");
        let _ = writeln!(c, "    uint32_t step = 0u;");
        let _ = writeln!(c, "    for (;;) {{");
        let _ = writeln!(c, "        uint32_t mm = mg_ctrl_match(m->ctrl + g, h2);");
        let _ = writeln!(c, "        while (mm != 0u) {{");
        let _ = writeln!(c, "            uint32_t idx = (g + (uint32_t)__builtin_ctz(mm)) & mask;");
        let _ = writeln!(c, "            mm &= mm - 1u;");
        let _ = writeln!(c, "            if (mg_str_eq_span(m->keys[idx], p, n)) return {opt_some};");
        let _ = writeln!(c, "        }}");
        let _ = writeln!(c, "        if (mg_ctrl_mask(m->ctrl + g) != 0u) return {opt_none};");
        let _ = writeln!(c, "        step += MG_GROUP; g = (g + step) & mask;");
        let _ = writeln!(c, "    }}");
        let _ = writeln!(c, "}}");
    }
    let _ = writeln!(c, "static inline bool mg_map_contains_{km}_{vm}(mg_map_{km}_{vm} *m, {kdecl} key) {{");
    let _ = writeln!(c, "    if (!m || m->len == 0u) return false;");
    let _ = writeln!(c, "    uint64_t h = {khash};");
    let _ = writeln!(c, "    uint32_t mask = m->mask;");
    let _ = writeln!(c, "    uint8_t h2 = (uint8_t)(h & 0x7Fu);");
    let _ = writeln!(c, "    uint32_t g = mg_probe_start(h, m->cap);");
    let _ = writeln!(c, "    uint32_t step = 0u;");
    let _ = writeln!(c, "    for (;;) {{");
    let _ = writeln!(c, "        uint32_t mm = mg_ctrl_match(m->ctrl + g, h2);");
    let _ = writeln!(c, "        while (mm != 0u) {{");
    let _ = writeln!(c, "            uint32_t idx = (g + (uint32_t)__builtin_ctz(mm)) & mask;");
    let _ = writeln!(c, "            mm &= mm - 1u;");
    let _ = writeln!(c, "            if ({keq}) return true;");
    let _ = writeln!(c, "        }}");
    let _ = writeln!(c, "        if (mg_ctrl_mask(m->ctrl + g) != 0u) return false;");
    let _ = writeln!(c, "        step += MG_GROUP; g = (g + step) & mask;");
    let _ = writeln!(c, "    }}");
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static inline void mg_map_remove_{km}_{vm}(mg_map_{km}_{vm} *m, {kdecl} key) {{");
    let _ = writeln!(c, "    if (!m || m->len == 0u) return;");
    let _ = writeln!(c, "    uint64_t h = {khash};");
    let _ = writeln!(c, "    uint32_t mask = m->mask;");
    let _ = writeln!(c, "    uint8_t h2 = (uint8_t)(h & 0x7Fu);");
    let _ = writeln!(c, "    uint32_t g = mg_probe_start(h, m->cap);");
    let _ = writeln!(c, "    uint32_t step = 0u;");
    let _ = writeln!(c, "    for (;;) {{");
    let _ = writeln!(c, "        uint32_t mm = mg_ctrl_match(m->ctrl + g, h2);");
    let _ = writeln!(c, "        while (mm != 0u) {{");
    let _ = writeln!(c, "            uint32_t idx = (g + (uint32_t)__builtin_ctz(mm)) & mask;");
    let _ = writeln!(c, "            mm &= mm - 1u;");
    let _ = writeln!(c, "            if ({keq}) {{");
    let _ = writeln!(c, "                mg_ctrl_set(m->ctrl, m->cap, idx, MG_CTRL_DELETED);");
    let _ = writeln!(c, "                m->len--;");
    let _ = writeln!(c, "                {k_rel_rm}{v_rel_rm}m->keys[idx] = {kz}; m->vals[idx] = {vz};");
    let _ = writeln!(c, "                return;");
    let _ = writeln!(c, "            }}");
    let _ = writeln!(c, "        }}");
    let _ = writeln!(c, "        if (mg_ctrl_mask(m->ctrl + g) != 0u) return;");
    let _ = writeln!(c, "        step += MG_GROUP; g = (g + step) & mask;");
    let _ = writeln!(c, "    }}");
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static int mg_key_cmp_{km}_{vm}(const void *x, const void *y) {{");
    let _ = writeln!(c, "    {kdecl} a = *(const {kdecl} *)x, b = *(const {kdecl} *)y;");
    if *k == CType::Str {
        let _ = writeln!(c, "    return mg_str_compare(a, b);");
    } else {
        let _ = writeln!(c, "    return (a > b) - (a < b);");
    }
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static inline mg_slice_{km} mg_map_keys_{km}_{vm}(mg_map_{km}_{vm} *m) {{");
    let _ = writeln!(c, "    if (m->len == 0u) return {};", ctx.slice(k, "NULL", "0", false));
    if ctx.growing.contains(k) {
        let _ = writeln!(c, "    {kdecl} *arr = ({kdecl} *)malloc((size_t)m->len * sizeof({kdecl}));");
        let _ = writeln!(c, "    if (__builtin_expect(!arr, 0)) mg_panic(\"out of memory\");");
        let _ = writeln!(c, "    int64_t out = 0;");
        let _ = writeln!(c, "    for (uint32_t i = 0; i < m->cap; ++i) {{ if (m->ctrl[i] < 0x80u) arr[out++] = {k_ret_keys}; }}");
        let _ = writeln!(c, "    qsort(arr, (size_t)out, sizeof(*arr), mg_key_cmp_{km}_{vm});");
        let _ = writeln!(c, "    return mg_list_{km}_new(arr, out, false, \"<runtime>\", INT64_C(0));");
    } else {
        let _ = writeln!(c, "    mg_slhdr_{km} *hdr = mg_slhdr_{km}_alloc((int64_t)m->len);");
        let _ = writeln!(c, "    int64_t out = 0;");
        let _ = writeln!(c, "    for (uint32_t i = 0; i < m->cap; ++i) {{ if (m->ctrl[i] < 0x80u) hdr->data[out++] = {k_ret_keys}; }}");
        let _ = writeln!(c, "    qsort(hdr->data, (size_t)out, sizeof(*hdr->data), mg_key_cmp_{km}_{vm});");
        let _ = writeln!(c, "    return (mg_slice_{km}){{ hdr->data, out, hdr }};");
    }
    let _ = writeln!(c, "}}");
    let v_ret_vals = ctx.retain(v, "pairs[i].val");
    let _ = writeln!(c, "typedef struct {{ {kdecl} key; {vdecl} val; }} mg_kv_{km}_{vm};");
    let _ = writeln!(c, "static int mg_kv_cmp_{km}_{vm}(const void *x, const void *y) {{");
    let _ = writeln!(c, "    const mg_kv_{km}_{vm} *a = (const mg_kv_{km}_{vm} *)x, *b = (const mg_kv_{km}_{vm} *)y;");
    let _ = writeln!(c, "    return mg_key_cmp_{km}_{vm}(&a->key, &b->key);");
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static inline mg_slice_{vm} mg_map_values_{km}_{vm}(mg_map_{km}_{vm} *m) {{");
    let _ = writeln!(c, "    if (m->len == 0u) return {};", ctx.slice(v, "NULL", "0", false));
    let _ = writeln!(c, "    mg_kv_{km}_{vm} *pairs = (mg_kv_{km}_{vm} *)malloc((size_t)m->len * sizeof(mg_kv_{km}_{vm}));");
    let _ = writeln!(c, "    if (__builtin_expect(!pairs, 0)) mg_panic(\"out of memory\");");
    let _ = writeln!(c, "    int64_t out = 0;");
    let _ = writeln!(c, "    for (uint32_t i = 0; i < m->cap; ++i) {{ if (m->ctrl[i] < 0x80u) {{ pairs[out].key = m->keys[i]; pairs[out].val = m->vals[i]; out++; }} }}");
    let _ = writeln!(c, "    qsort(pairs, (size_t)out, sizeof(*pairs), mg_kv_cmp_{km}_{vm});");
    if ctx.growing.contains(v) {
        let _ = writeln!(c, "    {vdecl} *arr = ({vdecl} *)malloc((size_t)out * sizeof({vdecl}));");
        let _ = writeln!(c, "    if (__builtin_expect(!arr, 0)) {{ free(pairs); mg_panic(\"out of memory\"); }}");
        let _ = writeln!(c, "    for (int64_t i = 0; i < out; ++i) arr[i] = {v_ret_vals};");
        let _ = writeln!(c, "    free(pairs);");
        let _ = writeln!(c, "    return mg_list_{vm}_new(arr, out, false, \"<runtime>\", INT64_C(0));");
    } else {
        let _ = writeln!(c, "    mg_slhdr_{vm} *hdr = mg_slhdr_{vm}_alloc(out);");
        let _ = writeln!(c, "    for (int64_t i = 0; i < out; ++i) hdr->data[i] = {v_ret_vals};");
        let _ = writeln!(c, "    free(pairs);");
        let _ = writeln!(c, "    return (mg_slice_{vm}){{ hdr->data, out, hdr }};");
    }
    let _ = writeln!(c, "}}");
    let k_rc = ctx.needs_rc(k);
    let v_rc = ctx.needs_rc(v);
    let _ = writeln!(c, "static inline mg_map_{km}_{vm} * mg_map_copy_{km}_{vm}(mg_map_{km}_{vm} *m) {{");
    let _ = writeln!(c, "    if (!m || m->len == 0u) return mg_map_new_{km}_{vm}();");
    let _ = writeln!(c, "    mg_map_{km}_{vm} *dst = (mg_map_{km}_{vm} *)calloc(1u, sizeof(mg_map_{km}_{vm}));");
    let _ = writeln!(c, "    if (__builtin_expect(!dst, 0)) mg_panic(\"out of memory\");");
    let _ = writeln!(c, "    uint32_t cap = m->cap;");
    let _ = writeln!(c, "    dst->rc = 1; dst->cap = cap; dst->mask = m->mask; dst->len = m->len;");
    let _ = writeln!(c, "    dst->growth_left = m->growth_left;");
    let _ = writeln!(c, "    dst->keys = ({kdecl} *)calloc(cap, sizeof({kdecl}));");
    let _ = writeln!(c, "    dst->vals = ({vdecl} *)calloc(cap, sizeof({vdecl}));");
    let _ = writeln!(c, "    dst->ctrl = (uint8_t *)malloc((size_t)cap + (size_t)MG_GROUP);");
    let _ = writeln!(c, "    if (__builtin_expect(!dst->keys || !dst->vals || !dst->ctrl, 0)) mg_panic(\"out of memory\");");
    let _ = writeln!(c, "    memcpy(dst->ctrl, m->ctrl, (size_t)cap + (size_t)MG_GROUP);");
    if !k_rc {
        let _ = writeln!(c, "    for (uint32_t i = 0; i < cap; ++i) if (m->ctrl[i] < 0x80u) dst->keys[i] = m->keys[i];");
    }
    if !v_rc {
        let _ = writeln!(c, "    for (uint32_t i = 0; i < cap; ++i) if (m->ctrl[i] < 0x80u) dst->vals[i] = m->vals[i];");
    }
    if k_rc || v_rc {
        let _ = writeln!(c, "    for (uint32_t i = 0; i < cap; ++i) {{");
        let _ = writeln!(c, "        if (m->ctrl[i] < 0x80u) {{");
        if k_rc {
            let _ = writeln!(c, "            dst->keys[i] = mg_retain_{km}(m->keys[i]);");
        }
        if v_rc {
            let _ = writeln!(c, "            dst->vals[i] = mg_retain_{vm}(m->vals[i]);");
        }
        let _ = writeln!(c, "        }}");
        let _ = writeln!(c, "    }}");
    }
    let _ = writeln!(c, "    return dst;");
    let _ = writeln!(c, "}}");
}

fn emit_set_type(c: &mut String, k: &CType) {
    let km = k.mangle();
    let kdecl = k.c_decl();
    let _ = writeln!(
        c,
        "struct mg_set_{km} {{ uint64_t rc; {kdecl} *keys; uint64_t *hashes; uint8_t *ctrl; uint32_t cap; uint32_t mask; uint32_t len; uint32_t growth_left; uint32_t tombstones; }};"
    );
}

fn emit_set_helper(c: &mut String, k: &CType, ctx: &CEmitCtx) {
    let km = k.mangle();
    let kdecl = k.c_decl();
    let kz = k.zero_expr();
    let khash = emit_map_key_hash_expr(k, "key");
    let keq = emit_val_eq_expr(k, "s->keys[idx]", "key");
    let k_ret = ctx.retain(k, "key");
    let k_rel_rm = ctx.release_stmt(k, "s->keys[idx]");
    let k_ret_items = ctx.retain(k, "s->keys[i]");
    let k_rc = ctx.needs_rc(k);

    let _ = writeln!(c, "static inline mg_set_{km} * mg_set_new_{km}(void) {{");
    let _ = writeln!(c, "    mg_set_{km} *s = (mg_set_{km} *)calloc(1u, sizeof(mg_set_{km}));");
    let _ = writeln!(c, "    if (__builtin_expect(!s, 0)) mg_panic(\"out of memory\");");
    let _ = writeln!(c, "    s->rc = 1;");
    let _ = writeln!(c, "    uint32_t cap = 64u;");
    let _ = writeln!(c, "    s->cap = cap; s->mask = cap - 1u;");
    let _ = writeln!(c, "    s->keys = ({kdecl} *)calloc(cap, sizeof({kdecl}));");
    let _ = writeln!(c, "    s->hashes = (uint64_t *)calloc(cap, sizeof(uint64_t));");
    let _ = writeln!(c, "    s->ctrl = (uint8_t *)malloc((size_t)cap + (size_t)MG_GROUP);");
    let _ = writeln!(c, "    if (__builtin_expect(!s->keys || !s->hashes || !s->ctrl, 0)) mg_panic(\"out of memory\");");
    let _ = writeln!(c, "    mg_ctrl_init(s->ctrl, cap);");
    let _ = writeln!(c, "    s->growth_left = (uint32_t)(((uint64_t)cap * 7u) / 8u);");
    let _ = writeln!(c, "    return s;");
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static __attribute__((noinline, cold)) void mg_set_rehash_{km}(mg_set_{km} *s, uint32_t new_cap) {{");
    let _ = writeln!(c, "    uint32_t mask = new_cap - 1u;");
    let _ = writeln!(c, "    {kdecl} *nk = ({kdecl} *)calloc(new_cap, sizeof({kdecl}));");
    let _ = writeln!(c, "    uint64_t *nh = (uint64_t *)calloc(new_cap, sizeof(uint64_t));");
    let _ = writeln!(c, "    uint8_t *nc = (uint8_t *)malloc((size_t)new_cap + (size_t)MG_GROUP);");
    let _ = writeln!(c, "    if (__builtin_expect(!nk || !nh || !nc, 0)) mg_panic(\"out of memory\");");
    let _ = writeln!(c, "    mg_ctrl_init(nc, new_cap);");
    let _ = writeln!(c, "    for (uint32_t i = 0; i < s->cap; ++i) {{");
    let _ = writeln!(c, "        uint8_t cb = s->ctrl[i];");
    let _ = writeln!(c, "        if (cb < 0x80u) {{");
    let _ = writeln!(c, "            uint64_t h = s->hashes[i];");
    let _ = writeln!(c, "            uint32_t g = mg_probe_start(h, new_cap);");
    let _ = writeln!(c, "            uint32_t step = 0u;");
    let _ = writeln!(c, "            for (;;) {{");
    let _ = writeln!(c, "                uint32_t em = mg_ctrl_mask(nc + g);");
    let _ = writeln!(c, "                if (em != 0u) {{");
    let _ = writeln!(c, "                    uint32_t idx = (g + (uint32_t)__builtin_ctz(em)) & mask;");
    let _ = writeln!(c, "                    nk[idx] = s->keys[i]; nh[idx] = h;");
    let _ = writeln!(c, "                    mg_ctrl_set(nc, new_cap, idx, cb);");
    let _ = writeln!(c, "                    break;");
    let _ = writeln!(c, "                }}");
    let _ = writeln!(c, "                step += MG_GROUP; g = (g + step) & mask;");
    let _ = writeln!(c, "            }}");
    let _ = writeln!(c, "        }}");
    let _ = writeln!(c, "    }}");
    let _ = writeln!(c, "    free(s->keys); free(s->hashes); free(s->ctrl);");
    let _ = writeln!(c, "    s->keys = nk; s->hashes = nh; s->ctrl = nc; s->cap = new_cap; s->mask = mask;");
    let _ = writeln!(c, "    s->growth_left = (uint32_t)(((uint64_t)new_cap * 7u) / 8u) - s->len;");
    let _ = writeln!(c, "    s->tombstones = 0u;");
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static __attribute__((noinline, cold)) void mg_set_grow_{km}(mg_set_{km} *s) {{");
    let _ = writeln!(c, "    if ((uint64_t)s->len * 2u >= (uint64_t)s->cap) {{");
    let _ = writeln!(c, "        if (__builtin_expect(s->cap > UINT32_MAX / 2u, 0)) mg_panic(\"set capacity overflow\");");
    let _ = writeln!(c, "        mg_set_rehash_{km}(s, s->cap * 2u);");
    let _ = writeln!(c, "    }} else {{");
    let _ = writeln!(c, "        mg_set_rehash_{km}(s, s->cap);");
    let _ = writeln!(c, "    }}");
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static inline bool mg_set_insert_{km}(mg_set_{km} *s, {kdecl} key) {{");
    let _ = writeln!(c, "    if (__builtin_expect(s->growth_left == 0u, 0)) mg_set_grow_{km}(s);");
    let _ = writeln!(c, "    uint64_t h = {khash};");
    let _ = writeln!(c, "    uint32_t mask = s->mask;");
    let _ = writeln!(c, "    uint8_t h2 = (uint8_t)(h & 0x7Fu);");
    let _ = writeln!(c, "    uint32_t g = mg_probe_start(h, s->cap);");
    let _ = writeln!(c, "    uint32_t step = 0u;");
    let _ = writeln!(c, "    uint32_t ins = UINT32_MAX;");
    let _ = writeln!(c, "    for (;;) {{");
    let _ = writeln!(c, "        uint32_t mm = mg_ctrl_match(s->ctrl + g, h2);");
    let _ = writeln!(c, "        while (mm != 0u) {{");
    let _ = writeln!(c, "            uint32_t idx = (g + (uint32_t)__builtin_ctz(mm)) & mask;");
    let _ = writeln!(c, "            mm &= mm - 1u;");
    let _ = writeln!(c, "            if (s->hashes[idx] == h && {keq}) return false;");
    let _ = writeln!(c, "        }}");
    let _ = writeln!(c, "        uint32_t em = mg_ctrl_mask(s->ctrl + g);");
    let _ = writeln!(c, "        if (ins == UINT32_MAX) {{");
    let _ = writeln!(c, "            uint32_t fl = mg_ctrl_match(s->ctrl + g, MG_CTRL_DELETED);");
    let _ = writeln!(c, "            if (fl != 0u) ins = (g + (uint32_t)__builtin_ctz(fl)) & mask;");
    let _ = writeln!(c, "        }}");
    let _ = writeln!(c, "        if (em != 0u) {{");
    let _ = writeln!(c, "            uint32_t dst = ins != UINT32_MAX ? ins : (g + (uint32_t)__builtin_ctz(em)) & mask;");
    let _ = writeln!(c, "            s->keys[dst] = {k_ret}; s->hashes[dst] = h;");
    let _ = writeln!(c, "            mg_ctrl_set(s->ctrl, s->cap, dst, h2);");
    let _ = writeln!(c, "            s->len++;");
    let _ = writeln!(c, "            if (ins == UINT32_MAX) s->growth_left--; else s->tombstones--;");
    let _ = writeln!(c, "            return true;");
    let _ = writeln!(c, "        }}");
    let _ = writeln!(c, "        step += MG_GROUP; g = (g + step) & mask;");
    let _ = writeln!(c, "    }}");
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static inline bool mg_set_contains_{km}(mg_set_{km} *s, {kdecl} key) {{");
    let _ = writeln!(c, "    uint64_t h = {khash};");
    let _ = writeln!(c, "    uint32_t mask = s->mask;");
    let _ = writeln!(c, "    uint8_t h2 = (uint8_t)(h & 0x7Fu);");
    let _ = writeln!(c, "    uint32_t g = mg_probe_start(h, s->cap);");
    let _ = writeln!(c, "    uint32_t step = 0u;");
    let _ = writeln!(c, "    for (;;) {{");
    let _ = writeln!(c, "        uint32_t mm = mg_ctrl_match(s->ctrl + g, h2);");
    let _ = writeln!(c, "        while (mm != 0u) {{");
    let _ = writeln!(c, "            uint32_t idx = (g + (uint32_t)__builtin_ctz(mm)) & mask;");
    let _ = writeln!(c, "            mm &= mm - 1u;");
    let _ = writeln!(c, "            if (s->hashes[idx] == h && {keq}) return true;");
    let _ = writeln!(c, "        }}");
    let _ = writeln!(c, "        if (mg_ctrl_mask(s->ctrl + g) != 0u) return false;");
    let _ = writeln!(c, "        step += MG_GROUP; g = (g + step) & mask;");
    let _ = writeln!(c, "    }}");
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static inline bool mg_set_remove_{km}(mg_set_{km} *s, {kdecl} key) {{");
    let _ = writeln!(c, "    uint64_t h = {khash};");
    let _ = writeln!(c, "    uint32_t mask = s->mask;");
    let _ = writeln!(c, "    uint8_t h2 = (uint8_t)(h & 0x7Fu);");
    let _ = writeln!(c, "    uint32_t g = mg_probe_start(h, s->cap);");
    let _ = writeln!(c, "    uint32_t step = 0u;");
    let _ = writeln!(c, "    for (;;) {{");
    let _ = writeln!(c, "        uint32_t mm = mg_ctrl_match(s->ctrl + g, h2);");
    let _ = writeln!(c, "        while (mm != 0u) {{");
    let _ = writeln!(c, "            uint32_t idx = (g + (uint32_t)__builtin_ctz(mm)) & mask;");
    let _ = writeln!(c, "            mm &= mm - 1u;");
    let _ = writeln!(c, "            if (s->hashes[idx] == h && {keq}) {{");
    let _ = writeln!(c, "                mg_ctrl_set(s->ctrl, s->cap, idx, MG_CTRL_DELETED);");
    let _ = writeln!(c, "                s->len--; s->tombstones++;");
    let _ = writeln!(c, "                {k_rel_rm}s->keys[idx] = {kz}; s->hashes[idx] = 0u;");
    let _ = writeln!(c, "                return true;");
    let _ = writeln!(c, "            }}");
    let _ = writeln!(c, "        }}");
    let _ = writeln!(c, "        if (mg_ctrl_mask(s->ctrl + g) != 0u) return false;");
    let _ = writeln!(c, "        step += MG_GROUP; g = (g + step) & mask;");
    let _ = writeln!(c, "    }}");
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static int mg_set_key_cmp_{km}(const void *x, const void *y) {{");
    let _ = writeln!(c, "    {kdecl} a = *(const {kdecl} *)x, b = *(const {kdecl} *)y;");
    if *k == CType::Str {
        let _ = writeln!(c, "    return mg_str_compare(a, b);");
    } else {
        let _ = writeln!(c, "    return (a > b) - (a < b);");
    }
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static inline mg_slice_{km} mg_set_items_{km}(mg_set_{km} *s) {{");
    let _ = writeln!(c, "    if (s->len == 0u) return {};", ctx.slice(k, "NULL", "0", false));
    if ctx.growing.contains(k) {
        let _ = writeln!(c, "    {kdecl} *arr = ({kdecl} *)malloc((size_t)s->len * sizeof({kdecl}));");
        let _ = writeln!(c, "    if (__builtin_expect(!arr, 0)) mg_panic(\"out of memory\");");
        let _ = writeln!(c, "    int64_t out = 0;");
        let _ = writeln!(c, "    for (uint32_t i = 0; i < s->cap; ++i) {{ if (s->ctrl[i] < 0x80u) arr[out++] = {k_ret_items}; }}");
        let _ = writeln!(c, "    qsort(arr, (size_t)out, sizeof(*arr), mg_set_key_cmp_{km});");
        let _ = writeln!(c, "    return mg_list_{km}_new(arr, out, false, \"<runtime>\", INT64_C(0));");
    } else {
        let _ = writeln!(c, "    mg_slhdr_{km} *hdr = mg_slhdr_{km}_alloc((int64_t)s->len);");
        let _ = writeln!(c, "    int64_t out = 0;");
        let _ = writeln!(c, "    for (uint32_t i = 0; i < s->cap; ++i) {{ if (s->ctrl[i] < 0x80u) hdr->data[out++] = {k_ret_items}; }}");
        let _ = writeln!(c, "    qsort(hdr->data, (size_t)out, sizeof(*hdr->data), mg_set_key_cmp_{km});");
        let _ = writeln!(c, "    return (mg_slice_{km}){{ hdr->data, out, hdr }};");
    }
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static inline mg_set_{km} * mg_set_copy_{km}(mg_set_{km} *s) {{");
    let _ = writeln!(c, "    if (!s || s->len == 0u) return mg_set_new_{km}();");
    let _ = writeln!(c, "    mg_set_{km} *dst = (mg_set_{km} *)calloc(1u, sizeof(mg_set_{km}));");
    let _ = writeln!(c, "    if (__builtin_expect(!dst, 0)) mg_panic(\"out of memory\");");
    let _ = writeln!(c, "    uint32_t cap = s->cap;");
    let _ = writeln!(c, "    dst->rc = 1; dst->cap = cap; dst->mask = s->mask; dst->len = s->len;");
    let _ = writeln!(c, "    dst->growth_left = s->growth_left; dst->tombstones = s->tombstones;");
    let _ = writeln!(c, "    dst->keys = ({kdecl} *)calloc(cap, sizeof({kdecl}));");
    let _ = writeln!(c, "    dst->hashes = (uint64_t *)malloc((size_t)cap * sizeof(uint64_t));");
    let _ = writeln!(c, "    dst->ctrl = (uint8_t *)malloc((size_t)cap + (size_t)MG_GROUP);");
    let _ = writeln!(c, "    if (__builtin_expect(!dst->keys || !dst->hashes || !dst->ctrl, 0)) mg_panic(\"out of memory\");");
    let _ = writeln!(c, "    memcpy(dst->ctrl, s->ctrl, (size_t)cap + (size_t)MG_GROUP);");
    let _ = writeln!(c, "    memcpy(dst->hashes, s->hashes, (size_t)cap * sizeof(uint64_t));");
    if !k_rc {
        let _ = writeln!(c, "    memcpy(dst->keys, s->keys, (size_t)cap * sizeof({kdecl}));");
    } else {
        let _ = writeln!(c, "    for (uint32_t i = 0; i < cap; ++i) {{");
        let _ = writeln!(c, "        if (s->ctrl[i] < 0x80u) dst->keys[i] = mg_retain_{km}(s->keys[i]);");
        let _ = writeln!(c, "    }}");
    }
    let _ = writeln!(c, "    return dst;");
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static inline bool mg_set_eq_{km}(mg_set_{km} *a, mg_set_{km} *b) {{");
    let _ = writeln!(c, "    if (a == b) return true;");
    let _ = writeln!(c, "    if (!a || !b || a->len != b->len) return false;");
    let _ = writeln!(c, "    for (uint32_t i = 0; i < a->cap; ++i) {{");
    let _ = writeln!(c, "        if (a->ctrl[i] < 0x80u && !mg_set_contains_{km}(b, a->keys[i])) return false;");
    let _ = writeln!(c, "    }}");
    let _ = writeln!(c, "    return true;");
    let _ = writeln!(c, "}}");
}

fn emit_option_helper(c: &mut String, elem: &CType) {
    let m = elem.mangle();
    let decl = elem.c_decl();
    let eq_body = emit_val_eq_expr(elem, "a.val", "b.val");
    let _ = writeln!(c, "struct mg_opt_{m} {{ bool is_some; {decl} val; }};");
    let _ = writeln!(
        c,
        "static inline bool mg_opt_eq_{m}(mg_opt_{m} a, mg_opt_{m} b) {{ if (a.is_some != b.is_some) return false; if (!a.is_some) return true; return {eq_body}; }}"
    );
}

fn emit_pool_type(c: &mut String, elem: &CType) {
    let m = elem.mangle();
    let decl = elem.c_decl();
    let _ = writeln!(
        c,
        "struct mg_pool_{m} {{ uint64_t rc; {decl} *slots; uint32_t *gens; uint8_t *occupied; uint32_t *free_list; uint32_t free_top; uint32_t bump; uint32_t len; uint32_t cap; }};"
    );
}

fn emit_table_type(c: &mut String, elem: &CType) {
    let m = elem.mangle();
    let decl = elem.c_decl();
    let _ = writeln!(
        c,
        "struct mg_table_{m} {{ uint64_t rc; int64_t len; int64_t cap; {decl} *data; }};"
    );
}

fn emit_table_helper(c: &mut String, elem: &CType, ctx: &CEmitCtx) {
    let m = elem.mangle();
    let decl = elem.c_decl();
    let v_ret = ctx.retain(elem, "val");
    let elem_ret = ctx.retain(elem, "t->data[idx]");
    let old_rel = ctx.release_stmt(elem, "old");
    let eq_body = emit_val_eq_expr(elem, "a->data[i]", "b->data[i]");
    let _ = writeln!(c, "static inline mg_table_{m} * mg_table_new_{m}(void) {{");
    let _ = writeln!(c, "    mg_table_{m} *t = (mg_table_{m} *)calloc(1u, sizeof(mg_table_{m}));");
    let _ = writeln!(c, "    if (__builtin_expect(!t, 0)) mg_panic(\"out of memory\");");
    let _ = writeln!(c, "    t->rc = 1;");
    let _ = writeln!(c, "    return t;");
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static inline uint32_t mg_table_add_{m}(mg_table_{m} *t, {decl} val, const char *file, int64_t line) {{");
    let _ = writeln!(c, "    if (__builtin_expect(!t, 0)) mg_panic_at(file, line, \"null table\");");
    let _ = writeln!(c, "    if (__builtin_expect(t->len >= (int64_t)UINT32_MAX, 0)) mg_panic_at(file, line, \"table capacity overflow\");");
    let _ = writeln!(c, "    if (t->len >= t->cap) {{");
    let _ = writeln!(c, "        int64_t nc = t->cap > 0 ? t->cap * 2 : 8;");
    let _ = writeln!(c, "        if (nc > (int64_t)UINT32_MAX) nc = (int64_t)UINT32_MAX;");
    let _ = writeln!(c, "        {decl} *nd = ({decl} *)realloc(t->data, (size_t)nc * sizeof({decl}));");
    let _ = writeln!(c, "        if (__builtin_expect(!nd, 0)) mg_panic_at(file, line, \"out of memory\");");
    let _ = writeln!(c, "        t->data = nd; t->cap = nc;");
    let _ = writeln!(c, "    }}");
    let _ = writeln!(c, "    uint32_t idx = (uint32_t)t->len;");
    let _ = writeln!(c, "    t->data[t->len++] = {v_ret};");
    let _ = writeln!(c, "    return idx;");
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static inline {decl} mg_table_get_{m}(mg_table_{m} *t, int64_t idx, const char *file, int64_t line) {{");
    let _ = writeln!(c, "    if (__builtin_expect(!t || idx < 0 || idx >= t->len, 0)) mg_panic_at(file, line, \"table index out of bounds\");");
    let _ = writeln!(c, "    return {elem_ret};");
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static inline void mg_table_set_{m}(mg_table_{m} *t, int64_t idx, {decl} val, const char *file, int64_t line) {{");
    let _ = writeln!(c, "    if (__builtin_expect(!t || idx < 0 || idx >= t->len, 0)) mg_panic_at(file, line, \"table index out of bounds\");");
    let _ = writeln!(c, "    {decl} old = t->data[idx];");
    let _ = writeln!(c, "    t->data[idx] = {v_ret};");
    if !old_rel.is_empty() {
        let _ = writeln!(c, "    {old_rel}");
    } else {
        let _ = writeln!(c, "    (void)old;");
    }
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static inline {decl} * mg_table_elem_ptr_{m}(mg_table_{m} *t, int64_t idx, const char *file, int64_t line) {{");
    let _ = writeln!(c, "    if (__builtin_expect(!t || idx < 0 || idx >= t->len, 0)) mg_panic_at(file, line, \"table index out of bounds\");");
    let _ = writeln!(c, "    return &t->data[idx];");
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static inline mg_table_{m} * mg_table_copy_{m}(mg_table_{m} *t) {{");
    let _ = writeln!(c, "    mg_table_{m} *dst = mg_table_new_{m}();");
    let _ = writeln!(c, "    if (!t || t->len <= 0) return dst;");
    let _ = writeln!(c, "    dst->data = ({decl} *)malloc((size_t)t->len * sizeof({decl}));");
    let _ = writeln!(c, "    if (__builtin_expect(!dst->data, 0)) mg_panic(\"out of memory\");");
    let _ = writeln!(c, "    dst->len = t->len; dst->cap = t->len;");
    if !ctx.needs_rc(elem) {
        let _ = writeln!(c, "    memcpy(dst->data, t->data, (size_t)t->len * sizeof({decl}));");
    } else {
        let _ = writeln!(c, "    for (int64_t i = 0; i < t->len; ++i) dst->data[i] = mg_retain_{m}(t->data[i]);");
    }
    let _ = writeln!(c, "    return dst;");
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static inline bool mg_table_eq_{m}(mg_table_{m} *a, mg_table_{m} *b) {{");
    let _ = writeln!(c, "    if (a == b) return true;");
    let _ = writeln!(c, "    if (!a || !b || a->len != b->len) return false;");
    let _ = writeln!(c, "    for (int64_t i = 0; i < a->len; ++i) {{");
    let _ = writeln!(c, "        if (!({eq_body})) return false;");
    let _ = writeln!(c, "    }}");
    let _ = writeln!(c, "    return true;");
    let _ = writeln!(c, "}}");
}

fn emit_pool_helper(c: &mut String, elem: &CType, ctx: &CEmitCtx) {
    let m = elem.mangle();
    let decl = elem.c_decl();
    let z = elem.zero_expr();
    let v_ret = ctx.retain(elem, "val");
    let slot_ret = ctx.retain(elem, "p->slots[idx]");
    let _ = writeln!(c, "static inline mg_pool_{m} * mg_pool_new_{m}(int64_t raw_cap, const char *file, int64_t line) {{");
    let _ = writeln!(c, "    if (__builtin_expect((uint64_t)raw_cap > UINT32_MAX, 0)) mg_panic_at(file, line, \"invalid pool capacity\");");
    let _ = writeln!(c, "    uint32_t cap = (uint32_t)raw_cap;");
    let _ = writeln!(c, "    mg_pool_{m} *p = (mg_pool_{m} *)calloc(1u, sizeof(mg_pool_{m}));");
    let _ = writeln!(c, "    if (__builtin_expect(!p, 0)) mg_panic_at(file, line, \"out of memory\");");
    let _ = writeln!(c, "    p->rc = 1;");
    let _ = writeln!(c, "    p->cap = cap;");
    let _ = writeln!(c, "    if (cap > 0u) {{");
    let _ = writeln!(c, "        p->slots = ({decl} *)calloc(cap, sizeof({decl}));");
    let _ = writeln!(c, "        p->gens = (uint32_t *)calloc(cap, sizeof(uint32_t));");
    let _ = writeln!(c, "        p->occupied = (uint8_t *)calloc(cap, sizeof(uint8_t));");
    let _ = writeln!(c, "        p->free_list = (uint32_t *)calloc(cap, sizeof(uint32_t));");
    let _ = writeln!(c, "        if (__builtin_expect(!p->slots || !p->gens || !p->occupied || !p->free_list, 0)) mg_panic_at(file, line, \"out of memory\");");
    let _ = writeln!(c, "        for (uint32_t i = 0; i < cap; ++i) p->gens[i] = 1u;");
    let _ = writeln!(c, "    }}");
    let _ = writeln!(c, "    return p;");
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static inline mg_opt_id mg_pool_insert_{m}(mg_pool_{m} *p, {decl} val) {{");
    let _ = writeln!(c, "    if (p->len >= p->cap) return (mg_opt_id){{ false, UINT64_C(0) }};");
    let _ = writeln!(c, "    uint32_t idx = p->free_top > 0u ? p->free_list[--p->free_top] : p->bump++;");
    let _ = writeln!(c, "    p->slots[idx] = {v_ret};");
    let _ = writeln!(c, "    p->occupied[idx] = 1u;");
    let _ = writeln!(c, "    p->len++;");
    let _ = writeln!(c, "    mg_id id = (((uint64_t)p->gens[idx]) << 32) | (uint64_t)idx;");
    let _ = writeln!(c, "    return (mg_opt_id){{ true, id }};");
    let _ = writeln!(c, "}}");
    let opt_ty = CType::Option(Box::new(elem.clone()));
    let opt_decl = opt_ty.c_decl();
    let opt_none = opt_ty.zero_expr();
    let opt_some_get = if is_nullable_option(&opt_ty) {
        slot_ret.clone()
    } else {
        format!("(mg_opt_{m}){{ true, {slot_ret} }}")
    };
    let opt_some_remove = if is_nullable_option(&opt_ty) {
        "val".to_string()
    } else {
        format!("(mg_opt_{m}){{ true, val }}")
    };
    let _ = writeln!(c, "static inline {opt_decl} mg_pool_get_{m}(mg_pool_{m} *p, mg_id id) {{");
    let _ = writeln!(c, "    uint32_t idx = (uint32_t)(id & UINT64_C(0xFFFFFFFF));");
    let _ = writeln!(c, "    uint32_t gen = (uint32_t)(id >> 32);");
    let _ = writeln!(c, "    if (idx < p->cap && p->occupied[idx] && p->gens[idx] == gen) return {opt_some_get};");
    let _ = writeln!(c, "    return {opt_none};");
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static inline bool mg_pool_set_{m}(mg_pool_{m} *p, mg_id id, {decl} val) {{");
    let _ = writeln!(c, "    uint32_t idx = (uint32_t)(id & UINT64_C(0xFFFFFFFF));");
    let _ = writeln!(c, "    uint32_t gen = (uint32_t)(id >> 32);");
    if ctx.needs_rc(elem) {
        let _ = writeln!(c, "    if (idx < p->cap && p->occupied[idx] && p->gens[idx] == gen) {{ {decl} mg_old = p->slots[idx]; p->slots[idx] = {v_ret}; mg_release_{m}(mg_old); return true; }}");
    } else {
        let _ = writeln!(c, "    if (idx < p->cap && p->occupied[idx] && p->gens[idx] == gen) {{ p->slots[idx] = val; return true; }}");
    }
    let _ = writeln!(c, "    return false;");
    let _ = writeln!(c, "}}");
    let _ = writeln!(c, "static inline {opt_decl} mg_pool_remove_{m}(mg_pool_{m} *p, mg_id id) {{");
    let _ = writeln!(c, "    uint32_t idx = (uint32_t)(id & UINT64_C(0xFFFFFFFF));");
    let _ = writeln!(c, "    uint32_t gen = (uint32_t)(id >> 32);");
    let _ = writeln!(c, "    if (idx < p->cap && p->occupied[idx] && p->gens[idx] == gen) {{");
    let _ = writeln!(c, "        {decl} val = p->slots[idx];");
    let _ = writeln!(c, "        p->slots[idx] = {z};");
    let _ = writeln!(c, "        p->occupied[idx] = 0u;");
    let _ = writeln!(c, "        uint32_t ng = p->gens[idx] + 1u;");
    let _ = writeln!(c, "        p->gens[idx] = ng == 0u ? 1u : ng;");
    let _ = writeln!(c, "        p->free_list[p->free_top++] = idx;");
    let _ = writeln!(c, "        p->len--;");
    let _ = writeln!(c, "        return {opt_some_remove};");
    let _ = writeln!(c, "    }}");
    let _ = writeln!(c, "    return {opt_none};");
    let _ = writeln!(c, "}}");
}

fn ensure_type_emitted(
    ty: &CType,
    emitted: &mut HashSet<String>,
    structs: &HashMap<&str, &MirStruct>,
    enums: &HashMap<&str, &MirEnum>,
    c: &mut String,
) {
    let key = ty.mangle();
    if emitted.contains(&key) {
        return;
    }
    match ty {
        CType::Result(ok, err) => {
            ensure_type_emitted(ok, emitted, structs, enums, c);
            ensure_type_emitted(err, emitted, structs, enums, c);
            if emitted.insert(key) {
                let decl = ty.c_decl();
                let _ = writeln!(c, "struct {decl} {{ bool is_ok; union {{ {} val; {} err; }}; }};", ok.c_decl(), err.c_decl());
                let ok_eq = emit_val_eq_expr(ok, "a.val", "b.val");
                let err_eq = emit_val_eq_expr(err, "a.err", "b.err");
                let _ = writeln!(c, "static inline bool mg_eq_{}({decl} a, {decl} b) {{ return a.is_ok == b.is_ok && (a.is_ok ? {ok_eq} : {err_eq}); }}", ty.mangle());
            }
        }
        CType::Option(inner) if matches!(**inner, CType::ArenaRef(_)) => {
            ensure_type_emitted(inner, emitted, structs, enums, c);
            emitted.insert(key);
        }
        CType::Option(inner) => {
            ensure_type_emitted(inner, emitted, structs, enums, c);
            if emitted.insert(key) {
                emit_option_helper(c, inner);
            }
        }
        CType::Array(elem, n) => {
            ensure_type_emitted(elem, emitted, structs, enums, c);
            if emitted.insert(key) {
                let decl = ty.c_decl();
                let elem_decl = elem.c_decl();
                let eq = emit_val_eq_expr(elem, "a.data[i]", "b.data[i]");
                let _ = writeln!(c, "struct {decl} {{ {elem_decl} data[{n}]; }};");
                let _ = writeln!(c, "static inline bool mg_eq_{decl}({decl} a, {decl} b) {{ for (size_t i = 0; i < {n}; i++) if (!({eq})) return false; return true; }}");
            }
        }
        CType::Struct(sname) => {
            if let Some(sd) = structs.get(sname.as_str()) {
                for (_, ft) in &sd.fields {
                    ensure_type_emitted(&CType::from_mir(ft), emitted, structs, enums, c);
                }
                if emitted.insert(key) {
                    let _ = writeln!(c, "struct mg_s_{sname} {{");
                    if sd.fields.is_empty() {
                        c.push_str("    uint8_t mg_empty;\n");
                    } else {
                        for (fname, ft) in &sd.fields {
                            let cty = CType::from_mir(ft).c_decl();
                            let _ = writeln!(c, "    {cty} mg_f_{fname};");
                        }
                    }
                    let _ = writeln!(c, "}};");
                    let conds: Vec<String> = sd
                        .fields
                        .iter()
                        .map(|(fname, ft)| {
                            let fcty = CType::from_mir(ft);
                            emit_val_eq_expr(&fcty, &format!("a.mg_f_{fname}"), &format!("b.mg_f_{fname}"))
                        })
                        .collect();
                    let eq_body = if conds.is_empty() { "true".to_string() } else { conds.join(" && ") };
                    let _ = writeln!(
                        c,
                        "static inline bool mg_s_eq_{sname}(mg_s_{sname} a, mg_s_{sname} b) {{ return {eq_body}; }}\n"
                    );
                }
            }
        }
        CType::Enum(ename) => {
            if let Some(ed) = enums.get(ename.as_str()) {
                if !ed.has_payload() {
                    if emitted.insert(key) {
                        let _ = writeln!(
                            c,
                            "static inline bool mg_e_eq_{ename}(mg_e_{ename} a, mg_e_{ename} b) {{ return a == b; }}\n"
                        );
                    }
                    return;
                }
                for (_, fields) in &ed.variants {
                    for ft in fields {
                        ensure_type_emitted(&CType::from_mir(ft), emitted, structs, enums, c);
                    }
                }
                if emitted.insert(key) {
                    let _ = writeln!(c, "struct mg_e_{ename} {{");
                    c.push_str("    uint32_t tag;\n");
                    c.push_str("    union {\n");
                    for (vi, (_, fields)) in ed.variants.iter().enumerate() {
                        if fields.is_empty() {
                            continue;
                        }
                        c.push_str("        struct {\n");
                        for (fi, ft) in fields.iter().enumerate() {
                            let cty = CType::from_mir(ft).c_decl();
                            let _ = writeln!(c, "            {cty} f{fi};");
                        }
                        let _ = writeln!(c, "        }} v{vi};");
                    }
                    c.push_str("    } u;\n");
                    c.push_str("};\n");
                    let _ = writeln!(c, "static inline bool mg_e_eq_{ename}(mg_e_{ename} a, mg_e_{ename} b) {{");
                    c.push_str("    if (a.tag != b.tag) return false;\n");
                    c.push_str("    switch (a.tag) {\n");
                    for (vi, (_, fields)) in ed.variants.iter().enumerate() {
                        if fields.is_empty() {
                            let _ = writeln!(c, "        case UINT32_C({vi}): return true;");
                        } else {
                            let conds: Vec<String> = fields
                                .iter()
                                .enumerate()
                                .map(|(fi, ft)| {
                                    let fcty = CType::from_mir(ft);
                                    emit_val_eq_expr(
                                        &fcty,
                                        &format!("a.u.v{vi}.f{fi}"),
                                        &format!("b.u.v{vi}.f{fi}"),
                                    )
                                })
                                .collect();
                            let _ = writeln!(c, "        case UINT32_C({vi}): return {};", conds.join(" && "));
                        }
                    }
                    c.push_str("        default: return false;\n    }\n}\n\n");
                }
            }
        }
        _ => {}
    }
}

fn expr_uses_sqrt(e: &MirExpr) -> bool {
    match &e.kind {
        MirExprKind::Intrinsic { name, args } => {
            matches!(name.as_str(), "sqrt" | "sin" | "cos" | "fma" | "simd_fma") || args.iter().any(expr_uses_sqrt)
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
        | MirExprKind::DeepClone(expr) => expr_uses_sqrt(expr),
        MirExprKind::ConstructWrapper { payload: Some(expr), .. } => expr_uses_sqrt(expr),
        MirExprKind::BinOp { lhs, rhs, .. }
        | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
        | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
        | MirExprKind::PoolInsert { pool: lhs, val: rhs }
        | MirExprKind::PoolGet { pool: lhs, id: rhs }
        | MirExprKind::PoolRemove { pool: lhs, id: rhs } => expr_uses_sqrt(lhs) || expr_uses_sqrt(rhs),
        MirExprKind::PoolSet { pool, id, val } => expr_uses_sqrt(pool) || expr_uses_sqrt(id) || expr_uses_sqrt(val),
        MirExprKind::If { cond, then_expr, else_expr } => {
            expr_uses_sqrt(cond) || expr_uses_sqrt(then_expr) || expr_uses_sqrt(else_expr)
        }
        MirExprKind::Construct { fields, .. }
        | MirExprKind::ConstructEnum { fields, .. }
        | MirExprKind::ListLit(fields)
        | MirExprKind::Interp(fields) => fields.iter().any(expr_uses_sqrt),
        MirExprKind::MapLit(entries) => entries.iter().any(|(k, v)| expr_uses_sqrt(k) || expr_uses_sqrt(v)),
        MirExprKind::Call { args, .. } => args.iter().any(|a| expr_uses_sqrt(&a.expr)),
        _ => false,
    }
}

fn place_has_index(place: &MirPlace) -> bool {
    match place {
        MirPlace::Local(_) => false,
        MirPlace::Field(base, ..) => place_has_index(base),
        MirPlace::Index(..) => true,
    }
}

fn place_uses_sqrt(place: &MirPlace) -> bool {
    match place {
        MirPlace::Local(_) => false,
        MirPlace::Field(base, ..) => place_uses_sqrt(base),
        MirPlace::Index(base, idx, ..) => place_uses_sqrt(base) || expr_uses_sqrt(idx),
    }
}

fn stmts_use_sqrt(stmts: &[MirStmt]) -> bool {
    stmts.iter().any(|s| match s {
        MirStmt::Assign { expr, .. }
        | MirStmt::Expr(expr)
        | MirStmt::Assert { cond: expr, .. } => expr_uses_sqrt(expr),
        MirStmt::PlaceSet { place, val, .. } => place_uses_sqrt(place) || expr_uses_sqrt(val),
        MirStmt::SliceSet { slice, idx, val, .. } => expr_uses_sqrt(slice) || expr_uses_sqrt(idx) || expr_uses_sqrt(val),
        MirStmt::If { cond, then_body, else_body } => {
            expr_uses_sqrt(cond) || stmts_use_sqrt(then_body) || stmts_use_sqrt(else_body)
        }
        MirStmt::While { cond, step, body } => {
            expr_uses_sqrt(cond) || stmts_use_sqrt(step) || stmts_use_sqrt(body)
        }
        MirStmt::Match { scrutinee, arms } => {
            expr_uses_sqrt(scrutinee) || arms.iter().any(|a| stmts_use_sqrt(&a.body))
        }
        MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } => stmts_use_sqrt(body),
        MirStmt::LockScope { mutex, body, .. } => expr_uses_sqrt(mutex) || stmts_use_sqrt(body),
        MirStmt::Spawn { args, .. } => args.iter().any(expr_uses_sqrt),
        MirStmt::Return { val: Some(e), .. } => expr_uses_sqrt(e),
        _ => false,
    })
}

fn ffi_c_type(ty: &Type) -> &'static str {
    match ty {
        Type::I8 => "int8_t",
        Type::I16 => "int16_t",
        Type::I32 => "int32_t",
        Type::I64 => "int64_t",
        Type::U8 => "uint8_t",
        Type::U16 => "uint16_t",
        Type::U32 => "uint32_t",
        Type::U64 => "uint64_t",
        Type::F32 => "float",
        Type::F64 => "double",
        Type::Bool => "bool",
        Type::Void => "void",
        Type::Str => "const char *",
        _ => "int64_t",
    }
}

fn emit_c_str_and_clock_helpers(c: &mut String) {
    rc::emit_str_runtime(c);
    c.push_str(r#"static inline const char *mg_ffi_to_cstr(mg_str s, char *sbuf, size_t scap, char **heap_out) {
    int64_t n = mg_str_len(s);
    const char *p = mg_str_ptr(&s);
    if (n <= 0) {
        sbuf[0] = '\0';
        return sbuf;
    }
    if ((size_t)n < scap) {
        memcpy(sbuf, p, (size_t)n);
        sbuf[n] = '\0';
        return sbuf;
    }
    char *h = (char *)malloc((size_t)n + 1u);
    if (__builtin_expect(!h, 0)) mg_panic("out of memory");
    memcpy(h, p, (size_t)n);
    h[n] = '\0';
    *heap_out = h;
    return h;
}
"#);
    c.push_str("static inline int64_t mg_clock_us(void) {\n    struct timespec ts;\n    clock_gettime(CLOCK_MONOTONIC, &ts);\n    return (int64_t)ts.tv_sec * INT64_C(1000000) + (int64_t)(ts.tv_nsec / 1000L);\n}\n");
    c.push_str("static inline int64_t mg_now_ms(void) {\n    struct timespec ts;\n    clock_gettime(CLOCK_REALTIME, &ts);\n    return (int64_t)ts.tv_sec * INT64_C(1000) + (int64_t)(ts.tv_nsec / 1000000L);\n}\n");
    c.push_str("static inline void mg_sleep_ms_blocking(int64_t ms) {\n    if (ms <= 0) return;\n    struct timespec req;\n    req.tv_sec = (time_t)(ms / INT64_C(1000));\n    req.tv_nsec = (long)((ms % INT64_C(1000)) * INT64_C(1000000));\n    struct timespec rem;\n    while (nanosleep(&req, &rem) < 0 && errno == EINTR) req = rem;\n}\n");
    emit_sched_workers(c);
}

fn emit_c_fs_helpers_decls(c: &mut String) {
    c.push_str(
        "extern char *mg_path(mg_str path);\n\
extern uint64_t mg_fs_open(mg_str path, int flags);\n\
extern const char *mg_fs_open_rw(mg_str path, uint64_t *out);\n\
extern const char *mg_fs_pread_raw(uint64_t id, int64_t offset, int64_t len, uint8_t **out_data, int64_t *out_len);\n\
extern const char *mg_fs_pwrite(uint64_t id, int64_t offset, const uint8_t *data, int64_t len, int64_t *out);\n\
extern const char *mg_fs_size(uint64_t id, int64_t *out);\n\
extern const char *mg_fs_read_bytes_raw(mg_str path, uint8_t **out_data, int64_t *out_len);\n\
extern const char *mg_fs_write_bytes(mg_str path, const uint8_t *data, int64_t len, int64_t *out);\n\
extern bool mg_env_get_raw(mg_str key, mg_str *out);\n\
extern int64_t mg_fs_write_i64_buf(uint64_t id, const int64_t *data, int64_t cap, int64_t count);\n\
extern int64_t mg_fs_read_i64_buf(uint64_t id, int64_t *data, int64_t cap, int64_t count);\n\
extern int64_t mg_fs_sync(uint64_t id);\n\
extern void mg_fs_close(uint64_t id);\n\
extern int64_t mg_fs_remove(mg_str path);\n\n",
    );
}

fn emit_c_fs_helpers_impl(c: &mut String, external: bool) {
    let q_inline = if external { "" } else { "static inline " };
    let q_fn = if external { "" } else { "static " };
    let body = r#"typedef struct mg_file {
    uint64_t id;
    int fd;
    struct mg_file *next;
} mg_file;

static pthread_mutex_t mg_files_mu = PTHREAD_MUTEX_INITIALIZER;
static mg_file *mg_files;
static uint64_t mg_last_file;

static inline mg_file **mg_file_slot(uint64_t id) {
    mg_file **slot = &mg_files;
    while (*slot && (*slot)->id != id) slot = &(*slot)->next;
    return slot;
}

static inline int mg_file_fd(uint64_t id) {
    pthread_mutex_lock(&mg_files_mu);
    mg_file *file = *mg_file_slot(id);
    int fd = file ? file->fd : -1;
    pthread_mutex_unlock(&mg_files_mu);
    return fd;
}

__QI__char *mg_path(mg_str path) {
    int64_t len = mg_str_len(path);
    const char *sp = mg_str_ptr(&path);
    if (len && memchr(sp, 0, (size_t)len)) return NULL;
    char *p = malloc((size_t)len + 1);
    if (__builtin_expect(!p, 0)) mg_panic("out of memory");
    if (len) memcpy(p, sp, (size_t)len);
    p[len] = 0;
    return p;
}

__QI__uint64_t mg_fs_open(mg_str path, int flags) {
    char *p = mg_path(path);
    if (__builtin_expect(!p, 0)) mg_panic("cannot open file");
    int fd = open(p, flags | O_CLOEXEC, 0644);
    free(p);
    if (__builtin_expect(fd < 0, 0)) mg_panic("cannot open file");
    (void)fcntl(fd, F_SETFD, FD_CLOEXEC);
    mg_file *file = malloc(sizeof(*file));
    if (__builtin_expect(!file, 0)) {
        close(fd);
        mg_panic("out of memory");
    }
    pthread_mutex_lock(&mg_files_mu);
    if (__builtin_expect(mg_last_file == UINT64_MAX, 0)) {
        pthread_mutex_unlock(&mg_files_mu);
        close(fd);
        free(file);
        mg_panic("cannot open file");
    }
    *file = (mg_file){ ++mg_last_file, fd, mg_files };
    mg_files = file;
    uint64_t id = file->id;
    pthread_mutex_unlock(&mg_files_mu);
    return id;
}

__QI__const char *mg_fs_open_rw(mg_str path, uint64_t *out) {
    char *p = mg_path(path);
    if (!p) return "invalid path";
    int fd = open(p, O_RDWR | O_CREAT | O_CLOEXEC, 0644);
    free(p);
    if (fd < 0) return "cannot open file";
    (void)fcntl(fd, F_SETFD, FD_CLOEXEC);
    mg_file *file = malloc(sizeof(*file));
    if (!file) {
        close(fd);
        return "out of memory";
    }
    pthread_mutex_lock(&mg_files_mu);
    if (mg_last_file == UINT64_MAX) {
        pthread_mutex_unlock(&mg_files_mu);
        close(fd);
        free(file);
        return "too many open files";
    }
    *file = (mg_file){ ++mg_last_file, fd, mg_files };
    mg_files = file;
    uint64_t id = file->id;
    pthread_mutex_unlock(&mg_files_mu);
    *out = id;
    return NULL;
}

__QF__const char *mg_fs_pread_raw(uint64_t id, int64_t offset, int64_t len, uint8_t **out_data, int64_t *out_len) {
    if (offset < 0 || len < 0) return "invalid offset or length";
    int fd = mg_file_fd(id);
    if (fd < 0) return "file is closed";
    if (len == 0) {
        *out_data = NULL;
        *out_len = 0;
        return NULL;
    }
    uint8_t *buf = (uint8_t *)malloc((size_t)len);
    if (!buf) return "out of memory";
    int64_t got = 0;
    while (got < len) {
        ssize_t r = pread(fd, buf + got, (size_t)(len - got), (off_t)(offset + got));
        if (r == 0) break;
        if (r < 0 && errno == EINTR) continue;
        if (r < 0) {
            free(buf);
            return "pread failed";
        }
        got += (int64_t)r;
    }
    *out_data = buf;
    *out_len = got;
    return NULL;
}

__QF__const char *mg_fs_pwrite(uint64_t id, int64_t offset, const uint8_t *data, int64_t len, int64_t *out) {
    if (offset < 0) return "invalid offset";
    int fd = mg_file_fd(id);
    if (fd < 0) return "file is closed";
    int64_t written = 0;
    while (written < len) {
        ssize_t w = pwrite(fd, data + written, (size_t)(len - written), (off_t)(offset + written));
        if (w < 0 && errno == EINTR) continue;
        if (w <= 0) return "pwrite failed";
        written += (int64_t)w;
    }
    *out = written;
    return NULL;
}

__QI__const char *mg_fs_size(uint64_t id, int64_t *out) {
    int fd = mg_file_fd(id);
    if (fd < 0) return "file is closed";
    struct stat st;
    if (fstat(fd, &st) != 0) return "fstat failed";
    *out = (int64_t)st.st_size;
    return NULL;
}

__QF__const char *mg_fs_read_bytes_raw(mg_str path, uint8_t **out_data, int64_t *out_len) {
    char *p = mg_path(path);
    if (!p) return "cannot open file";
    int fd = open(p, O_RDONLY | O_CLOEXEC);
    free(p);
    if (fd < 0) return "cannot open file";
    (void)fcntl(fd, F_SETFD, FD_CLOEXEC);
    struct stat st;
    size_t cap = 0;
    if (fstat(fd, &st) == 0 && S_ISREG(st.st_mode) && st.st_size > 0 && (uint64_t)st.st_size <= SIZE_MAX) {
        cap = (size_t)st.st_size;
    }
    uint8_t *buf = cap ? malloc(cap) : NULL;
    if (cap && !buf) {
        close(fd);
        return "out of memory";
    }
    size_t len = 0;
    for (;;) {
        uint8_t extra;
        size_t room = cap - len;
        if (room > PTRDIFF_MAX) room = PTRDIFF_MAX;
        ssize_t r = read(fd, room ? buf + len : &extra, room ? room : 1);
        if (r < 0 && errno == EINTR) continue;
        if (r < 0) {
            free(buf);
            close(fd);
            return "cannot read file";
        }
        if (r == 0) break;
        if (room == 0) {
            if (cap > (size_t)INT64_MAX / 2 || cap > SIZE_MAX / 2) {
                free(buf);
                close(fd);
                return "cannot read file";
            }
            size_t next_cap = cap ? cap * 2 : 4096;
            uint8_t *next = realloc(buf, next_cap);
            if (!next) {
                free(buf);
                close(fd);
                return "out of memory";
            }
            buf = next;
            cap = next_cap;
            buf[len] = extra;
        }
        len += (size_t)r;
    }
    if (close(fd) != 0) {
        free(buf);
        return "cannot read file";
    }
    *out_data = buf;
    *out_len = (int64_t)len;
    return NULL;
}

__QF__const char *mg_fs_write_bytes(mg_str path, const uint8_t *data, int64_t len, int64_t *out) {
    char *p = mg_path(path);
    if (!p) return "cannot open file";
    int fd = open(p, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644);
    free(p);
    if (fd < 0) return "cannot open file";
    (void)fcntl(fd, F_SETFD, FD_CLOEXEC);
    int64_t written = 0;
    while (written < len) {
        ssize_t w = write(fd, data + written, (size_t)(len - written));
        if (w < 0 && errno == EINTR) continue;
        if (w <= 0) {
            close(fd);
            return "cannot write file";
        }
        written += (int64_t)w;
    }
    if (close(fd) != 0) return "cannot write file";
    *out = written;
    return NULL;
}

__QI__bool mg_env_get_raw(mg_str key, mg_str *out) {
    int64_t klen = mg_str_len(key);
    const char *kp = mg_str_ptr(&key);
    if (klen > 0 && memchr(kp, '\0', (size_t)klen) != NULL) return false;
    char *cstr = (char *)malloc((size_t)klen + 1u);
    if (__builtin_expect(!cstr, 0)) mg_panic("out of memory");
    if (klen > 0) memcpy(cstr, kp, (size_t)klen);
    cstr[klen] = '\0';
    const char *val = getenv(cstr);
    free(cstr);
    if (!val) return false;
    *out = mg_str_from_bytes(val, (int64_t)strlen(val));
    return true;
}

__QI__int64_t mg_fs_write_i64_buf(uint64_t id, const int64_t *data, int64_t cap, int64_t count) {
    int fd = mg_file_fd(id);
    if (__builtin_expect(fd < 0, 0)) mg_panic("invalid file handle");
    if (count <= 0) return 0;
    if (count > cap) count = cap;
    const uint8_t *p = (const uint8_t *)data;
    size_t rem = (size_t)count * sizeof(*data);
    while (rem) {
        ssize_t w = write(fd, p, rem);
        if (w < 0 && errno == EINTR) continue;
        if (__builtin_expect(w <= 0, 0)) mg_panic("file write failed");
        p += (size_t)w;
        rem -= (size_t)w;
    }
    return count;
}

__QF__int64_t mg_fs_read_i64_buf(uint64_t id, int64_t *data, int64_t cap, int64_t count) {
    int fd = mg_file_fd(id);
    if (__builtin_expect(fd < 0, 0)) mg_panic("invalid file handle");
    if (count <= 0) return 0;
    if (count > cap) count = cap;
    int64_t words[8192];
    int64_t done = 0;
    while (done < count) {
        size_t want = (size_t)(count - done) * sizeof(*data);
        if (want > sizeof(words)) want = sizeof(words);
        size_t got = 0;
        while (got < want) {
            ssize_t r = read(fd, (uint8_t *)words + got, want - got);
            if (r == 0) break;
            if (r < 0 && errno == EINTR) continue;
            if (__builtin_expect(r < 0, 0)) mg_panic("file read failed");
            got += (size_t)r;
        }
        size_t full = got / sizeof(*data);
        memcpy(data + done, words, full * sizeof(*data));
        done += (int64_t)full;
        if (got < want) break;
    }
    return done;
}

__QI__int64_t mg_fs_sync(uint64_t id) {
    int fd = mg_file_fd(id);
    return fd >= 0 && fsync(fd) == 0 ? 0 : -1;
}

__QI__void mg_fs_close(uint64_t id) {
    pthread_mutex_lock(&mg_files_mu);
    mg_file **slot = mg_file_slot(id);
    mg_file *file = *slot;
    if (file) *slot = file->next;
    pthread_mutex_unlock(&mg_files_mu);
    if (!file) return;
    close(file->fd);
    free(file);
}

__QI__int64_t mg_fs_remove(mg_str path) {
    char *p = mg_path(path);
    if (!p) return -1;
    int rc = unlink(p);
    free(p);
    return rc == 0 ? 0 : -1;
}

"#;
    c.push_str(&body.replace("__QI__", q_inline).replace("__QF__", q_fn));
}

fn emit_c_str_and_sys_helpers(c: &mut String) {
    emit_c_str_and_clock_helpers(c);
    emit_c_fs_helpers_impl(c, false);
}

fn emit_sched_workers(c: &mut String) {
    c.push_str(
        "#if defined(__linux__)\n\
#include <sched.h>\n\
#endif\n\
static __attribute__((unused)) int64_t mg_sched_workers(void) {\n\
    const char *env = getenv(\"MAGIC_THREADS\");\n\
    if (env && *env) {\n\
        long v = strtol(env, NULL, 10);\n\
        if (v >= 1 && v <= 256) return (int64_t)v;\n\
    }\n\
    long n = 0;\n\
#if defined(__linux__)\n\
    cpu_set_t set;\n\
    CPU_ZERO(&set);\n\
    if (sched_getaffinity(0, sizeof(set), &set) == 0) n = (long)CPU_COUNT(&set);\n\
#endif\n\
    if (n < 1) n = sysconf(_SC_NPROCESSORS_ONLN);\n\
    if (n < 1) n = 1;\n\
    if (n > 256) n = 256;\n\
    return (int64_t)n;\n\
}\n\n",
    );
}
fn emit_context_decls(c: &mut String, uses_threads: bool) {
    c.push_str("typedef struct mg_context mg_context;\n");
    c.push_str("extern mg_context *mg_retain_context(mg_context *ctx);\nextern void mg_release_context(mg_context *ctx);\n");
    c.push_str("static inline void mg_drop_context(mg_context **ctx) { mg_release_context(*ctx); }\n");
    c.push_str("extern mg_context *mg_context_new(mg_context *parent, bool timed, int64_t ms);\n");
    c.push_str("extern void mg_context_lock(void);\nextern void mg_context_unlock(void);\n");
    c.push_str("extern const char *mg_context_error_locked(mg_context *ctx);\nextern const char *mg_context_error(mg_context *ctx);\n");
    c.push_str("extern void mg_context_cancel(mg_context *ctx);\nextern int64_t mg_context_remaining(mg_context *ctx);\n");
    c.push_str("extern const char *mg_context_sleep(mg_context *ctx, int64_t ms);\n");
    if uses_threads {
        c.push_str("extern void mg_context_park(mg_context *ctx, pthread_mutex_t *mu, mg_waitq *queue);\n");
    }
}

fn emit_rt_module_decls(
    c: &mut String,
    uses_telemetry: bool,
    has_commands: bool,
    uses_json: bool,
    uses_crypto: bool,
    uses_sysops: bool,
    uses_net: bool,
) {
    if uses_telemetry {
        c.push_str("extern __attribute__((cold)) mg_str mg_runtime_stats_json(void);\n");
    }
    if has_commands {
        c.push_str(
            "extern int mg_argc;\n\
extern char **mg_argv;\n\
extern const char *mg_cli_args_fill(mg_str *data);\n\
extern const char *mg_cli_read_stdin(mg_str *out);\n\
extern const char *mg_cli_stdin_read_line(mg_str *out, bool *has_line);\n\
extern const char *mg_cli_eprint(mg_str text, int64_t *out);\n\
extern const char *mg_cli_fs_read_text(mg_str path, mg_str *out);\n\
extern const char *mg_cli_fs_write_text(mg_str path, mg_str text, int64_t *out);\n\
extern const char *mg_cli_fs_write_text_sync(mg_str path, mg_str text, int64_t *out);\n\
extern const char *mg_cli_fs_append_text(mg_str path, mg_str text, int64_t *out);\n\
extern const char *mg_cli_fs_rename(mg_str from, mg_str to, bool *out);\n\
extern const char *mg_cli_fs_hard_link(mg_str src, mg_str dst, bool *out);\n\
extern const char *mg_cli_fs_mtime_ms(mg_str path, int64_t *out);\n\
extern const char *mg_cli_fs_exists(mg_str path, bool *out);\n",
        );
    }
    if uses_json {
        c.push_str(include_str!("release_c/json.h"));
    }
    if uses_crypto {
        c.push_str(include_str!("release_c/crypto.h"));
    }
    if uses_sysops {
        c.push_str(
            "extern bool mg_signal_should_stop(void);\n\
extern const char *mg_rand_bytes_raw(int64_t n, uint8_t **out_data, int64_t *out_len);\n\
extern uint64_t mg_rand_u64(void);\n\
extern const char *mg_fs_mkdir_all(mg_str path);\n\
extern const char *mg_fs_list_dir_raw(mg_str path, mg_str **out_items, int64_t *out_len);\n\
extern bool mg_fs_is_dir(mg_str path);\n\
extern const char *mg_fs_stat_size(mg_str path, int64_t *out);\n\
extern const char *mg_fs_chmod(mg_str path, int64_t mode);\n\
extern const char *mg_fs_create_private(mg_str path, const uint8_t *data, int64_t len, int64_t *out);\n\
extern const char *mg_fs_write_atomic(mg_str path, const uint8_t *data, int64_t len, int64_t *out);\n\
extern void mg_sysops_cleanup(void);\n\
extern const char *mg_exec_spawn_raw(mg_str cmd, const mg_str *args, int64_t argc, mg_str cwd, const mg_str *env_keys, const mg_str *env_vals, int64_t env_count, bool clean_env, mg_str stdin_text, int64_t *out_handle);\n\
extern bool mg_proc_exec_kill(int64_t handle);\n\
extern bool mg_exec_kill(int64_t handle);\n\
extern const char *mg_exec_wait_raw(int64_t handle, int64_t timeout_ms, int64_t max_bytes, int64_t *out_code, mg_str *out_stdout, mg_str *out_stderr);\n\
extern const char *mg_exec_run_ctx_raw(mg_context *context, mg_str cmd, const mg_str *args, int64_t argc, mg_str cwd, const mg_str *env_keys, const mg_str *env_vals, int64_t env_count, mg_str stdin_text, int64_t *out_code, mg_str *out_stdout, mg_str *out_stderr);\n\
extern const char *mg_exec_run_ex_raw(mg_str cmd, const mg_str *args, int64_t argc, mg_str cwd, const mg_str *env_keys, const mg_str *env_vals, int64_t env_count, mg_str stdin_text, int64_t timeout_ms, int64_t *out_code, mg_str *out_stdout, mg_str *out_stderr);\n\
extern const char *mg_exec_run_raw(mg_str cmd, const mg_str *args, int64_t argc, mg_str stdin_text, int64_t timeout_ms, int64_t *out_code, mg_str *out_stdout, mg_str *out_stderr);\n",
        );
    }
    if uses_net {
        c.push_str(include_str!("release_c/net.h"));
    }
}

enum CProgramUnits {
    Single(String),
    Sharded {
        rt_hdr: String,
        rt_c: String,
        magic_hdr: String,
        helpers_c: String,
        shards: Vec<String>,
    },
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn sharded_count_for(
    eligible_count: usize,
    lib_mode: bool,
    single_tu: bool,
    lto: bool,
    override_shards: Option<&str>,
    avail: usize,
) -> Option<usize> {
    if lib_mode || eligible_count < 48 || single_tu || lto {
        return None;
    }
    if let Some(raw) = override_shards {
        if let Ok(n) = raw.trim().parse::<usize>() {
            if n >= 2 {
                return Some(n.min(32));
            }
        }
    }
    Some((eligible_count / 24).min(avail).min(24).max(2))
}

fn sharded_count(eligible_count: usize, lib_mode: bool) -> Option<usize> {
    let single_tu = std::env::var("MAGIC_CC_SINGLE_TU").ok().as_deref() == Some("1");
    let lto = std::env::var("MAGIC_CC_LTO").ok().as_deref() == Some("1");
    let override_shards = std::env::var("MAGIC_CC_SHARDS").ok();
    let avail = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    sharded_count_for(
        eligible_count,
        lib_mode,
        single_tu,
        lto,
        override_shards.as_deref(),
        avail,
    )
}

fn sharded_worker_count(misses: usize, avail: usize) -> usize {
    misses.min(avail).min(24).max(1)
}

fn emit_rt_hdr_and_src(
    uses_threads: bool,
    uses_telemetry: bool,
    has_commands: bool,
    uses_utf8: bool,
    uses_json: bool,
    uses_crypto: bool,
    uses_sysops: bool,
    uses_net: bool,
) -> (String, String) {
    let mut hdr = String::with_capacity(16384);
    hdr.push_str("#define _GNU_SOURCE\n");
    hdr.push_str("#define MG_MULTI_TU 1\n");
    hdr.push_str("#pragma STDC FP_CONTRACT OFF\n");
    hdr.push_str("#ifndef MG_API\n#define MG_API\n#endif\n");
    hdr.push_str("#include <errno.h>\n");
    hdr.push_str("#include <fcntl.h>\n");
    hdr.push_str("#include <sys/stat.h>\n");
    hdr.push_str("#include <math.h>\n");
    hdr.push_str("#include <pthread.h>\n");
    hdr.push_str("#include <signal.h>\n");
    hdr.push_str("#include <stdbool.h>\n");
    hdr.push_str("#include <stdint.h>\n");
    hdr.push_str("#include <stdio.h>\n");
    hdr.push_str("#include <stdlib.h>\n");
    hdr.push_str("#include <string.h>\n");
    hdr.push_str("#include <time.h>\n");
    hdr.push_str("#include <unistd.h>\n");
    hdr.push_str("#if defined(__linux__)\n#include <sys/random.h>\n#endif\n");
    hdr.push_str("#if defined(__SSE2__)\n#define MG_USE_SSE2 1\n#include <emmintrin.h>\n#endif\n\n");
    if uses_telemetry {
        hdr.push_str("#define MG_TELEMETRY_ENABLED 1\nextern void mg_rt_record_alloc(uint64_t bytes);\n");
    }
    if uses_threads {
        hdr.push_str("#define MG_RC_LOAD(p) __atomic_load_n(&(p)->rc, __ATOMIC_ACQUIRE)\n");
        hdr.push_str("#define MG_RC_LOAD_RELAXED(p) __atomic_load_n(&(p)->rc, __ATOMIC_RELAXED)\n");
        hdr.push_str("#define MG_RC_INC(p) __atomic_fetch_add(&(p)->rc, UINT64_C(1), __ATOMIC_RELAXED)\n");
        hdr.push_str("#define MG_RC_DEC_IS_ZERO(p) (__atomic_fetch_sub(&(p)->rc, UINT64_C(1), __ATOMIC_ACQ_REL) == UINT64_C(1))\n\n");
    } else {
        hdr.push_str("#define MG_RC_LOAD(p) ((p)->rc)\n");
        hdr.push_str("#define MG_RC_LOAD_RELAXED(p) ((p)->rc)\n");
        hdr.push_str("#define MG_RC_INC(p) (++(p)->rc)\n");
        hdr.push_str("#define MG_RC_DEC_IS_ZERO(p) (--(p)->rc == UINT64_C(0))\n\n");
    }
    hdr.push_str("typedef uint64_t mg_id;\n\n");
    hdr.push_str("extern __attribute__((cold, noreturn, noinline)) void mg_panic(const char *msg);\n");
    hdr.push_str("extern __attribute__((cold, noreturn, noinline)) void mg_panic_at(const char *file, int64_t line, const char *msg);\n");
    hdr.push_str("extern __attribute__((cold, noreturn, noinline)) void mg_panic_oob(const char *file, int64_t line, int64_t idx, int64_t len);\n\n");
    hdr.push_str("#define MG_ARENA_CAP (4u * 1024u * 1024u)\n");
    hdr.push_str("typedef struct mg_buffer { struct mg_buffer *prev; void *heap; void (*drop)(struct mg_buffer *); } mg_buffer;\n");
    if uses_threads {
        hdr.push_str("extern uint8_t mg_main_arena_buf[MG_ARENA_CAP];\n");
        hdr.push_str("extern _Thread_local uint8_t *mg_arena_buf;\n");
        hdr.push_str("extern _Thread_local size_t mg_arena_pos;\n");
        hdr.push_str("extern _Thread_local mg_buffer *mg_growth;\n");
    } else {
        hdr.push_str("extern size_t mg_arena_pos;\n");
        hdr.push_str("extern mg_buffer *mg_growth;\n");
    }
    hdr.push_str(
        "typedef struct { size_t pos; mg_buffer *growth; } mg_arena_mark;\n\
static inline void mg_arena_restore(mg_arena_mark *mark) {\n\
    while (mg_growth != mark->growth) {\n\
        mg_buffer *cur = mg_growth;\n\
        mg_growth = cur->prev;\n\
        if (cur->drop) cur->drop(cur);\n\
        free(cur->heap);\n\
    }\n\
    mg_arena_pos = mark->pos;\n\
}\n\
extern __attribute__((noinline)) void *mg_arena_bump(size_t bytes, size_t align, const char *file, int64_t line);\n\n",
    );
    if uses_threads {
        hdr.push_str(
            "#if defined(__linux__)\n\
#define MG_COND_CLOCK CLOCK_MONOTONIC\n\
#else\n\
#define MG_COND_CLOCK CLOCK_REALTIME\n\
#endif\n\
typedef struct mg_fiber mg_fiber;\n\
typedef struct mg_waitq { mg_fiber *head; mg_fiber *tail; } mg_waitq;\n\
extern _Thread_local mg_fiber *mg_cur_fiber;\n\
static inline bool mg_in_fiber(void) { return mg_cur_fiber != NULL; }\n\
static inline int64_t mg_mono_now_ns(void) {\n\
    struct timespec ts;\n\
    clock_gettime(CLOCK_MONOTONIC, &ts);\n\
    return (int64_t)ts.tv_sec * INT64_C(1000000000) + (int64_t)ts.tv_nsec;\n\
}\n\
static inline int64_t mg_mono_now_ms(void) { return mg_mono_now_ns() / INT64_C(1000000); }\n\
static inline int64_t mg_clock_ns(void) {\n\
    struct timespec ts;\n\
    clock_gettime(MG_COND_CLOCK, &ts);\n\
    return (int64_t)ts.tv_sec * INT64_C(1000000000) + (int64_t)ts.tv_nsec;\n\
}\n\
static inline struct timespec mg_ns_to_ts(int64_t ns) {\n\
    struct timespec ts;\n\
    if (ns < 0) ns = 0;\n\
    ts.tv_sec = (time_t)(ns / INT64_C(1000000000));\n\
    ts.tv_nsec = (long)(ns % INT64_C(1000000000));\n\
    return ts;\n\
}\n\
extern void mg_chan_wake(mg_waitq *wq, pthread_cond_t *cv);\n\
extern void mg_chan_wake_one(mg_waitq *wq, pthread_cond_t *cv);\n\
extern void mg_chan_park(pthread_mutex_t *mu, mg_waitq *wq);\n\
extern bool mg_chan_park_until(pthread_mutex_t *mu, mg_waitq *wq, int64_t deadline_ns);\n\
extern void mg_fiber_sleep_ms(int64_t ms);\n\
static inline void mg_sleep_ms(int64_t ms) { mg_fiber_sleep_ms(ms); }\n\
extern mg_fiber *mg_fiber_spawn(void *(*entry)(void *), void *arg, const char *file, int64_t line);\n\
extern void mg_fiber_join(mg_fiber *f);\n\n",
        );
    }
    emit_swiss_ctrl_helpers(&mut hdr);
    emit_c_numeric_helpers(&mut hdr);
    emit_c_str_and_clock_helpers(&mut hdr);
    if !uses_threads {
        hdr.push_str("static inline void mg_sleep_ms(int64_t ms) { mg_sleep_ms_blocking(ms); }\n");
    }
    emit_context_decls(&mut hdr, uses_threads);
    emit_c_fs_helpers_decls(&mut hdr);
    if has_commands || uses_net || uses_utf8 || uses_crypto {
        hdr.push_str(include_str!("utf8.h"));
    }
    emit_rt_module_decls(
        &mut hdr,
        uses_telemetry,
        has_commands,
        uses_json,
        uses_crypto,
        uses_sysops,
        uses_net,
    );

    let mut rt = String::with_capacity(65536);
    rt.push_str("#define MG_IN_RT_TU 1\n");
    rt.push_str("#define MG_API\n");
    rt.push_str("#include \"rt_hdr.h\"\n\n");
    rt.push_str("__attribute__((cold, noreturn, noinline)) void mg_panic(const char *msg) {\n    fprintf(stderr, \"panic: %s\\n\", msg);\n    fflush(stderr);\n    _exit(101);\n}\n");
    rt.push_str("__attribute__((cold, noreturn, noinline)) void mg_panic_at(const char *file, int64_t line, const char *msg) {\n    fprintf(stderr, \"panic at %s:%lld: %s\\n\", file, (long long)line, msg);\n    fflush(stderr);\n    _exit(101);\n}\n");
    rt.push_str("__attribute__((cold, noreturn, noinline)) void mg_panic_oob(const char *file, int64_t line, int64_t idx, int64_t len) {\n    fprintf(stderr, \"panic at %s:%lld: index %lld out of bounds (len %lld)\\n\", file, (long long)line, (long long)idx, (long long)len);\n    fflush(stderr);\n    _exit(101);\n}\n\n");
    if uses_telemetry {
        rt.push_str("#define MG_TELEMETRY_ENABLED 1\nvoid mg_rt_record_alloc(uint64_t bytes);\nvoid mg_rt_fiber_spawned(void);\nvoid mg_rt_fiber_done(void);\n");
    }
    if uses_threads {
        rt.push_str("_Alignas(64) uint8_t mg_main_arena_buf[MG_ARENA_CAP];\n");
        rt.push_str("_Thread_local uint8_t *mg_arena_buf = NULL;\n");
        rt.push_str("_Thread_local size_t mg_arena_pos = 0;\n");
        rt.push_str("_Thread_local mg_buffer *mg_growth;\n");
        rt.push_str("#include <sys/mman.h>\nstatic pthread_key_t mg_arena_tls_key;\n");
        rt.push_str("static pthread_once_t mg_arena_tls_once = PTHREAD_ONCE_INIT;\n");
        rt.push_str("static void mg_arena_tls_free(void *p) { munmap(p, (size_t)MG_ARENA_CAP); }\n");
        rt.push_str("static void mg_arena_tls_init(void) { (void)pthread_key_create(&mg_arena_tls_key, mg_arena_tls_free); }\n\n");
        rt.push_str(include_str!("release_c/fiber.c"));
        rt.push('\n');
        rt.push_str("__attribute__((noinline)) void * mg_arena_bump(size_t bytes, size_t align, const char *file, int64_t line) {\n    if (__builtin_expect(!mg_arena_buf, 0)) {\n        if (mg_in_fiber()) {\n            mg_arena_buf = mg_fiber_arena_new();\n        } else {\n            (void)pthread_once(&mg_arena_tls_once, mg_arena_tls_init);\n            mg_arena_buf = mg_arena_map();\n            (void)pthread_setspecific(mg_arena_tls_key, mg_arena_buf);\n        }\n    }\n    size_t aligned = (mg_arena_pos + (align - 1u)) & ~(align - 1u);\n    if (__builtin_expect(aligned > MG_ARENA_CAP || bytes > MG_ARENA_CAP - aligned, 0)) mg_panic_at(file, line, \"arena out of memory\");\n    void *p = (void *)(mg_arena_buf + aligned);\n    mg_arena_pos = aligned + bytes;\n");
        if uses_telemetry {
            rt.push_str("    mg_rt_record_alloc((uint64_t)bytes);\n");
        }
        rt.push_str("    return p;\n}\n\n");
    } else {
        rt.push_str("static _Alignas(64) uint8_t mg_arena_buf[MG_ARENA_CAP];\n");
        rt.push_str("size_t mg_arena_pos = 0;\n");
        rt.push_str("mg_buffer *mg_growth;\n");
        rt.push_str("__attribute__((noinline)) void * mg_arena_bump(size_t bytes, size_t align, const char *file, int64_t line) {\n    size_t aligned = (mg_arena_pos + (align - 1u)) & ~(align - 1u);\n    if (__builtin_expect(aligned > MG_ARENA_CAP || bytes > MG_ARENA_CAP - aligned, 0)) mg_panic_at(file, line, \"arena out of memory\");\n    void *p = (void *)(mg_arena_buf + aligned);\n    mg_arena_pos = aligned + bytes;\n");
        if uses_telemetry {
            rt.push_str("    mg_rt_record_alloc((uint64_t)bytes);\n");
        }
        rt.push_str("    return p;\n}\n\n");
    }
    rt.push_str(include_str!("release_c/context.c"));
    emit_c_fs_helpers_impl(&mut rt, true);
    if uses_telemetry {
        rt.push_str(include_str!("release_c/telemetry.c"));
    }
    if has_commands {
        rt.push_str(include_str!("release_c/command.c"));
    }
    if uses_json {
        rt.push_str(include_str!("release_c/json.c"));
    }
    if uses_crypto {
        rt.push_str(include_str!("release_c/crypto.c"));
        rt.push_str(include_str!("release_c/argon2.c"));
    }
    if uses_sysops {
        rt.push_str(include_str!("release_c/sysops.c"));
    }
    if uses_net {
        rt.push_str(include_str!("release_c/net.c"));
    }
    (hdr, rt)
}

fn emit_main_fn(
    c: &mut String,
    entry_fn: &MirFunc,
    counted: Option<&MirFunc>,
    entry_name: &str,
    uses_threads: bool,
    uses_sysops: bool,
    uses_net: bool,
    commands: &BTreeSet<CommandOp>,
) {
    c.push_str("int main(int argc, char **argv) {\n");
    if uses_threads {
        c.push_str("    mg_arena_buf = mg_main_arena_buf;\n");
    }
    c.push_str("    mg_init_hash_seed();\n");
    if commands.contains(&CommandOp::Eprint) || uses_net || uses_sysops {
        c.push_str("    signal(SIGPIPE, SIG_IGN);\n");
    }
    if uses_sysops {
        c.push_str("    atexit(mg_sysops_cleanup);\n");
    }
    if uses_net {
        c.push_str("    atexit(mg_net_cleanup);\n");
    }
    let cli = commands.contains(&CommandOp::Args) && entry_fn.params.is_empty();
    if cli {
        c.push_str("    mg_argc = argc - 1; mg_argv = argv + 1;\n");
    } else if let Some(f) = counted {
        c.push_str("    if (argc == 2) {\n");
        c.push_str("        char *end;\n        errno = 0;\n        int64_t n = strtoll(argv[1], &end, 10);\n");
        c.push_str("        if (errno || end == argv[1] || *end) mg_panic(\"invalid integer argument\");\n");
        emit_entry_call(c, f, "n");
        c.push_str("    }\n");
    }
    if !cli && (counted.is_some() || !entry_fn.params.is_empty()) {
        c.push_str("    if (argc != 1) mg_panic(\"unexpected command-line arguments\");\n");
    }
    if entry_fn.params.is_empty() {
        emit_entry_call(c, entry_fn, "");
    } else if entry_name == "main" {
        c.push_str("    mg_panic(\"missing integer argument\");\n");
    } else {
        let default = match entry_name {
            "bench_pathfind" => "1000",
            "bench_binary_trees" => "16",
            _ => "100000",
        };
        emit_entry_call(c, entry_fn, default);
    }
    c.push_str("}\n");
}

fn list_eq_order(
    compound_types: &[CType],
    structs: &HashMap<&str, &MirStruct>,
    enums: &HashMap<&str, &MirEnum>,
) -> Vec<CType> {
    let mut visited: HashSet<String> = HashSet::new();
    let mut out: Vec<CType> = Vec::new();
    for ty in compound_types {
        if let CType::Slice(inner) = ty {
            list_eq_push(inner, structs, enums, &mut visited, &mut out);
        }
    }
    out
}

fn list_eq_push(
    inner: &CType,
    structs: &HashMap<&str, &MirStruct>,
    enums: &HashMap<&str, &MirEnum>,
    visited: &mut HashSet<String>,
    out: &mut Vec<CType>,
) {
    if !visited.insert(inner.mangle()) {
        return;
    }
    match inner {
        CType::Slice(elem) => list_eq_push(elem, structs, enums, visited, out),
        CType::Option(elem) | CType::Pool(elem) | CType::Table(elem) => {
            list_eq_push(elem, structs, enums, visited, out)
        }
        CType::Result(ok, err) => {
            list_eq_push(ok, structs, enums, visited, out);
            list_eq_push(err, structs, enums, visited, out);
        }
        CType::Map(k, v) => {
            list_eq_push(k, structs, enums, visited, out);
            list_eq_push(v, structs, enums, visited, out);
        }
        CType::Set(k) => list_eq_push(k, structs, enums, visited, out),
        CType::Struct(sname) => {
            if let Some(sd) = structs.get(sname.as_str()) {
                for (_, ft) in &sd.fields {
                    list_eq_push(&CType::from_mir(ft), structs, enums, visited, out);
                }
            }
        }
        CType::Enum(ename) => {
            if let Some(ed) = enums.get(ename.as_str()) {
                for (_, fields) in &ed.variants {
                    for ft in fields {
                        list_eq_push(&CType::from_mir(ft), structs, enums, visited, out);
                    }
                }
            }
        }
        _ => {}
    }
    out.push(inner.clone());
}

fn emit_types_and_helpers(
    c: &mut String,
    mir: &MirProgram,
    eligible: &HashSet<&str>,
    structs: &HashMap<&str, &MirStruct>,
    enums: &HashMap<&str, &MirEnum>,
    native_structs: &[&MirStruct],
    native_enums: &[&MirEnum],
    compound_types: &[CType],
    ctx: &CEmitCtx,
) {
    if ctx.small_slices {
        c.push_str(include_str!("release_c/small_slab.c"));
    }
    c.push_str(include_str!("release_c/views.c"));
    if ctx.uses_simd.get() {
        c.push_str(include_str!("release_c/simd.c"));
    }
    for sd in native_structs {
        let name = &sd.name;
        let _ = writeln!(c, "typedef struct mg_s_{name} mg_s_{name};");
    }
    for ed in native_enums {
        let name = &ed.name;
        if ed.has_payload() {
            let _ = writeln!(c, "typedef struct mg_e_{name} mg_e_{name};");
        } else {
            let _ = writeln!(c, "typedef uint32_t mg_e_{name};");
        }
    }
    for ty in compound_types {
        let decl = ty.c_decl();
        let name = decl.trim_end_matches(" *");
        let _ = writeln!(c, "typedef struct {name} {name};");
    }
    let list_eq_elems = list_eq_order(compound_types, structs, enums);
    for inner in &list_eq_elems {
        emit_slice_type(c, inner, ctx);
    }
    for inner in &list_eq_elems {
        let m = inner.mangle();
        let _ = writeln!(c, "static inline bool mg_list_eq_{m}(mg_slice_{m} a, mg_slice_{m} b);");
    }
    for ty in compound_types {
        if let CType::Set(k) = ty {
            let km = k.mangle();
            let _ = writeln!(c, "static inline bool mg_set_eq_{km}(mg_set_{km} *a, mg_set_{km} *b);");
        } else if let CType::Table(inner) = ty {
            let im = inner.mangle();
            let _ = writeln!(c, "static inline bool mg_table_eq_{im}(mg_table_{im} *a, mg_table_{im} *b);");
        }
    }
    let mut emitted_types: HashSet<String> = HashSet::new();
    for sd in native_structs {
        ensure_type_emitted(&CType::Struct(sd.name.clone()), &mut emitted_types, structs, enums, c);
    }
    for ed in native_enums {
        ensure_type_emitted(&CType::Enum(ed.name.clone()), &mut emitted_types, structs, enums, c);
    }
    for cty in compound_types {
        ensure_type_emitted(cty, &mut emitted_types, structs, enums, c);
    }
    for ty in compound_types {
        match ty {
            CType::Slice(inner) => emit_slice_hdr_type(c, inner, ctx),
            CType::Pool(inner) => emit_pool_type(c, inner),
            CType::Table(inner) => emit_table_type(c, inner),
            CType::Map(k, v) => emit_map_type(c, k, v),
            CType::Set(k) => emit_set_type(c, k),
            CType::Chan(inner) => emit_chan_type(c, inner),
            CType::Mutex(inner) => emit_mutex_type(c, inner),
            _ => {}
        }
    }
    rc::emit_rc_helpers(c, native_structs, native_enums, compound_types, ctx);
    for ty in compound_types {
        match ty {
            CType::Slice(inner) => emit_slice_helper(c, inner, ctx),
            CType::Pool(inner) => emit_pool_helper(c, inner, ctx),
            CType::Table(inner) => emit_table_helper(c, inner, ctx),
            CType::Map(k, v) => emit_map_helper(c, k, v, ctx),
            CType::Set(k) => emit_set_helper(c, k, ctx),
            _ => {}
        }
    }
    emit_deep_clone_helpers(c, mir, eligible, compound_types, ctx);
    for inner in &list_eq_elems {
        emit_list_eq_helper(c, inner, ctx);
    }
    for ty in compound_types {
        match ty {
            CType::Chan(inner) => emit_chan_helper(c, inner, ctx),
            CType::Mutex(inner) => emit_mutex_helper(c, inner),
            _ => {}
        }
    }
    c.push('\n');
}

fn emit_one_function(
    out: &mut String,
    f: &MirFunc,
    sig: &str,
    extern_sym: Option<&str>,
    func_mutated: &HashMap<&str, HashSet<usize>>,
    ctx: &CEmitCtx,
) {
    if let Some(ext_sym) = extern_sym {
        let _ = writeln!(out, "{sig} {{");
        let mut call_args = Vec::with_capacity(f.params.len());
        let mut heap_vars = Vec::new();
        for (pi, p) in f.params.iter().enumerate() {
            if p.ty == Type::Str {
                let _ = writeln!(
                    out,
                    "    char mg_sbuf_{pi}[256]; char *mg_sheap_{pi} = NULL; const char *mg_cstr_{pi} = mg_ffi_to_cstr(mg_l_{}, mg_sbuf_{pi}, sizeof(mg_sbuf_{pi}), &mg_sheap_{pi});",
                    p.local
                );
                call_args.push(format!("mg_cstr_{pi}"));
                heap_vars.push(format!("mg_sheap_{pi}"));
            } else {
                call_args.push(format!("mg_l_{}", p.local));
            }
        }
        if f.ret == Type::Void {
            let _ = writeln!(out, "    {ext_sym}({});", call_args.join(", "));
            for hv in &heap_vars {
                let _ = writeln!(out, "    if ({hv}) free({hv});");
            }
        } else if f.ret == Type::Str {
            let _ = writeln!(out, "    const char *mg_cret = {ext_sym}({});", call_args.join(", "));
            let _ = writeln!(
                out,
                "    mg_str mg_res = mg_cret ? mg_str_from_bytes(mg_cret, (int64_t)strlen(mg_cret)) : mg_str_from_bytes(\"\", 0);"
            );
            for hv in &heap_vars {
                let _ = writeln!(out, "    if ({hv}) free({hv});");
            }
            let _ = writeln!(out, "    return mg_res;");
        } else {
            let c_ret = ffi_c_type(&f.ret);
            let _ = writeln!(out, "    {c_ret} mg_res = {ext_sym}({});", call_args.join(", "));
            for hv in &heap_vars {
                let _ = writeln!(out, "    if ({hv}) free({hv});");
            }
            let _ = writeln!(out, "    return mg_res;");
        }
        out.push_str("}\n\n");
        return;
    }
    if ctx.single_threaded_release {
        let mut moves = rc::Moves::default();
        rc::collect_moves(&f.body, f, ctx, &mut moves);
        *ctx.moves.borrow_mut() = moves;
    }
    let ret_cty = CType::from_mir(&f.ret);
    let mutated = &func_mutated[f.name.as_str()];
    let mut borrowed_params = HashSet::new();
    let _ = writeln!(out, "{sig} {{");
    for p in &f.params {
        if let Some(elem) = ctx.exclusive_param(f, p.local) {
            let id = p.local;
            let decl = elem.c_decl();
            let m = elem.mangle();
            let data = format!("({decl} *)mg_data_{id}");
            if exclusive_view(p) {
                let _ = writeln!(out, "    mg_view mg_l_{id} = {{ mg_data_{id}, mg_len_{id} }};");
            } else if ctx.growing.contains(&elem) {
                let _ = writeln!(out, "    mg_list_{m} mg_borrow_{id} = {{ .data = {data}, .len = mg_len_{id} }};");
                let _ = writeln!(out, "    mg_slice_{m} mg_l_{id} = {{ &mg_borrow_{id} }};");
            } else {
                let _ = writeln!(out, "    mg_slice_{m} mg_l_{id} = {{ .data = {data}, .len = mg_len_{id} }};");
            }
            borrowed_params.insert(id);
            continue;
        }
        if p.is_mut {
            continue;
        }
        let cty = CType::from_mir(&p.ty);
        if ctx.needs_rc(&cty) {
            if mutated.contains(&p.local) && !ctx.borrows_struct(f, p.local) {
                let decl = cty.c_decl();
                let attr = ctx.drop_attr(&cty);
                let ret = ctx.retain(&cty, &format!("mg_p_{}", p.local));
                let _ = writeln!(out, "    {decl} mg_l_{}{attr} = {ret};", p.local);
            } else {
                borrowed_params.insert(p.local);
            }
        }
    }

    let mut next_id = 0usize;
    collect_lock_bindings(&f.body, &mut borrowed_params);
    let mut release_after = std::collections::BTreeMap::<usize, Vec<usize>>::new();
    let mut uses = CFunctionUses::default();
    collect_calls_stmts(&f.body, &mut uses);
    for (index, stmt) in f.body.iter().enumerate() {
        let MirStmt::Assign { dst, is_decl: true, .. } = stmt else { continue };
        if f.locals[*dst].ty == Type::Str
            && !uses.borrowed_strings.contains(dst)
            && !ctx.moves.borrow().no_cleanup.contains(dst)
        {
            let last = f.body[index..].iter().rposition(|s| rc::stmt_uses_local(s, *dst)).unwrap() + index;
            if last + 1 < f.body.len() && !stmts_always_return(&f.body[last..=last]) {
                release_after.entry(last).or_default().push(*dst);
            }
        }
    }
    let mut start = 0;
    for (last, locals) in release_after {
        emit_stmts(&f.body[start..=last], f, ctx, &borrowed_params, None, 4, &mut next_id, out);
        for local in locals {
            let _ = writeln!(out, "    mg_drop_str(&mg_l_{local}); mg_l_{local} = (mg_str){{ 0 }};");
        }
        start = last + 1;
    }
    emit_stmts(&f.body[start..], f, ctx, &borrowed_params, None, 4, &mut next_id, out);

    if f.ret != Type::Void && !stmts_always_return(&f.body) {
        let z = ret_cty.zero_expr();
        let _ = writeln!(out, "    return {z};");
    }
    out.push_str("}\n\n");
}

fn emit_spawn_entry_fn(out: &mut String, sname: &str, sf: &MirFunc, ctx: &CEmitCtx, external: bool) {
    let qual = if external { "" } else { "static " };
    let _ = writeln!(out, "{qual}void *mg_spawn_entry_{sname}(void *raw) {{");
    if sf.params.is_empty() {
        let _ = writeln!(out, "    (void)raw;");
    } else {
        let _ = writeln!(out, "    mg_spawn_args_{sname} *a = (mg_spawn_args_{sname} *)raw;");
    }
    let call_args: Vec<String> = sf
        .params
        .iter()
        .enumerate()
        .map(|(i, p)| {
            if let Some(elem) = ctx.exclusive_param(sf, p.local) {
                ctx.exclusive_args(&elem, exclusive_view(p), &format!("a->a{i}"))
            } else if p.is_mut {
                format!("&a->a{i}")
            } else {
                format!("a->a{i}")
            }
        })
        .collect();
    let ret_cty = CType::from_mir(&sf.ret);
    if sf.ret == Type::Void {
        let _ = writeln!(out, "    mg_fn_{sname}({});", call_args.join(", "));
    } else if ctx.needs_rc(&ret_cty) {
        let _ = writeln!(
            out,
            "    {} mg_sret = mg_fn_{sname}({});",
            ret_cty.c_decl(),
            call_args.join(", ")
        );
        let _ = writeln!(out, "    mg_release_{}(mg_sret);", ret_cty.mangle());
    } else {
        let _ = writeln!(out, "    (void)mg_fn_{sname}({});", call_args.join(", "));
    }
    if !sf.params.is_empty() {
        for (i, p) in sf.params.iter().enumerate() {
            let pty = CType::from_mir(&p.ty);
            if ctx.needs_rc(&pty) {
                let _ = writeln!(out, "    mg_release_{}(a->a{i});", pty.mangle());
            }
        }
        out.push_str("    free(a);\n");
    }
    out.push_str("    return NULL;\n}\n\n");
}

fn emit_pmap_decl(out: &mut String, site: &PmapSite, external: bool) {
    let id = site.id;
    let edecl = site.elem.c_decl();
    let rdecl = site.ret.c_decl();
    let _ = writeln!(out, "typedef struct {{ int64_t next; int64_t len; {edecl} const *items; {rdecl} *out;");
    for (i, (_, _, ty)) in site.captures.iter().enumerate() {
        let _ = writeln!(out, "    {} cap_{i};", ty.c_decl());
    }
    let _ = writeln!(out, "}} mg_pmap_ctx_{id};");
    let qual = if external { "extern " } else { "static " };
    let _ = writeln!(out, "{qual}void *mg_pmap_worker_{id}(void *raw);");
}

fn emit_pmap_worker(
    out: &mut String,
    site: &PmapSite,
    ctx: &CEmitCtx,
    external: bool,
) {
    let id = site.id;
    let edecl = site.elem.c_decl();
    let rdecl = site.ret.c_decl();
    if let Some(lambda_expr) = site.lambda
        && let MirExprKind::Lambda { captures, locals, pre, body } = &lambda_expr.kind
    {
        let mut params = Vec::new();
        let mut mir_params = Vec::new();
        let mut borrowed = HashSet::new();
        for (i, (_, cty, c_cty)) in site.captures.iter().enumerate() {
            params.push(format!("{} mg_l_{i}", c_cty.c_decl()));
            mir_params.push(crate::mir::MirParam {
                name: format!("c{i}"),
                ty: cty.clone(),
                local: i,
                is_mut: false,
                access: crate::ast::ParamAccess::default(),
            });
            borrowed.insert(i);
        }
        let item_idx = captures.len();
        params.push(format!("{edecl} mg_l_{item_idx}"));
        mir_params.push(crate::mir::MirParam {
            name: "item".into(),
            ty: locals[item_idx].ty.clone(),
            local: item_idx,
            is_mut: false,
            access: crate::ast::ParamAccess::default(),
        });
        borrowed.insert(item_idx);
        let synth = MirFunc {
            name: format!("__mg_pmap_lambda_{id}"),
            is_priv: true,
            params: mir_params,
            ret: body.ty.clone(),
            needs: Vec::new(),
            locals: locals.clone(),
            body: Vec::new(),
            growing_elements: Vec::new(),
            source_file: site.source_file.clone(),
            line: lambda_expr.line,
            extern_c: None,
        };
        let ret_decl = if site.ret == CType::Void { "void".into() } else { rdecl.clone() };
        let _ = writeln!(out, "static {ret_decl} mg_pmap_lambda_{id}({}) {{", params.join(", "));
        let mut next_id = 0usize;
        emit_stmts(pre, &synth, ctx, &borrowed, None, 4, &mut next_id, out);
        let (bs, _) = emit_raw_expr(body, &synth, ctx, &mut next_id);
        if site.ret == CType::Void {
            let _ = writeln!(out, "    (void)({bs});");
        } else {
            let _ = writeln!(out, "    return {bs};");
        }
        let _ = writeln!(out, "}}\n");
    }
    let qual = if external { "" } else { "static " };
    let _ = writeln!(out, "{qual}void *mg_pmap_worker_{id}(void *raw) {{");
    let _ = writeln!(out, "    mg_pmap_ctx_{id} *ctx = (mg_pmap_ctx_{id} *)raw;");
    let _ = writeln!(out, "    for (;;) {{");
    let _ = writeln!(out, "        int64_t idx = __atomic_fetch_add(&ctx->next, INT64_C(1), __ATOMIC_RELAXED);");
    let _ = writeln!(out, "        if (idx >= ctx->len) break;");
    let mut args = Vec::new();
    for i in 0..site.captures.len() {
        args.push(format!("ctx->cap_{i}"));
    }
    args.push("ctx->items[idx]".into());
    let call = match &site.callee {
        Some(cf) => format!("mg_fn_{cf}({})", args.join(", ")),
        None => format!("mg_pmap_lambda_{id}({})", args.join(", ")),
    };
    if site.ret == CType::Void {
        let _ = writeln!(out, "        {call};");
    } else {
        let _ = writeln!(out, "        ctx->out[idx] = {call};");
    }
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "    return NULL;");
    let _ = writeln!(out, "}}\n");
}

fn native_selection_field_type(ty: &Type) -> Option<Type> {
    let unary = |inner: &Type, wrap: fn(Box<Type>) -> Type| {
        native_selection_field_type(inner).map(|ty| wrap(Box::new(ty)))
    };
    let binary = |first: &Type, second: &Type, wrap: fn(Box<Type>, Box<Type>) -> Type| {
        let changed_first = native_selection_field_type(first);
        let changed_second = native_selection_field_type(second);
        if changed_first.is_none() && changed_second.is_none() {
            return None;
        }
        Some(wrap(
            Box::new(changed_first.unwrap_or_else(|| first.clone())),
            Box::new(changed_second.unwrap_or_else(|| second.clone())),
        ))
    };
    match ty {
        Type::ArenaRef(inner) => Some(Type::List(inner.clone())),
        Type::Array(inner, n) => native_selection_field_type(inner).map(|ty| Type::Array(Box::new(ty), *n)),
        Type::List(inner) => unary(inner, Type::List),
        Type::Option(inner) => unary(inner, Type::Option),
        Type::Pool(inner) => unary(inner, Type::Pool),
        Type::Table(inner) => unary(inner, Type::Table),
        Type::Id(inner) => unary(inner, Type::Id),
        Type::Idx(inner) => unary(inner, Type::Idx),
        Type::Chan(inner) => unary(inner, Type::Chan),
        Type::Mutex(inner) => unary(inner, Type::Mutex),
        Type::Map(key, value) => binary(key, value, Type::Map),
        Type::Result(ok, err) => binary(ok, err, Type::Result),
        _ => None,
    }
}

fn native_selection_program(mir: &MirProgram) -> Option<MirProgram> {
    let mut selection = None;
    for (i, sd) in mir.structs.iter().enumerate() {
        for (j, (_, ty)) in sd.fields.iter().enumerate() {
            if let Some(ty) = native_selection_field_type(ty) {
                selection.get_or_insert_with(|| mir.clone()).structs[i].fields[j].1 = ty;
            }
        }
    }
    for (i, ed) in mir.enums.iter().enumerate() {
        for (j, (_, fields)) in ed.variants.iter().enumerate() {
            for (k, ty) in fields.iter().enumerate() {
                if let Some(ty) = native_selection_field_type(ty) {
                    selection.get_or_insert_with(|| mir.clone()).enums[i].variants[j].1[k] = ty;
                }
            }
        }
    }
    selection
}

fn emit_c_source(
    raw_mir: &MirProgram,
    proved_funcs: &HashSet<String>,
    release: bool,
    lib_mode: bool,
) -> Result<(CProgramUnits, String, Option<String>, usize, usize, bool, bool, bool, vendor::VendorNeeds), String> {
    let lowered = raw_mir.for_build(release);
    let mir = lowered.as_ref();
    let selection = native_selection_program(mir);
    let codegen = Codegen::select(selection.as_ref().unwrap_or(mir), Target::Native);
    let (entry_fn, counted) = if lib_mode {
        if codegen.eligible.is_empty() && !mir.funcs.is_empty() {
            return Err(format!("[native_unsupported] {}", codegen.explain(mir, &mir.funcs[0])));
        }
        (None, None)
    } else {
        let (e, c) = find_entries(mir, &codegen)?;
        (Some(e), c)
    };
    let structs = mir.structs.iter().filter(|sd| codegen.structs.contains_key(sd.name.as_str()))
        .map(|sd| (sd.name.as_str(), sd)).collect::<HashMap<_, _>>();
    let enums = mir.enums.iter().filter(|ed| codegen.enums.contains_key(ed.name.as_str()))
        .map(|ed| (ed.name.as_str(), ed)).collect::<HashMap<_, _>>();
    let eligible = codegen.eligible;
    let func_map: HashMap<&str, &MirFunc> = mir.funcs.iter().map(|f| (f.name.as_str(), f)).collect();
    let entry_name = entry_fn.map(|f| f.name.clone()).unwrap_or_default();
    let uses_sqrt = mir
        .funcs
        .iter()
        .any(|f| eligible.contains(f.name.as_str()) && stmts_use_sqrt(&f.body));

    let num_shards = sharded_count(eligible.len(), lib_mode);
    let sharded = num_shards.is_some();

    let inline_hints = if sharded {
        HashSet::new()
    } else {
        compute_inline_hints(mir, &eligible)
    };
    let native_structs: Vec<_> = mir.structs.iter().filter(|s| structs.contains_key(s.name.as_str())).collect();
    let native_enums: Vec<_> = mir.enums.iter().filter(|e| enums.contains_key(e.name.as_str())).collect();
    let mut growing = BTreeSet::new();
    let compound_types = collect_all_compound_types(mir, &eligible, &structs, &enums, &mut growing);
    growing.extend(mir.growing_elements().iter().map(CType::from_mir));
    let heap_slices = rc::collect_heap_slices(mir, &eligible, &compound_types, &growing, &structs, &enums);
    let (managed_structs, managed_enums) = rc::compute_managed_types(&structs, &enums, &heap_slices);

    let mut file_syms: Vec<String> = Vec::new();
    let mut sharded_file_syms: BTreeMap<String, String> = BTreeMap::new();
    let mut file_index: HashMap<String, String> = HashMap::new();
    let mut func_file: HashMap<&str, String> = HashMap::new();
    for f in &mir.funcs {
        if !eligible.contains(f.name.as_str()) {
            continue;
        }
        let base = f
            .source_file
            .as_deref()
            .and_then(|p| std::path::Path::new(p).file_name().and_then(|n| n.to_str()))
            .unwrap_or("<unknown>")
            .to_string();
        let sym = if let Some(existing) = file_index.get(&base) {
            existing.clone()
        } else if sharded {
            let s = format!("mg_src_file_{:016x}", fnv1a_64(base.as_bytes()));
            sharded_file_syms.insert(base.clone(), s.clone());
            file_index.insert(base, s.clone());
            s
        } else {
            let s = format!("mg_src_file_{}", file_syms.len());
            file_syms.push(base.clone());
            file_index.insert(base, s.clone());
            s
        };
        func_file.insert(f.name.as_str(), sym);
    }

    let mut spawned_funcs: BTreeSet<&str> = BTreeSet::new();
    let mut has_task_scope = false;
    for f in &mir.funcs {
        if eligible.contains(f.name.as_str()) {
            collect_spawned_stmts(&f.body, &mut spawned_funcs, &mut has_task_scope);
        }
    }
    let pmap_list = collect_pmap_sites(mir, &eligible);
    let pmap_sites: HashMap<*const MirExpr, usize> = pmap_list.iter().map(|s| (s.expr_ptr, s.id)).collect();
    let has_chan = compound_types.iter().any(|t| matches!(t, CType::Chan(_)));
    let has_mutex = compound_types.iter().any(|t| matches!(t, CType::Mutex(_)));
    let uses_threads = has_task_scope || has_chan || has_mutex || !pmap_list.is_empty() || lib_mode;
    let single_threaded_release = release && !uses_threads;
    let small_slices = single_threaded_release && heap_slices.iter()
        .any(|elem| *elem != CType::U8 && !growing.contains(elem));
    let borrowed_structs = if single_threaded_release {
        rc::borrowed_struct_functions(&func_map, &eligible, &managed_structs)
    } else {
        HashSet::new()
    };

    let ctx = CEmitCtx {
        commands: RefCell::default(),
        displayed: RefCell::default(),
        json_encoded: RefCell::default(),
        json_decoded: RefCell::default(),
        uses_net: Cell::new(false),
        uses_json: Cell::new(false),
        uses_utf8: Cell::new(false),
        uses_crypto: Cell::new(false),
        uses_sysops: Cell::new(false),
        uses_telemetry: Cell::new(false),
        uses_simd: Cell::new(false),
        growing,
        heap_slices,
        managed_structs,
        managed_enums,
        borrowed_structs,
        exclusive_params: collect_exclusive_params(mir, &eligible, &func_map),
        moves: RefCell::default(),
        single_threaded_release,
        small_slices,
        loop_access: RefCell::default(),
        raw_float_simd: Cell::new(false),
        defer_simd_locals: RefCell::default(),
        pmap_sites,
        func_file,
        structs: &structs,
        enums: &enums,
        funcs: &func_map,
    };

    let mut total_native_count = 0usize;
    let mut proved_count = 0usize;
    let mut func_mutated: HashMap<&str, HashSet<usize>> = HashMap::new();
    for f in &mir.funcs {
        if eligible.contains(f.name.as_str()) {
            total_native_count += 1;
            if proved_funcs.contains(&f.name) {
                proved_count += 1;
            }
            func_mutated.insert(f.name.as_str(), rc::collect_mutated_params(f));
        }
    }

    let format_sig = |f: &MirFunc| -> String {
        let qual = if sharded || (lib_mode && !f.is_priv) {
            ""
        } else if release && inline_hints.contains(&f.name) && f.name != entry_name {
            "static inline "
        } else {
            "static "
        };
        let ret_decl = if f.ret == Type::Void { "void".into() } else { CType::from_mir(&f.ret).c_decl() };
        let mutated = &func_mutated[f.name.as_str()];
        let params: Vec<String> = if f.params.is_empty() {
            vec!["void".into()]
        } else {
            f.params
                .iter()
                .map(|p| {
                    let cty = CType::from_mir(&p.ty);
                    if let Some(elem) = ctx.exclusive_param(f, p.local) {
                        let cq = if p.access == crate::ast::ParamAccess::NoaliasMut { "" } else { "const " };
                        format!("{cq}{} * restrict mg_data_{}, int64_t mg_len_{}", elem.c_decl(), p.local, p.local)
                    } else if p.is_mut {
                        format!("{} *mg_l_{}", cty.c_decl(), p.local)
                    } else if ctx.borrows_struct(f, p.local) {
                        format!("const {} *mg_l_{}", cty.c_decl(), p.local)
                    } else if mutated.contains(&p.local) && ctx.needs_rc(&cty) {
                        format!("{} mg_p_{}", cty.c_decl(), p.local)
                    } else {
                        format!("{} mg_l_{}", cty.c_decl(), p.local)
                    }
                })
                .collect()
        };
        format!("{qual}{ret_decl} mg_fn_{}({})", f.name, params.join(", "))
    };

    if let Some(k) = num_shards {
        let mut eligible_funcs: Vec<&MirFunc> = mir
            .funcs
            .iter()
            .filter(|f| eligible.contains(f.name.as_str()))
            .collect();
        eligible_funcs.sort_by(|a, b| a.name.cmp(&b.name));

        let mut extern_syms: HashMap<&str, String> = HashMap::new();
        for f in &eligible_funcs {
            if f.extern_c.is_some() {
                extern_syms.insert(f.name.as_str(), format!("mg_ext_{}", f.name));
            }
        }

        let mut shard_bodies: Vec<String> = (0..k).map(|_| String::with_capacity(4096)).collect();
        for f in &eligible_funcs {
            let idx = (fnv1a_64(f.name.as_bytes()) as usize) % k;
            let sig = format_sig(f);
            let ext = extern_syms.get(f.name.as_str()).map(String::as_str);
            emit_one_function(&mut shard_bodies[idx], f, &sig, ext, &func_mutated, &ctx);
        }
        for sname in &spawned_funcs {
            let sf = func_map[*sname];
            let idx = (fnv1a_64(sname.as_bytes()) as usize) % k;
            emit_spawn_entry_fn(&mut shard_bodies[idx], sname, sf, &ctx, true);
        }
        for site in &pmap_list {
            let idx = site.id % k;
            emit_pmap_worker(&mut shard_bodies[idx], site, &ctx, true);
        }

        let commands = ctx.commands.borrow();
        let has_commands = !commands.is_empty();
        let uses_net = ctx.uses_net.get();
        let uses_json = ctx.uses_json.get();
        let uses_utf8 = ctx.uses_utf8.get();
        let uses_crypto = ctx.uses_crypto.get();
        let uses_sysops = ctx.uses_sysops.get();
        let uses_telemetry = ctx.uses_telemetry.get();

        let (rt_hdr, rt_c) = emit_rt_hdr_and_src(
            uses_threads,
            uses_telemetry,
            has_commands,
            uses_utf8,
            uses_json,
            uses_crypto,
            uses_sysops,
            uses_net,
        );

        let mut magic_hdr = String::with_capacity(16384);
        magic_hdr.push_str("#include \"rt_hdr.h\"\n\n");
        for sym in sharded_file_syms.values() {
            let _ = writeln!(magic_hdr, "extern const char {sym}[];");
        }
        if !sharded_file_syms.is_empty() {
            magic_hdr.push('\n');
        }
        if has_task_scope {
            emit_scope_helpers(&mut magic_hdr);
        }
        emit_types_and_helpers(
            &mut magic_hdr,
            mir,
            &eligible,
            &structs,
            &enums,
            &native_structs,
            &native_enums,
            &compound_types,
            &ctx,
        );
        for f in &eligible_funcs {
            if let Some(ref c_sym) = f.extern_c {
                let ext_sym = &extern_syms[f.name.as_str()];
                let c_ret = ffi_c_type(&f.ret);
                let c_params: Vec<&str> = if f.params.is_empty() {
                    vec!["void"]
                } else {
                    f.params.iter().map(|p| ffi_c_type(&p.ty)).collect()
                };
                let asm_sym = if cfg!(target_os = "macos") {
                    format!("_{c_sym}")
                } else {
                    c_sym.clone()
                };
                let _ = writeln!(
                    magic_hdr,
                    "extern {c_ret} {ext_sym}({}) __asm__(\"{asm_sym}\");",
                    c_params.join(", ")
                );
            }
        }
        if !extern_syms.is_empty() {
            magic_hdr.push('\n');
        }
        for f in &eligible_funcs {
            let _ = writeln!(magic_hdr, "extern {};", format_sig(f));
        }
        for sname in &spawned_funcs {
            let sf = func_map[*sname];
            if !sf.params.is_empty() {
                let _ = writeln!(magic_hdr, "typedef struct mg_spawn_args_{sname} {{");
                for (i, p) in sf.params.iter().enumerate() {
                    let pty = CType::from_mir(&p.ty);
                    let _ = writeln!(magic_hdr, "    {} a{i};", pty.c_decl());
                }
                let _ = writeln!(magic_hdr, "}} mg_spawn_args_{sname};");
            }
            let _ = writeln!(magic_hdr, "extern void *mg_spawn_entry_{sname}(void *raw);");
        }
        for site in &pmap_list {
            emit_pmap_decl(&mut magic_hdr, site, true);
        }
        magic_hdr.push('\n');
        display::emit_prototypes(&ctx, &mut magic_hdr, true);
        json_codec::emit_prototypes(&ctx, &mut magic_hdr, true);

        let mut helpers_c = String::with_capacity(4096);
        if ctx.small_slices {
            helpers_c.push_str("#define MG_DEFINE_SMALL_SLAB\n");
        }
        helpers_c.push_str("#include \"magic_hdr.h\"\n\n");
        for (fname, sym) in &sharded_file_syms {
            let _ = writeln!(helpers_c, "const char {sym}[] = {};", fmt_c_cstr(fname));
        }
        if !sharded_file_syms.is_empty() {
            helpers_c.push('\n');
        }
        display::emit_definitions(&ctx, &mut helpers_c, true);
        json_codec::emit_definitions(&ctx, &mut helpers_c, true);
        if let Some(entry_fn) = entry_fn {
            emit_main_fn(
                &mut helpers_c,
                entry_fn,
                counted,
                &entry_name,
                uses_threads,
                uses_sysops,
                uses_net,
                &commands,
            );
        }

        let shards: Vec<String> = shard_bodies
            .into_iter()
            .filter(|b| !b.is_empty())
            .map(|b| {
                let mut s = String::with_capacity(b.len() + 32);
                s.push_str("#include \"magic_hdr.h\"\n\n");
                s.push_str(&b);
                s
            })
            .collect();

        let uses_pthread = uses_threads || uses_net || uses_sysops;
        let vendor_needs = vendor::VendorNeeds {
            json: uses_json,
            http: uses_net,
            crypto: uses_crypto,
        };
        return Ok((
            CProgramUnits::Sharded {
                rt_hdr,
                rt_c,
                magic_hdr,
                helpers_c,
                shards,
            },
            entry_name,
            counted.map(|f| f.name.clone()),
            total_native_count,
            proved_count,
            uses_sqrt,
            uses_pthread,
            uses_net,
            vendor_needs,
        ));
    }

    let mut extern_decls = String::new();
    let mut extern_ids: HashMap<&str, String> = HashMap::new();
    for f in &mir.funcs {
        if !eligible.contains(f.name.as_str()) {
            continue;
        }
        if let Some(ref c_sym) = f.extern_c {
            let eid = extern_ids.len();
            let ext_sym = format!("mg_ext_{eid}");
            let c_ret = ffi_c_type(&f.ret);
            let c_params: Vec<&str> = if f.params.is_empty() {
                vec!["void"]
            } else {
                f.params.iter().map(|p| ffi_c_type(&p.ty)).collect()
            };
            let asm_sym = if cfg!(target_os = "macos") {
                format!("_{c_sym}")
            } else {
                c_sym.clone()
            };
            let _ = writeln!(
                extern_decls,
                "extern {c_ret} {ext_sym}({}) __asm__(\"{asm_sym}\");",
                c_params.join(", ")
            );
            extern_ids.insert(f.name.as_str(), ext_sym);
        }
    }
    let mut functions = String::new();
    for f in &mir.funcs {
        if !eligible.contains(f.name.as_str()) {
            continue;
        }
        let sig = format_sig(f);
        let ext = extern_ids.get(f.name.as_str()).map(String::as_str);
        emit_one_function(&mut functions, f, &sig, ext, &func_mutated, &ctx);
    }
    for sname in &spawned_funcs {
        let sf = func_map[*sname];
        emit_spawn_entry_fn(&mut functions, sname, sf, &ctx, false);
    }
    for site in &pmap_list {
        emit_pmap_worker(&mut functions, site, &ctx, false);
    }

    let mut c = String::with_capacity(8192);
    c.push_str("#define _GNU_SOURCE\n");
    c.push_str("#pragma STDC FP_CONTRACT OFF\n");
    c.push_str("#define MG_API static\n");
    c.push_str("#include <errno.h>\n");
    c.push_str("#include <fcntl.h>\n");
    c.push_str("#include <sys/stat.h>\n");
    c.push_str("#include <math.h>\n");
    c.push_str("#include <pthread.h>\n");
    c.push_str("#include <stdbool.h>\n");
    c.push_str("#include <stdint.h>\n");
    c.push_str("#include <stdio.h>\n");
    c.push_str("#include <stdlib.h>\n");
    c.push_str("#include <string.h>\n");
    c.push_str("#include <time.h>\n");
    c.push_str("#include <unistd.h>\n");
    c.push_str("#if defined(__linux__)\n#include <sys/random.h>\n#endif\n");
    let uses_swiss_table = compound_types.iter().any(|ty| matches!(ty, CType::Map(..) | CType::Set(_)));
    if uses_swiss_table || functions.contains("mg_str_find") {
        c.push_str("#if defined(__SSE2__)\n#define MG_USE_SSE2 1\n#include <emmintrin.h>\n#endif\n");
    }
    c.push('\n');
    if uses_threads {
        c.push_str("#define MG_RC_LOAD(p) __atomic_load_n(&(p)->rc, __ATOMIC_ACQUIRE)\n");
        c.push_str("#define MG_RC_LOAD_RELAXED(p) __atomic_load_n(&(p)->rc, __ATOMIC_RELAXED)\n");
        c.push_str("#define MG_RC_INC(p) __atomic_fetch_add(&(p)->rc, UINT64_C(1), __ATOMIC_RELAXED)\n");
        c.push_str("#define MG_RC_DEC_IS_ZERO(p) (__atomic_fetch_sub(&(p)->rc, UINT64_C(1), __ATOMIC_ACQ_REL) == UINT64_C(1))\n\n");
    } else {
        c.push_str("#define MG_RC_LOAD(p) ((p)->rc)\n");
        c.push_str("#define MG_RC_LOAD_RELAXED(p) ((p)->rc)\n");
        c.push_str("#define MG_RC_INC(p) (++(p)->rc)\n");
        c.push_str("#define MG_RC_DEC_IS_ZERO(p) (--(p)->rc == UINT64_C(0))\n\n");
    }
    c.push_str("typedef uint64_t mg_id;\n\n");
    c.push_str("static __attribute__((cold, noreturn, noinline)) void mg_panic(const char *msg) {\n    fprintf(stderr, \"panic: %s\\n\", msg);\n    fflush(stderr);\n    _exit(101);\n}\n");
    c.push_str("static __attribute__((cold, noreturn, noinline)) void mg_panic_at(const char *file, int64_t line, const char *msg) {\n    fprintf(stderr, \"panic at %s:%lld: %s\\n\", file, (long long)line, msg);\n    fflush(stderr);\n    _exit(101);\n}\n");
    c.push_str("static __attribute__((cold, noreturn, noinline)) void mg_panic_oob(const char *file, int64_t line, int64_t idx, int64_t len) {\n    fprintf(stderr, \"panic at %s:%lld: index %lld out of bounds (len %lld)\\n\", file, (long long)line, (long long)idx, (long long)len);\n    fflush(stderr);\n    _exit(101);\n}\n\n");
    for (i, fname) in file_syms.iter().enumerate() {
        let _ = writeln!(c, "static const char mg_src_file_{i}[] = {};", fmt_c_cstr(fname));
    }
    if !file_syms.is_empty() {
        c.push('\n');
    }

    c.push_str("#define MG_ARENA_CAP (4u * 1024u * 1024u)\n");
    let uses_telemetry_early = ctx.uses_telemetry.get();
    if uses_telemetry_early {
        c.push_str("#define MG_TELEMETRY_ENABLED 1\nstatic void mg_rt_record_alloc(uint64_t bytes);\nstatic void mg_rt_fiber_spawned(void);\nstatic void mg_rt_fiber_done(void);\n");
    }
    if uses_threads {
        c.push_str("static _Alignas(64) uint8_t mg_main_arena_buf[MG_ARENA_CAP];\n");
        c.push_str("static _Thread_local uint8_t *mg_arena_buf = NULL;\n");
        c.push_str("static _Thread_local size_t mg_arena_pos = 0;\n");
        c.push_str("#include <sys/mman.h>\nstatic pthread_key_t mg_arena_tls_key;\n");
        c.push_str("static pthread_once_t mg_arena_tls_once = PTHREAD_ONCE_INIT;\n");
        c.push_str("static void mg_arena_tls_free(void *p) { munmap(p, (size_t)MG_ARENA_CAP); }\n");
        c.push_str("static void mg_arena_tls_init(void) { (void)pthread_key_create(&mg_arena_tls_key, mg_arena_tls_free); }\n");
    } else {
        c.push_str("static _Alignas(64) uint8_t mg_arena_buf[MG_ARENA_CAP];\n");
        c.push_str("static size_t mg_arena_pos = 0;\n");
        c.push_str("static inline void *mg_arena_bump(size_t bytes, size_t align, const char *file, int64_t line) {\n    size_t aligned = (mg_arena_pos + (align - 1u)) & ~(align - 1u);\n    if (__builtin_expect(aligned > MG_ARENA_CAP || bytes > MG_ARENA_CAP - aligned, 0)) mg_panic_at(file, line, \"arena out of memory\");\n    void *p = (void *)(mg_arena_buf + aligned);\n    mg_arena_pos = aligned + bytes;\n");
        if uses_telemetry_early {
            c.push_str("    mg_rt_record_alloc((uint64_t)bytes);\n");
        }
        c.push_str("    return p;\n}\n\n");
    }

    emit_arena_cleanup(&mut c, uses_threads);
    c.push('\n');
    if uses_threads {
        c.push_str(include_str!("release_c/fiber.c"));
        c.push('\n');
        c.push_str("static inline void *mg_arena_bump(size_t bytes, size_t align, const char *file, int64_t line) {\n    if (__builtin_expect(!mg_arena_buf, 0)) {\n        if (mg_in_fiber()) {\n            mg_arena_buf = mg_fiber_arena_new();\n        } else {\n            (void)pthread_once(&mg_arena_tls_once, mg_arena_tls_init);\n            mg_arena_buf = mg_arena_map();\n            (void)pthread_setspecific(mg_arena_tls_key, mg_arena_buf);\n        }\n    }\n    size_t aligned = (mg_arena_pos + (align - 1u)) & ~(align - 1u);\n    if (__builtin_expect(aligned > MG_ARENA_CAP || bytes > MG_ARENA_CAP - aligned, 0)) mg_panic_at(file, line, \"arena out of memory\");\n    void *p = (void *)(mg_arena_buf + aligned);\n    mg_arena_pos = aligned + bytes;\n");
        if uses_telemetry_early {
            c.push_str("    mg_rt_record_alloc((uint64_t)bytes);\n");
        }
        c.push_str("    return p;\n}\n\n");
    }
    emit_swiss_ctrl_helpers(&mut c);
    emit_c_numeric_helpers(&mut c);
    emit_c_str_and_sys_helpers(&mut c);
    if !uses_threads {
        c.push_str("static inline void mg_sleep_ms(int64_t ms) { mg_sleep_ms_blocking(ms); }\n");
    }
    c.push_str(include_str!("release_c/context.c"));
    if has_task_scope {
        emit_scope_helpers(&mut c);
    }

    if ctx.small_slices {
        c.push_str("#define MG_STATIC_SMALL_SLAB\n");
    }
    emit_types_and_helpers(
        &mut c,
        mir,
        &eligible,
        &structs,
        &enums,
        &native_structs,
        &native_enums,
        &compound_types,
        &ctx,
    );

    if !extern_decls.is_empty() {
        c.push_str(&extern_decls);
        c.push('\n');
    }

    for f in &mir.funcs {
        if !eligible.contains(f.name.as_str()) {
            continue;
        }
        let _ = writeln!(c, "{};", format_sig(f));
    }
    for sname in &spawned_funcs {
        let sf = func_map[*sname];
        if !sf.params.is_empty() {
            let _ = writeln!(c, "typedef struct mg_spawn_args_{sname} {{");
            for (i, p) in sf.params.iter().enumerate() {
                let pty = CType::from_mir(&p.ty);
                let _ = writeln!(c, "    {} a{i};", pty.c_decl());
            }
            let _ = writeln!(c, "}} mg_spawn_args_{sname};");
        }
        let _ = writeln!(c, "static void *mg_spawn_entry_{sname}(void *raw);");
    }
    for site in &pmap_list {
        emit_pmap_decl(&mut c, site, false);
    }
    c.push('\n');

    let commands = ctx.commands.borrow();
    let uses_net = ctx.uses_net.get();
    let uses_json = ctx.uses_json.get();
    let uses_utf8 = ctx.uses_utf8.get();
    let uses_crypto = ctx.uses_crypto.get();
    let uses_sysops = ctx.uses_sysops.get();
    let uses_telemetry = ctx.uses_telemetry.get();
    if !commands.is_empty() || uses_net || uses_utf8 || uses_crypto {
        c.push_str(include_str!("utf8.h"));
    }
    if uses_telemetry {
        c.push_str(include_str!("release_c/telemetry.c"));
    }
    if !commands.is_empty() {
        c.push_str(include_str!("release_c/command.c"));
    }
    if uses_json {
        c.push_str(include_str!("release_c/json.c"));
    }
    if uses_crypto {
        c.push_str(include_str!("release_c/crypto.c"));
        c.push_str(include_str!("release_c/argon2.c"));
    }
    if uses_sysops {
        c.push_str(include_str!("release_c/sysops.c"));
    }
    if uses_net {
        c.push_str(include_str!("release_c/net.c"));
    }
    display::emit_helpers(&ctx, &mut c);
    json_codec::emit_helpers(&ctx, &mut c);
    c.push_str(&functions);

    if let Some(entry_fn) = entry_fn {
        emit_main_fn(
            &mut c,
            entry_fn,
            counted,
            &entry_name,
            uses_threads,
            uses_sysops,
            uses_net,
            &commands,
        );
    }

    let uses_pthread = uses_threads || uses_net || uses_sysops;
    let vendor_needs = vendor::VendorNeeds {
        json: uses_json,
        http: uses_net,
        crypto: uses_crypto,
    };
    Ok((
        CProgramUnits::Single(c),
        entry_name,
        counted.map(|f| f.name.clone()),
        total_native_count,
        proved_count,
        uses_sqrt,
        uses_pthread,
        uses_net,
        vendor_needs,
    ))
}

pub fn build_c(
    mir: &MirProgram,
    proved_funcs: &HashSet<String>,
    out_path: &str,
    release: bool,
    link: &LinkConfig,
) -> Result<CBuildInfo, String> {
    build_c_inner(mir, proved_funcs, Some(out_path), release, false, link)
}

pub fn build_c_lib(
    mir: &MirProgram,
    proved_funcs: &HashSet<String>,
    out_path: Option<&str>,
    release: bool,
    link: &LinkConfig,
) -> Result<CBuildInfo, String> {
    build_c_inner(mir, proved_funcs, out_path, release, true, link)
}

fn build_c_inner(
    mir: &MirProgram,
    proved_funcs: &HashSet<String>,
    out_path: Option<&str>,
    release: bool,
    lib_mode: bool,
    link: &LinkConfig,
) -> Result<CBuildInfo, String> {
    let t_emit = Instant::now();
    let (units, entry_fn, counted_fn, total_native_count, proved_count, uses_sqrt, uses_pthread, uses_dl, vendor_needs) =
        emit_c_source(mir, proved_funcs, release, lib_mode)?;
    let emit_ms = t_emit.elapsed().as_secs_f64() * 1000.0;

    compile_c_units(
        &units,
        out_path,
        release,
        lib_mode,
        uses_sqrt,
        uses_pthread,
        uses_dl,
        vendor_needs,
        link,
        entry_fn,
        counted_fn,
        emit_ms,
        proved_count,
        total_native_count,
    )
}

struct BuildHasher {
    h1: u64,
    h2: u64,
}

impl BuildHasher {
    fn new(tag: &[u8]) -> Self {
        let mut s = Self {
            h1: 0xcbf29ce484222325,
            h2: 0x9e3779b97f4a7c15,
        };
        s.feed_bytes(tag);
        s
    }

    fn feed_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.h1 ^= b as u64;
            self.h1 = self.h1.wrapping_mul(0x100000001b3);
            self.h2 = self.h2.wrapping_add(b as u64).wrapping_mul(0xbf58476d1ce4e5b9);
            self.h2 ^= self.h2 >> 29;
        }
    }

    fn feed_part(&mut self, s: &str) {
        self.h1 ^= 0xfe;
        self.h1 = self.h1.wrapping_mul(0x100000001b3);
        self.feed_bytes(&(s.len() as u64).to_le_bytes());
        self.feed_bytes(s.as_bytes());
    }

    fn feed_args(&mut self, args: &[String]) {
        for a in args {
            self.h1 ^= 0xff;
            self.h1 = self.h1.wrapping_mul(0x100000001b3);
            for &b in a.as_bytes() {
                self.h1 ^= b as u64;
                self.h1 = self.h1.wrapping_mul(0x100000001b3);
                self.h2 = self.h2.wrapping_add(b as u64).wrapping_mul(0x94d049bb133111eb);
                self.h2 ^= self.h2 >> 31;
            }
        }
    }

    fn finish(self) -> String {
        format!("{:016x}{:016x}", self.h1, self.h2)
    }
}

fn toolchain_fingerprint() -> &'static str {
    static FP: OnceLock<String> = OnceLock::new();
    FP.get_or_init(|| {
        let version = Command::new("clang")
            .arg("--version")
            .output()
            .ok()
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string()
            })
            .unwrap_or_default();
        format!(
            "{}|{}|{}",
            version,
            std::env::consts::ARCH,
            std::env::consts::OS
        )
    })
}

fn is_cache_safe_flag(flag: &str) -> bool {
    let f = flag.trim();
    if matches!(
        f,
        "-O0" | "-O1"
            | "-O2"
            | "-O3"
            | "-Os"
            | "-Oz"
            | "-Og"
            | "-g"
            | "-g0"
            | "-g1"
            | "-g2"
            | "-g3"
            | "-s"
            | "-c"
            | "-pipe"
            | "-pthread"
    ) {
        return true;
    }
    if f.is_empty() || f.starts_with("--") || f.starts_with('@') || !f.starts_with('-') {
        return false;
    }
    if f.starts_with("-Wl,") || f.starts_with("-Wa,") || f.starts_with("-Wp,") {
        return false;
    }
    if (f.starts_with("-std=") || f.starts_with("-D") || f.starts_with("-U"))
        && !f.contains('/')
        && !f.contains('\\')
    {
        return true;
    }
    if f.starts_with("-W") {
        return !f.contains('/') && !f.contains('\\');
    }
    if f.starts_with("-f") {
        if f.contains('=') {
            let v = f.to_ascii_lowercase();
            if v.contains('/')
                || v.contains('\\')
                || v.contains("file")
                || v.contains("profile")
                || v.contains("list")
            {
                return false;
            }
        }
        return true;
    }
    if f.starts_with("-m") {
        return !f.to_ascii_lowercase().contains("native");
    }
    false
}

fn cache_allowed(extra_flags: &[String], clang_flags: &[String]) -> bool {
    if std::env::var("MAGIC_NO_CACHE").ok().as_deref() == Some("1") {
        return false;
    }
    if extra_flags.iter().any(|f| !is_cache_safe_flag(f)) {
        return false;
    }
    if clang_flags.iter().any(|f| !is_cache_safe_flag(f)) {
        return false;
    }
    match std::env::var("MAGIC_CC_ARCH") {
        Ok(v) => {
            let t = v.trim();
            t.is_empty() || t == "none" || is_cache_safe_flag(t)
        }
        Err(_) => true,
    }
}

fn sharded_obj_cache_key(
    toolchain: &str,
    release: bool,
    vendor_fp: &str,
    rt_hdr: &str,
    magic_hdr: Option<&str>,
    src: &str,
    obj_compile_flags: &[String],
) -> String {
    let mut h = BuildHasher::new(b"magic-obj-v3\0");
    h.feed_part(toolchain);
    h.feed_part(if release { "release" } else { "dev" });
    h.feed_part(if magic_hdr.is_some() { "magic-hdr" } else { "rt-only" });
    if !vendor_fp.is_empty() {
        h.feed_part(vendor_fp);
    }
    h.feed_part(rt_hdr);
    if let Some(mh) = magic_hdr {
        h.feed_part(mh);
    }
    h.feed_part(src);
    h.feed_args(obj_compile_flags);
    h.finish()
}

fn sharded_bin_cache_key(
    toolchain: &str,
    release: bool,
    vendor_fp: &str,
    vendor_compile_flags: &[String],
    rt_hdr: &str,
    rt_c: &str,
    magic_hdr: &str,
    helpers_c: &str,
    shards: &[String],
    obj_compile_flags: &[String],
    link_step_flags: &[String],
) -> String {
    let mut h = BuildHasher::new(b"magic-sharded-bin-v3\0");
    h.feed_part(toolchain);
    h.feed_part(if release { "release" } else { "dev" });
    if !vendor_fp.is_empty() {
        h.feed_part(vendor_fp);
        h.feed_part("vendor-flags");
        h.feed_args(vendor_compile_flags);
    }
    h.feed_part(rt_hdr);
    h.feed_part(rt_c);
    h.feed_part(magic_hdr);
    h.feed_part(helpers_c);
    h.feed_part(&shards.len().to_string());
    for s in shards {
        h.feed_part(s);
    }
    h.feed_part("obj-flags");
    h.feed_args(obj_compile_flags);
    h.feed_part("link-flags");
    h.feed_args(link_step_flags);
    h.finish()
}

fn build_cache_key(c_src: &str, vendor_fp: &str, args: &[String]) -> String {
    let mut h = BuildHasher::new(b"magic-build-v2\0");
    h.feed_part(toolchain_fingerprint());
    if !vendor_fp.is_empty() {
        h.feed_part(vendor_fp);
    }
    h.feed_bytes(c_src.as_bytes());
    h.feed_args(args);
    h.finish()
}

fn build_cache_dir() -> Option<PathBuf> {
    if std::env::var("MAGIC_NO_CACHE").ok().as_deref() == Some("1") {
        return None;
    }
    let base = if let Ok(xdg) = std::env::var("XDG_CACHE_HOME") {
        let t = xdg.trim();
        if !t.is_empty() {
            PathBuf::from(t).join("magic").join("build")
        } else {
            std::env::temp_dir().join("magic-build-cache")
        }
    } else if let Ok(home) = std::env::var("HOME") {
        let t = home.trim();
        if !t.is_empty() {
            PathBuf::from(t).join(".cache").join("magic").join("build")
        } else {
            std::env::temp_dir().join("magic-build-cache")
        }
    } else {
        std::env::temp_dir().join("magic-build-cache")
    };
    Some(base)
}

static BUILD_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn is_linker_only_flag(flag: &str) -> bool {
    flag == "-s"
        || flag.starts_with("-Wl,")
        || flag.starts_with("-L")
        || flag.starts_with("-l")
        || flag.starts_with("-fuse-ld=")
        || flag == "-static"
        || flag == "-pie"
        || flag == "-no-pie"
        || flag == "-rdynamic"
}

fn is_link_relevant_extra_flag(flag: &str) -> bool {
    is_linker_only_flag(flag)
        || flag.starts_with("-fsanitize=")
        || flag.starts_with("-fno-sanitize=")
        || flag.starts_with("-fprofile-")
        || flag.starts_with("-fcoverage-")
        || flag == "-fcs-profile-generate"
        || flag.starts_with("-fcs-profile-generate=")
        || flag == "--coverage"
        || flag == "-pg"
        || flag.starts_with("-g")
        || flag == "-pthread"
}

fn is_nonempty_regular_file(path: &std::path::Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_file() && m.len() > 0)
        .unwrap_or(false)
}

fn map_clang_spawn_err(e: std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::NotFound {
        "Clang was not found on PATH. Install Clang for native builds or use magic run or magic build --wasm.".to_string()
    } else {
        format!("failed to invoke clang: {e}")
    }
}

fn try_restore_cached_binary(cached_bin: &PathBuf, target_path: &PathBuf, pid: u32, seq: u64, key: &str) -> bool {
    if !is_nonempty_regular_file(cached_bin) {
        return false;
    }
    let mut tmp_name = target_path.as_os_str().to_os_string();
    tmp_name.push(format!(".tmp.{pid}.{seq}.{key}"));
    let tmp_copy = PathBuf::from(tmp_name);
    if fs::copy(cached_bin, &tmp_copy).is_ok()
        && is_nonempty_regular_file(&tmp_copy)
        && fs::rename(&tmp_copy, target_path).is_ok()
    {
        return true;
    }
    let _ = fs::remove_file(&tmp_copy);
    false
}

fn link_temp_path(target_path: &PathBuf, pid: u32, seq: u64, key: &str) -> PathBuf {
    let mut name = target_path.as_os_str().to_os_string();
    name.push(format!(".link.{pid}_{seq}.{key}"));
    PathBuf::from(name)
}

fn save_cached_binary(dir: &PathBuf, cached_bin: &PathBuf, linked_bin: &PathBuf, pid: u32, seq: u64, key: &str) {
    if !is_nonempty_regular_file(linked_bin) {
        return;
    }
    if fs::create_dir_all(dir).is_ok() {
        let tmp_cache = dir.join(format!("tmp_{pid}_{seq}_{key}.bin"));
        if fs::copy(linked_bin, &tmp_cache).is_ok() && is_nonempty_regular_file(&tmp_cache) {
            if fs::rename(&tmp_cache, cached_bin).is_err() {
                let _ = fs::remove_file(&tmp_cache);
            }
        } else {
            let _ = fs::remove_file(&tmp_cache);
        }
    }
}

fn place_linked_binary(target_path: &PathBuf, linked_bin: &PathBuf, pid: u32, seq: u64) -> Result<(), String> {
    if !is_nonempty_regular_file(linked_bin) {
        let _ = fs::remove_file(linked_bin);
        return Err("clang produced an empty or missing output file".to_string());
    }
    match fs::rename(linked_bin, target_path) {
        Ok(()) => Ok(()),
        Err(rename_err) => {
            let parent = target_path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| PathBuf::from("."));
            let installed = parent.join(format!(
                "{}.inst.{pid}.{seq}",
                target_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "out".to_string())
            ));
            let copy_res = fs::copy(linked_bin, &installed);
            if let Err(e) = copy_res {
                let _ = fs::remove_file(&installed);
                let _ = fs::remove_file(linked_bin);
                return Err(format!(
                    "failed to stage built binary into {}: {e} (rename failed: {rename_err})",
                    parent.display()
                ));
            }
            if !is_nonempty_regular_file(&installed) {
                let _ = fs::remove_file(&installed);
                let _ = fs::remove_file(linked_bin);
                return Err(format!(
                    "staged built binary in {} was empty or invalid (rename failed: {rename_err})",
                    parent.display()
                ));
            }
            let target_res = fs::rename(&installed, target_path);
            let _ = fs::remove_file(linked_bin);
            match target_res {
                Ok(()) => Ok(()),
                Err(e) => {
                    let _ = fs::remove_file(&installed);
                    Err(format!(
                        "failed to install built binary atomically: {e} (rename failed: {rename_err})"
                    ))
                }
            }
        }
    }
}

fn compile_c_units(
    units: &CProgramUnits,
    out_path: Option<&str>,
    release: bool,
    lib_mode: bool,
    uses_sqrt: bool,
    uses_pthread: bool,
    uses_dl: bool,
    vendor_needs: vendor::VendorNeeds,
    link: &LinkConfig,
    entry_fn: String,
    counted_fn: Option<String>,
    emit_ms: f64,
    proved_count: usize,
    total_native_count: usize,
) -> Result<CBuildInfo, String> {
    let pid = std::process::id();
    let seq = BUILD_SEQ.fetch_add(1, Ordering::Relaxed);
    let tag = if lib_mode {
        "lib"
    } else if release {
        "rel"
    } else {
        "dev"
    };
    let tmp_obj = if lib_mode && out_path.is_none() {
        Some(std::env::temp_dir().join(format!("magic_{tag}_{pid}_{seq}.o")))
    } else {
        None
    };
    let target_path = out_path
        .map(PathBuf::from)
        .unwrap_or_else(|| tmp_obj.clone().unwrap());

    let mut clang_flags: Vec<String> = vec![
        "-std=c11".into(),
        "-ffp-contract=off".into(),
        "-fno-math-errno".into(),
        "-fno-finite-loops".into(),
    ];
    if lib_mode {
        clang_flags.push("-c".into());
    }
    let mut arch_flag: Option<String> = None;
    if release {
        clang_flags.push("-O3".into());
        let arch_override = std::env::var("MAGIC_CC_ARCH").ok();
        match arch_override.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some("none") => {}
            Some(flag) => {
                clang_flags.push(flag.into());
                arch_flag = Some(flag.into());
            }
            None => {
                if cfg!(target_arch = "x86_64") {
                    clang_flags.push("-march=x86-64-v3".into());
                    arch_flag = Some("-march=x86-64-v3".into());
                } else if cfg!(target_arch = "aarch64") {
                    clang_flags.push("-mcpu=native".into());
                    arch_flag = Some("-mcpu=native".into());
                }
            }
        }
        if !lib_mode {
            if std::env::var("MAGIC_CC_LTO").ok().as_deref() == Some("1") {
                clang_flags.push("-flto".into());
            }
            if cfg!(target_os = "linux") {
                clang_flags.push("-s".into());
            }
        }
    } else {
        clang_flags.push("-O0".into());
    }
    let mut extra_flags: Vec<String> = Vec::new();
    if let Ok(extra) = std::env::var("MAGIC_CC_FLAGS") {
        for flag in extra.split_whitespace() {
            clang_flags.push(flag.into());
            extra_flags.push(flag.into());
        }
    }
    let vendor_units = vendor::units(&vendor_needs);
    let vendor_fp = if vendor_units.is_empty() {
        String::new()
    } else {
        vendor::fingerprint(&vendor_units)
    };
    let mut vendor_compile_flags: Vec<String> = vec![
        "-std=c11".into(),
        "-O3".into(),
        "-w".into(),
        "-ffunction-sections".into(),
        "-fdata-sections".into(),
    ];
    if let Some(ref af) = arch_flag {
        vendor_compile_flags.push(af.clone());
    }
    for f in &extra_flags {
        if !is_linker_only_flag(f) && !(lib_mode && (f == "-flto" || f.starts_with("-flto="))) {
            vendor_compile_flags.push(f.clone());
        }
    }
    let mut vendor_defines: Vec<String> = Vec::new();
    for u in &vendor_units {
        for def in u.defines {
            let arg = format!("-D{def}");
            if !vendor_defines.contains(&arg) {
                vendor_defines.push(arg);
            }
        }
    }
    let mut link_flags: Vec<String> = Vec::new();
    if !lib_mode {
        if !vendor_units.is_empty() {
            if cfg!(target_os = "macos") {
                link_flags.push("-Wl,-dead_strip".into());
            } else {
                link_flags.push("-Wl,--gc-sections".into());
            }
        }
        for dir in &link.lib_dirs {
            link_flags.push(format!("-L{dir}"));
        }
        let mut linked_m = false;
        for lib in &link.libs {
            if lib == "m" {
                linked_m = true;
            }
            link_flags.push(format!("-l{lib}"));
        }
        if uses_sqrt && !linked_m {
            link_flags.push("-lm".into());
        }
        if uses_pthread {
            link_flags.push("-lpthread".into());
        }
        if uses_dl && cfg!(target_os = "linux") {
            link_flags.push("-ldl".into());
        }
    }

    let cache_ok = cache_allowed(&extra_flags, &clang_flags);
    let t_clang = Instant::now();
    match units {
        CProgramUnits::Single(c_src) => {
            let c_path = std::env::temp_dir().join(format!("magic_{tag}_{pid}_{seq}.c"));
            let cache_dir = build_cache_dir();
            let cache_entry = if !lib_mode
                && cache_ok
                && link.lib_dirs.is_empty()
                && link.libs.is_empty()
            {
                cache_dir.as_ref().map(|dir| {
                    let mut key_args = clang_flags.clone();
                    key_args.extend(link_flags.iter().cloned());
                    let key = build_cache_key(c_src, &vendor_fp, &key_args);
                    (dir.clone(), dir.join(format!("{key}.bin")), key)
                })
            } else {
                None
            };

            if let Some((_, ref cached_bin, ref key)) = cache_entry {
                if try_restore_cached_binary(cached_bin, &target_path, pid, seq, key) {
                    let clang_ms = t_clang.elapsed().as_secs_f64() * 1000.0;
                    let binary_bytes = fs::metadata(&target_path).map(|m| m.len()).unwrap_or(0);
                    return Ok(CBuildInfo {
                        entry_fn,
                        counted_fn,
                        binary_bytes,
                        emit_ms,
                        clang_ms,
                        proved_count,
                        total_native_count,
                    });
                }
            }

            let vendor_work_guard = if !vendor_units.is_empty() {
                let dir = std::env::temp_dir().join(format!("magic_vendor_{pid}_{seq}"));
                fs::create_dir_all(&dir)
                    .map_err(|e| format!("failed to create vendor build dir: {e}"))?;
                Some(TempDirGuard(dir))
            } else {
                None
            };
            let vendor_build = if let Some(ref guard) = vendor_work_guard {
                let obj_cache = if cache_ok {
                    cache_dir.as_ref().map(|d| d.join("obj"))
                } else {
                    None
                };
                Some(vendor::build(
                    &vendor_units,
                    &vendor_compile_flags,
                    obj_cache.as_deref(),
                    &guard.0,
                )?)
            } else {
                None
            };

            fs::write(&c_path, c_src).map_err(|e| format!("failed to write generated C file: {e}"))?;

            let link_key = match cache_entry {
                Some((_, _, ref key)) => key.clone(),
                None => format!("{seq}"),
            };
            let linked_bin = link_temp_path(&target_path, pid, seq, &link_key);
            let _ = fs::remove_file(&linked_bin);
            let crash = |p: &Option<PathBuf>, tmp: &PathBuf| {
                let _ = fs::remove_file(tmp);
                if let Some(q) = p {
                    let _ = fs::remove_file(q);
                }
            };

            if lib_mode {
                if let (Some(vb), Some(guard)) = (&vendor_build, &vendor_work_guard) {
                    let prog_obj = guard.0.join("prog.o");
                    let mut cmd = Command::new("clang");
                    for f in &clang_flags {
                        if f != "-flto" && !f.starts_with("-flto=") {
                            cmd.arg(f);
                        }
                    }
                    for d in &vendor_defines {
                        cmd.arg(d);
                    }
                    cmd.arg("-I")
                        .arg(&vb.include_dir)
                        .arg(&c_path)
                        .arg("-o")
                        .arg(&prog_obj);
                    let output = cmd.output();
                    let _ = fs::remove_file(&c_path);
                    let output = output.map_err(|e| {
                        crash(&tmp_obj, &linked_bin);
                        map_clang_spawn_err(e)
                    })?;
                    if !output.status.success() {
                        crash(&tmp_obj, &linked_bin);
                        let stderr = String::from_utf8_lossy(&output.stderr);
                        return Err(format!("clang exited with status {}: {stderr}", output.status));
                    }
                    if !is_nonempty_regular_file(&prog_obj) {
                        let _ = fs::remove_file(&prog_obj);
                        crash(&tmp_obj, &linked_bin);
                        return Err("clang produced an empty or missing object file".to_string());
                    }
                    let mut merge = Command::new("clang");
                    merge.arg("-r").arg("-nostdlib").arg(&prog_obj);
                    for obj in &vb.objects {
                        merge.arg(obj);
                    }
                    merge.arg("-o").arg(&linked_bin);
                    let merge_out = merge.output().map_err(|e| {
                        crash(&tmp_obj, &linked_bin);
                        map_clang_spawn_err(e)
                    })?;
                    if !merge_out.status.success() {
                        crash(&tmp_obj, &linked_bin);
                        let stderr = String::from_utf8_lossy(&merge_out.stderr);
                        return Err(format!("clang relocatable merge exited with status {}: {stderr}", merge_out.status));
                    }
                    if !is_nonempty_regular_file(&linked_bin) {
                        crash(&tmp_obj, &linked_bin);
                        return Err("clang relocatable merge produced an empty or missing object file".to_string());
                    }
                } else {
                    let mut cmd = Command::new("clang");
                    for f in &clang_flags {
                        cmd.arg(f);
                    }
                    cmd.arg(&c_path).arg("-o").arg(&linked_bin);
                    let output = cmd.output();
                    let _ = fs::remove_file(&c_path);
                    let output = output.map_err(|e| {
                        crash(&tmp_obj, &linked_bin);
                        map_clang_spawn_err(e)
                    })?;
                    if !output.status.success() {
                        crash(&tmp_obj, &linked_bin);
                        let stderr = String::from_utf8_lossy(&output.stderr);
                        return Err(format!("clang exited with status {}: {stderr}", output.status));
                    }
                    if !is_nonempty_regular_file(&linked_bin) {
                        crash(&tmp_obj, &linked_bin);
                        return Err("clang produced an empty or missing object file".to_string());
                    }
                }
            } else {
                let mut cmd = Command::new("clang");
                for f in &clang_flags {
                    cmd.arg(f);
                }
                if let Some(ref vb) = vendor_build {
                    for d in &vendor_defines {
                        cmd.arg(d);
                    }
                    cmd.arg("-I").arg(&vb.include_dir);
                }
                cmd.arg(&c_path);
                if let Some(ref vb) = vendor_build {
                    for obj in &vb.objects {
                        cmd.arg(obj);
                    }
                }
                cmd.arg("-o").arg(&linked_bin);
                for f in &link_flags {
                    cmd.arg(f);
                }
                let output = cmd.output();
                let _ = fs::remove_file(&c_path);
                let output = output.map_err(|e| {
                    crash(&tmp_obj, &linked_bin);
                    map_clang_spawn_err(e)
                })?;

                if !output.status.success() {
                    crash(&tmp_obj, &linked_bin);
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    return Err(format!("clang exited with status {}: {stderr}", output.status));
                }
                if !is_nonempty_regular_file(&linked_bin) {
                    crash(&tmp_obj, &linked_bin);
                    return Err("clang produced an empty or missing executable".to_string());
                }
            }
            if let Some((ref dir, ref cached_bin, ref key)) = cache_entry {
                save_cached_binary(dir, cached_bin, &linked_bin, pid, seq, key);
            }
            if let Err(e) = place_linked_binary(&target_path, &linked_bin, pid, seq) {
                if let Some(p) = &tmp_obj {
                    let _ = fs::remove_file(p);
                }
                return Err(e);
            }
            let clang_ms = t_clang.elapsed().as_secs_f64() * 1000.0;
            let binary_bytes = fs::metadata(&target_path).map(|m| m.len()).unwrap_or(0);
            if let Some(p) = &tmp_obj {
                let _ = fs::remove_file(p);
            }
            Ok(CBuildInfo {
                entry_fn,
                counted_fn,
                binary_bytes,
                emit_ms,
                clang_ms,
                proved_count,
                total_native_count,
            })
        }
        CProgramUnits::Sharded {
            rt_hdr,
            rt_c,
            magic_hdr,
            helpers_c,
            shards,
        } => {
            let obj_compile_flags: Vec<String> = clang_flags
                .iter()
                .filter(|f| !is_linker_only_flag(f))
                .cloned()
                .collect();
            let mut link_step_flags: Vec<String> = Vec::new();
            if release && cfg!(target_os = "linux") {
                link_step_flags.push("-s".into());
            }
            for f in &extra_flags {
                if is_link_relevant_extra_flag(f) {
                    link_step_flags.push(f.clone());
                }
            }
            link_step_flags.extend(link_flags.iter().cloned());

            let cache_dir = build_cache_dir();
            let full_cache_entry = if cache_ok
                && link.lib_dirs.is_empty()
                && link.libs.is_empty()
            {
                cache_dir.as_ref().map(|dir| {
                    let key = sharded_bin_cache_key(
                        toolchain_fingerprint(),
                        release,
                        &vendor_fp,
                        &vendor_compile_flags,
                        rt_hdr,
                        rt_c,
                        magic_hdr,
                        helpers_c,
                        shards,
                        &obj_compile_flags,
                        &link_step_flags,
                    );
                    (dir.clone(), dir.join(format!("{key}.bin")), key)
                })
            } else {
                None
            };

            if let Some((_, ref cached_bin, ref key)) = full_cache_entry {
                if try_restore_cached_binary(cached_bin, &target_path, pid, seq, key) {
                    let clang_ms = t_clang.elapsed().as_secs_f64() * 1000.0;
                    let binary_bytes = fs::metadata(&target_path).map(|m| m.len()).unwrap_or(0);
                    return Ok(CBuildInfo {
                        entry_fn,
                        counted_fn,
                        binary_bytes,
                        emit_ms,
                        clang_ms,
                        proved_count,
                        total_native_count,
                    });
                }
            }

            let work_dir = std::env::temp_dir().join(format!("magic_sharded_{pid}_{seq}"));
            fs::create_dir_all(&work_dir)
                .map_err(|e| format!("failed to create sharded build dir: {e}"))?;
            let _guard = TempDirGuard(work_dir.clone());

            fs::write(work_dir.join("rt_hdr.h"), rt_hdr)
                .map_err(|e| format!("failed to write rt_hdr.h: {e}"))?;
            fs::write(work_dir.join("magic_hdr.h"), magic_hdr)
                .map_err(|e| format!("failed to write magic_hdr.h: {e}"))?;

            let obj_cache_dir = if cache_ok {
                cache_dir.as_ref().map(|d| d.join("obj"))
            } else {
                None
            };
            if let Some(ref odir) = obj_cache_dir {
                let _ = fs::create_dir_all(odir);
            }

            let vendor_build = if !vendor_units.is_empty() {
                Some(vendor::build(
                    &vendor_units,
                    &vendor_compile_flags,
                    obj_cache_dir.as_deref(),
                    &work_dir,
                )?)
            } else {
                None
            };

            struct ObjTask<'a> {
                name: String,
                src: &'a str,
                key: String,
                final_obj: PathBuf,
                cached_target: Option<PathBuf>,
            }

            let mut obj_paths: Vec<PathBuf> = Vec::with_capacity(shards.len() + 2 + vendor_units.len());
            let mut misses: Vec<ObjTask<'_>> = Vec::new();

            let mut unit_inputs: Vec<(String, &str, bool)> = Vec::with_capacity(shards.len() + 2);
            unit_inputs.push(("rt".into(), rt_c.as_str(), false));
            unit_inputs.push(("helpers".into(), helpers_c.as_str(), true));
            for (i, shard_src) in shards.iter().enumerate() {
                unit_inputs.push((format!("shard_{i}"), shard_src.as_str(), true));
            }

            for (name, src, uses_magic_hdr) in unit_inputs {
                let key = sharded_obj_cache_key(
                    toolchain_fingerprint(),
                    release,
                    &vendor_fp,
                    rt_hdr,
                    if uses_magic_hdr { Some(magic_hdr.as_str()) } else { None },
                    src,
                    &obj_compile_flags,
                );
                if let Some(ref odir) = obj_cache_dir {
                    let cached_obj = odir.join(format!("{key}.o"));
                    if is_nonempty_regular_file(&cached_obj) {
                        obj_paths.push(cached_obj);
                        continue;
                    }
                    obj_paths.push(cached_obj.clone());
                    misses.push(ObjTask {
                        name,
                        src,
                        key,
                        final_obj: cached_obj.clone(),
                        cached_target: Some(cached_obj),
                    });
                } else {
                    let local_obj = work_dir.join(format!("{name}.o"));
                    obj_paths.push(local_obj.clone());
                    misses.push(ObjTask {
                        name,
                        src,
                        key,
                        final_obj: local_obj,
                        cached_target: None,
                    });
                }
            }

            if !misses.is_empty() {
                let avail = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
                let worker_count = sharded_worker_count(misses.len(), avail);
                let next_idx = AtomicUsize::new(0);
                let first_err: Mutex<Option<String>> = Mutex::new(None);
                let vendor_inc = vendor_build.as_ref().map(|vb| vb.include_dir.clone());

                std::thread::scope(|scope| {
                    for _ in 0..worker_count {
                        scope.spawn(|| loop {
                            if first_err.lock().unwrap().is_some() {
                                break;
                            }
                            let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                            if idx >= misses.len() {
                                break;
                            }
                            let task = &misses[idx];
                            let src_path = work_dir.join(format!("{}.c", task.name));
                            if let Err(e) = fs::write(&src_path, task.src) {
                                let mut slot = first_err.lock().unwrap();
                                if slot.is_none() {
                                    *slot = Some(format!("failed to write {}: {e}", task.name));
                                }
                                break;
                            }
                            let compile_out = if let Some(ref odir) = obj_cache_dir {
                                odir.join(format!("tmp_{pid}_{seq}_{idx}_{}.o", task.key))
                            } else {
                                task.final_obj.clone()
                            };
                            let mut cmd = Command::new("clang");
                            for f in &obj_compile_flags {
                                cmd.arg(f);
                            }
                            if let Some(ref vinc) = vendor_inc {
                                for d in &vendor_defines {
                                    cmd.arg(d);
                                }
                                cmd.arg("-I").arg(vinc);
                            }
                            cmd.arg("-I")
                                .arg(&work_dir)
                                .arg("-c")
                                .arg(&src_path)
                                .arg("-o")
                                .arg(&compile_out);
                            let out = match cmd.output() {
                                Ok(o) => o,
                                Err(e) => {
                                    let _ = fs::remove_file(&compile_out);
                                    let mut slot = first_err.lock().unwrap();
                                    if slot.is_none() {
                                        *slot = Some(map_clang_spawn_err(e));
                                    }
                                    break;
                                }
                            };
                            let _ = fs::remove_file(&src_path);
                            if !out.status.success() {
                                let _ = fs::remove_file(&compile_out);
                                let stderr = String::from_utf8_lossy(&out.stderr);
                                let mut slot = first_err.lock().unwrap();
                                if slot.is_none() {
                                    *slot = Some(format!(
                                        "clang exited with status {} compiling {}: {stderr}",
                                        out.status, task.name
                                    ));
                                }
                                break;
                            }
                            if !is_nonempty_regular_file(&compile_out) {
                                let _ = fs::remove_file(&compile_out);
                                let mut slot = first_err.lock().unwrap();
                                if slot.is_none() {
                                    *slot = Some(format!(
                                        "clang produced an empty or missing object file compiling {}",
                                        task.name
                                    ));
                                }
                                break;
                            }
                            if let Some(ref cached_obj) = task.cached_target {
                                if fs::rename(&compile_out, cached_obj).is_err() {
                                    if !is_nonempty_regular_file(cached_obj) {
                                        let _ = fs::remove_file(&compile_out);
                                        let mut slot = first_err.lock().unwrap();
                                        if slot.is_none() {
                                            *slot = Some(format!("failed to store cached object for {}", task.name));
                                        }
                                        break;
                                    }
                                    let _ = fs::remove_file(&compile_out);
                                }
                            }
                        });
                    }
                });

                if let Some(err) = first_err.into_inner().unwrap() {
                    return Err(err);
                }
            }

            if let Some(ref vb) = vendor_build {
                obj_paths.extend(vb.objects.iter().cloned());
            }

            let link_key = match full_cache_entry {
                Some((_, _, ref key)) => key.clone(),
                None => format!("{seq}"),
            };
            let linked_bin = link_temp_path(&target_path, pid, seq, &link_key);
            let _ = fs::remove_file(&linked_bin);
            let mut link_cmd = Command::new("clang");
            for obj in &obj_paths {
                link_cmd.arg(obj);
            }
            link_cmd.arg("-o").arg(&linked_bin);
            for f in &link_step_flags {
                link_cmd.arg(f);
            }
            let link_out = link_cmd.output().map_err(|e| {
                let _ = fs::remove_file(&linked_bin);
                map_clang_spawn_err(e)
            })?;
            if !link_out.status.success() {
                let _ = fs::remove_file(&linked_bin);
                let stderr = String::from_utf8_lossy(&link_out.stderr);
                return Err(format!("clang link exited with status {}: {stderr}", link_out.status));
            }
            if !is_nonempty_regular_file(&linked_bin) {
                let _ = fs::remove_file(&linked_bin);
                return Err("clang link produced an empty or missing executable".to_string());
            }
            if let Some((ref dir, ref cached_bin, ref key)) = full_cache_entry {
                save_cached_binary(dir, cached_bin, &linked_bin, pid, seq, key);
            }
            place_linked_binary(&target_path, &linked_bin, pid, seq)?;
            let clang_ms = t_clang.elapsed().as_secs_f64() * 1000.0;
            let binary_bytes = fs::metadata(&target_path).map(|m| m.len()).unwrap_or(0);
            Ok(CBuildInfo {
                entry_fn,
                counted_fn,
                binary_bytes,
                emit_ms,
                clang_ms,
                proved_count,
                total_native_count,
            })
        }
    }
}

#[cfg(test)]
mod cache_safety_tests {
    use super::{
        cache_allowed, is_cache_safe_flag, is_link_relevant_extra_flag, sharded_bin_cache_key,
        sharded_count_for, sharded_obj_cache_key, sharded_worker_count,
    };

    fn flags(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn sharded_count_threshold_override_and_cap() {
        assert_eq!(sharded_count_for(47, false, false, false, None, 24), None);
        assert_eq!(sharded_count_for(48, true, false, false, None, 24), None);
        assert_eq!(sharded_count_for(48, false, true, false, None, 24), None);
        assert_eq!(sharded_count_for(48, false, false, true, None, 24), None);
        assert_eq!(sharded_count_for(48, false, false, false, None, 24), Some(2));
        assert_eq!(sharded_count_for(99, false, false, false, None, 24), Some(4));
        assert_eq!(sharded_count_for(576, false, false, false, None, 24), Some(24));
        assert_eq!(sharded_count_for(576, false, false, false, None, 8), Some(8));
        assert_eq!(sharded_count_for(576, false, false, false, None, 1), Some(2));
        assert_eq!(sharded_count_for(2048, false, false, false, None, 64), Some(24));
        assert_eq!(sharded_count_for(48, false, false, false, Some("3"), 24), Some(3));
        assert_eq!(sharded_count_for(48, false, false, false, Some("99"), 24), Some(32));
        assert_eq!(sharded_count_for(99, false, false, false, Some("1"), 24), Some(4));
        assert_eq!(sharded_count_for(99, false, false, false, Some("bad"), 24), Some(4));
        assert_eq!(sharded_count_for(47, false, false, false, Some("8"), 24), None);
    }

    #[test]
    fn sharded_worker_pool_bounds() {
        assert_eq!(sharded_worker_count(1, 24), 1);
        assert_eq!(sharded_worker_count(6, 24), 6);
        assert_eq!(sharded_worker_count(26, 24), 24);
        assert_eq!(sharded_worker_count(30, 64), 24);
        assert_eq!(sharded_worker_count(24, 8), 8);
        assert_eq!(sharded_worker_count(24, 1), 1);
    }

    #[test]
    fn sharded_cache_keys_isolate_mode_and_headers() {
        let dev_flags = flags(&["-std=c11", "-O0"]);
        let rel_flags = flags(&["-std=c11", "-O3"]);
        let link_flags = flags(&["-lm"]);
        let vendor_flags = flags(&["-std=c11", "-O3"]);
        let shards = vec!["void f(void){}".to_string()];

        let rt_dev_a = sharded_obj_cache_key("tc", false, "", "rt_h", None, "rt_c", &dev_flags);
        let rt_dev_b = sharded_obj_cache_key("tc", false, "", "rt_h", None, "rt_c", &dev_flags);
        let rt_rel = sharded_obj_cache_key("tc", true, "", "rt_h", None, "rt_c", &rel_flags);
        let rt_same_flags_rel =
            sharded_obj_cache_key("tc", true, "", "rt_h", None, "rt_c", &dev_flags);
        assert_eq!(rt_dev_a, rt_dev_b);
        assert_ne!(rt_dev_a, rt_rel);
        assert_ne!(rt_dev_a, rt_same_flags_rel);

        let shard_h1 =
            sharded_obj_cache_key("tc", false, "", "rt_h", Some("mh1"), "s_c", &dev_flags);
        let shard_h2 =
            sharded_obj_cache_key("tc", false, "", "rt_h", Some("mh2"), "s_c", &dev_flags);
        assert_ne!(shard_h1, shard_h2);

        let bin_dev = sharded_bin_cache_key(
            "tc",
            false,
            "",
            &vendor_flags,
            "rt_h",
            "rt_c",
            "mh1",
            "helpers",
            &shards,
            &dev_flags,
            &link_flags,
        );
        let bin_rel = sharded_bin_cache_key(
            "tc",
            true,
            "",
            &vendor_flags,
            "rt_h",
            "rt_c",
            "mh1",
            "helpers",
            &shards,
            &rel_flags,
            &link_flags,
        );
        let bin_rel_same_flags = sharded_bin_cache_key(
            "tc",
            true,
            "",
            &vendor_flags,
            "rt_h",
            "rt_c",
            "mh1",
            "helpers",
            &shards,
            &dev_flags,
            &link_flags,
        );
        assert_ne!(bin_dev, bin_rel);
        assert_ne!(bin_dev, bin_rel_same_flags);
    }

    #[test]
    fn unsafe_external_input_flags_disable_cache() {
        for bad in [
            "--sysroot=/test/sysroot",
            "-Wl,--version-script=foo",
            "-I/inc",
            "-march=native",
            "-mcpu=native",
        ] {
            assert!(!is_cache_safe_flag(bad), "expected rejected: {bad}");
            assert!(
                !cache_allowed(&flags(&[bad]), &flags(&["-O3"])),
                "cache must be disabled for {bad}"
            );
            assert!(
                !cache_allowed(&flags(&["-O3"]), &flags(&[bad])),
                "cache must be disabled for clang flag {bad}"
            );
        }
    }

    #[test]
    fn safe_codegen_flags_keep_cache_enabled() {
        for good in [
            "-O3",
            "-march=x86-64-v3",
            "-DMG_NATIVE_FIBERS=0",
            "-fsanitize=address",
        ] {
            assert!(is_cache_safe_flag(good), "expected accepted: {good}");
            assert!(
                cache_allowed(&flags(&[good]), &flags(&["-O3"])),
                "cache must stay enabled for {good}"
            );
        }
    }

    #[test]
    fn blocklisted_external_inputs_are_rejected() {
        for bad in [
            "-L/lib",
            "-lm",
            "-B/usr/bin",
            "-include foo.h",
            "@response.rsp",
            "-fsanitize-blacklist=/test/sanitizer-list",
            "-fprofile-use=prof",
            "-fdebug-compilation-dir=/test/build",
            "--version",
            "notaflag",
        ] {
            assert!(!is_cache_safe_flag(bad), "expected rejected: {bad}");
            assert!(!cache_allowed(&flags(&[bad]), &flags(&["-O3"])));
        }
    }

    #[test]
    fn profiling_and_coverage_flags_forwarded_to_sharded_link_and_key() {
        for flag in [
            "-fprofile-instr-generate",
            "-fprofile-generate",
            "-fcoverage-mapping",
            "--coverage",
            "-pg",
        ] {
            assert!(is_link_relevant_extra_flag(flag), "expected link-relevant: {flag}");
        }
        let dev_flags = flags(&["-std=c11", "-O0"]);
        let prof_flags = flags(&["-std=c11", "-O0", "-fprofile-instr-generate"]);
        let base_link = flags(&["-lm"]);
        let prof_link = flags(&["-fprofile-instr-generate", "-lm"]);
        let vendor_flags = flags(&["-std=c11", "-O3"]);
        let shards = vec!["void f(void){}".to_string()];
        let k_base = sharded_bin_cache_key(
            "tc", false, "", &vendor_flags, "rt_h", "rt_c", "mh", "h", &shards, &dev_flags, &base_link,
        );
        let k_prof_link_only = sharded_bin_cache_key(
            "tc", false, "", &vendor_flags, "rt_h", "rt_c", "mh", "h", &shards, &dev_flags, &prof_link,
        );
        let k_prof_both = sharded_bin_cache_key(
            "tc", false, "", &vendor_flags, "rt_h", "rt_c", "mh", "h", &shards, &prof_flags, &prof_link,
        );
        assert_ne!(k_base, k_prof_link_only);
        assert_ne!(k_base, k_prof_both);
        assert_ne!(k_prof_link_only, k_prof_both);
    }
}
