use std::borrow::Borrow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::Hash;
use std::sync::Arc;

use crate::ast::*;

pub const MANGLED_PREFIX: &str = "__mgI0";

fn enc_chunk(s: &str) -> String {
    let mut body = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            body.push(c);
        } else {
            body.push('_');
            body.push_str(&format!("{:x}", c as u32));
            body.push('_');
        }
    }
    format!("{}_{}", body.len(), body)
}

fn enc_seq(args: &[Type]) -> String {
    let mut out = format!("{}_", args.len());
    for a in args {
        let m = mangle_type(a);
        out.push_str(&format!("{}_{}", m.len(), m));
    }
    out
}

fn enc_pair(a: &Type, b: &Type) -> String {
    let ma = mangle_type(a);
    let mb = mangle_type(b);
    format!("{}_{}{}_{}", ma.len(), ma, mb.len(), mb)
}

pub fn mangle_type(ty: &Type) -> String {
    match ty {
        Type::I8 => "i8".into(),
        Type::I16 => "i16".into(),
        Type::I32 => "i32".into(),
        Type::I64 => "i64".into(),
        Type::U8 => "u8".into(),
        Type::U16 => "u16".into(),
        Type::U32 => "u32".into(),
        Type::U64 => "u64".into(),
        Type::F32 => "f32".into(),
        Type::F64 => "f64".into(),
        Type::Bool => "bool".into(),
        Type::Str => "str".into(),
        Type::StrBuf => "strbuf".into(),
        Type::File => "file".into(),
        Type::Context => "context".into(),
        Type::Bytes => "bytes".into(),
        Type::Void => "void".into(),
        Type::Unknown => "unk".into(),
        Type::Error => "err".into(),
        Type::Struct(s) => format!("S{}", enc_chunk(s)),
        Type::Enum(s) => format!("E{}", enc_chunk(s)),
        Type::BytesView => "bv".into(),
        Type::StrView => "sv".into(),
        Type::Array(inner, n) => format!("F{n}_{}", mangle_type(inner)),
        Type::List(inner) => format!("L{}", mangle_type(inner)),
        Type::Map(k, v) => format!("M{}", enc_pair(k, v)),
        Type::Set(inner) => format!("A{}", mangle_type(inner)),
        Type::Chan(inner) => format!("C{}", mangle_type(inner)),
        Type::Mutex(inner) => format!("X{}", mangle_type(inner)),
        Type::Result(ok, err) => format!("R{}", enc_pair(ok, err)),
        Type::Option(inner) => format!("O{}", mangle_type(inner)),
        Type::Pool(inner) => format!("P{}", mangle_type(inner)),
        Type::Id(inner) => format!("D{}", mangle_type(inner)),
        Type::Table(inner) => format!("T{}", mangle_type(inner)),
        Type::Idx(inner) => format!("Q{}", mangle_type(inner)),
        Type::Tuple(elems) => format!("Y{}", enc_seq(elems)),
        Type::Generic(name, args) => {
            if args.is_empty() {
                format!("G{}", enc_chunk(name))
            } else {
                mangle_name(name, args)
            }
        }
        Type::Simd(kind) => format!("V{}", kind.name()),
        Type::Mask(lanes) => format!("W{lanes}"),
        Type::ArenaRef(inner) => format!("H{}", mangle_type(inner)),
    }
}

pub fn mangle_name(base: &str, args: &[Type]) -> String {
    if args.is_empty() {
        return base.to_string();
    }
    format!("{MANGLED_PREFIX}{}{}", enc_chunk(base), enc_seq(args))
}

#[cfg(not(target_arch = "wasm32"))]
pub fn is_specialization_of(symbol: &str, source: &str) -> bool {
    symbol.strip_prefix(MANGLED_PREFIX).is_some_and(|rest| rest.starts_with(&enc_chunk(source)))
}

fn strip_generated_prefix(name: &str) -> &str {
    let mut rest = name;
    loop {
        let mut advanced = false;
        for pfx in ["__priv_", "__mgm"] {
            if let Some(r) = rest.strip_prefix(pfx) {
                if let Some(idx) = r.find("__") {
                    if idx > 0 && r[..idx].bytes().all(|b| b.is_ascii_digit()) {
                        rest = &r[idx + 2..];
                        advanced = true;
                    }
                }
            }
        }
        if !advanced {
            return rest;
        }
    }
}

pub(crate) fn source_name(name: &str) -> String {
    let name = strip_generated_prefix(name);
    let decoded = (|| {
        let (size, encoded) = name.strip_prefix(MANGLED_PREFIX)?.split_once('_')?;
        let encoded = encoded.get(..size.parse::<usize>().ok()?)?;
        let mut decoded = String::new();
        for (i, part) in encoded.split('_').enumerate() {
            if i % 2 == 0 {
                decoded.push_str(part);
            } else {
                decoded.push(char::from_u32(u32::from_str_radix(part, 16).ok()?)?);
            }
        }
        Some(decoded)
    })();
    decoded.as_deref().map_or(name, strip_generated_prefix).to_owned()
}

fn has_priv_scope_prefix(name: &str) -> bool {
    if let Some(r) = name.strip_prefix("__priv_") {
        if let Some(idx) = r.find("__") {
            return idx > 0 && r[..idx].bytes().all(|b| b.is_ascii_digit());
        }
    }
    false
}

pub fn is_reserved_internal_name(name: &str) -> bool {
    let rest = strip_generated_prefix(name);
    rest.starts_with(MANGLED_PREFIX)
        || rest.starts_with("__magic$")
        || has_priv_scope_prefix(name)
        || has_priv_scope_prefix(rest)
}

pub fn type_has_unknown(ty: &Type) -> bool {
    match ty {
        Type::Unknown => true,
        Type::Error => true,
        Type::Array(a, _) | Type::List(a) | Type::Set(a) | Type::Chan(a) | Type::Mutex(a) | Type::Option(a) | Type::Pool(a) | Type::Id(a) | Type::Table(a) | Type::Idx(a) => type_has_unknown(a),
        Type::Map(k, v) | Type::Result(k, v) => type_has_unknown(k) || type_has_unknown(v),
        Type::Tuple(elems) => elems.iter().any(type_has_unknown),
        Type::Generic(_, args) => args.iter().any(type_has_unknown),
        _ => false,
    }
}

pub fn type_contains_param(ty: &Type, tparams: &[String]) -> bool {
    match ty {
        Type::Struct(n) => tparams.iter().any(|p| p == n),
        Type::Array(a, _) | Type::List(a) | Type::Set(a) | Type::Chan(a) | Type::Mutex(a) | Type::Option(a) | Type::Pool(a) | Type::Id(a) | Type::Table(a) | Type::Idx(a) => {
            type_contains_param(a, tparams)
        }
        Type::Map(k, v) | Type::Result(k, v) => {
            type_contains_param(k, tparams) || type_contains_param(v, tparams)
        }
        Type::Tuple(elems) => elems.iter().any(|a| type_contains_param(a, tparams)),
        Type::Generic(_, args) => args.iter().any(|a| type_contains_param(a, tparams)),
        _ => false,
    }
}

pub fn subst_type(ty: &Type, map: &HashMap<String, Type>) -> Type {
    match ty {
        Type::Struct(n) => {
            if let Some(rep) = map.get(n) {
                rep.clone()
            } else {
                ty.clone()
            }
        }
        Type::List(a) => Type::List(Box::new(subst_type(a, map))),
        Type::Array(a, n) => Type::Array(Box::new(subst_type(a, map)), *n),
        Type::Map(k, v) => Type::Map(Box::new(subst_type(k, map)), Box::new(subst_type(v, map))),
        Type::Set(a) => Type::Set(Box::new(subst_type(a, map))),
        Type::Chan(a) => Type::Chan(Box::new(subst_type(a, map))),
        Type::Mutex(a) => Type::Mutex(Box::new(subst_type(a, map))),
        Type::Result(ok, err) => Type::Result(Box::new(subst_type(ok, map)), Box::new(subst_type(err, map))),
        Type::Option(a) => Type::Option(Box::new(subst_type(a, map))),
        Type::Pool(a) => Type::Pool(Box::new(subst_type(a, map))),
        Type::Id(a) => Type::Id(Box::new(subst_type(a, map))),
        Type::Table(a) => Type::Table(Box::new(subst_type(a, map))),
        Type::Idx(a) => Type::Idx(Box::new(subst_type(a, map))),
        Type::Tuple(elems) => Type::Tuple(elems.iter().map(|a| subst_type(a, map)).collect()),
        Type::Generic(name, args) => {
            Type::Generic(name.clone(), args.iter().map(|a| subst_type(a, map)).collect())
        }
        _ => ty.clone(),
    }
}

pub fn subst_expr(expr: &Expr, map: &HashMap<String, Type>) -> Expr {
    let kind = match &expr.kind {
        ExprKind::Int(n) => ExprKind::Int(*n),
        ExprKind::Float(x) => ExprKind::Float(*x),
        ExprKind::Bool(b) => ExprKind::Bool(*b),
        ExprKind::Str(s) => ExprKind::Str(s.clone()),
        ExprKind::RawStr(s, h) => ExprKind::RawStr(s.clone(), *h),
        ExprKind::Var(v) => ExprKind::Var(v.clone()),
        ExprKind::Interp(parts) => ExprKind::Interp(
            parts
                .iter()
                .map(|p| match p {
                    InterpPart::Text(t) => InterpPart::Text(t.clone()),
                    InterpPart::Expr(e) => InterpPart::Expr(subst_expr(e, map)),
                })
                .collect(),
        ),
        ExprKind::Field(b, f) => ExprKind::Field(Box::new(subst_expr(b, map)), f.clone()),
        ExprKind::Index(a, b) => ExprKind::Index(Box::new(subst_expr(a, map)), Box::new(subst_expr(b, map))),
        ExprKind::Slice(base, start, end) => ExprKind::Slice(
            Box::new(subst_expr(base, map)),
            start.as_ref().map(|s| Box::new(subst_expr(s, map))),
            end.as_ref().map(|e| Box::new(subst_expr(e, map))),
        ),
        ExprKind::MethodCall(b, m, args) => ExprKind::MethodCall(
            Box::new(subst_expr(b, map)),
            m.clone(),
            args.iter()
                .map(|a| CallArg {
                    is_move: a.is_move,
                    is_mut: a.is_mut,
                    expr: subst_expr(&a.expr, map),
                })
                .collect(),
        ),
        ExprKind::ListLit(items, count) => ExprKind::ListLit(items.iter().map(|i| subst_expr(i, map)).collect(), *count),
        ExprKind::TupleLit(items) => ExprKind::TupleLit(items.iter().map(|i| subst_expr(i, map)).collect()),
        ExprKind::MapLit(entries) => ExprKind::MapLit(
            entries
                .iter()
                .map(|(k, v)| (subst_expr(k, map), subst_expr(v, map)))
                .collect(),
        ),
        ExprKind::Lambda(ps, body) => ExprKind::Lambda(ps.clone(), Box::new(subst_expr(body, map))),
        ExprKind::Binary(op, l, r) => {
            ExprKind::Binary(*op, Box::new(subst_expr(l, map)), Box::new(subst_expr(r, map)))
        }
        ExprKind::Unary(op, inner) => ExprKind::Unary(*op, Box::new(subst_expr(inner, map))),
        ExprKind::StructLit(name, targs, fields) => ExprKind::StructLit(
            name.clone(),
            targs.iter().map(|t| subst_type(t, map)).collect(),
            fields.iter().map(|(k, v)| (k.clone(), subst_expr(v, map))).collect(),
        ),
        ExprKind::Call(name, targs, args) => ExprKind::Call(
            name.clone(),
            targs.iter().map(|t| subst_type(t, map)).collect(),
            args.iter()
                .map(|a| CallArg {
                    is_move: a.is_move,
                    is_mut: a.is_mut,
                    expr: subst_expr(&a.expr, map),
                })
                .collect(),
        ),
        ExprKind::TypeRef(name, targs) => {
            ExprKind::TypeRef(name.clone(), targs.iter().map(|t| subst_type(t, map)).collect())
        }
        ExprKind::Try(inner) => ExprKind::Try(Box::new(subst_expr(inner, map))),
        ExprKind::Old(inner) => ExprKind::Old(Box::new(subst_expr(inner, map))),
        ExprKind::Quantifier { is_forall, var, start, end, inclusive, body } => ExprKind::Quantifier {
            is_forall: *is_forall,
            var: var.clone(),
            start: Box::new(subst_expr(start, map)),
            end: Box::new(subst_expr(end, map)),
            inclusive: *inclusive,
            body: Box::new(subst_expr(body, map)),
        },
        ExprKind::If(c, t, e) => ExprKind::If(
            Box::new(subst_expr(c, map)),
            Box::new(subst_expr(t, map)),
            e.as_ref().map(|el| Box::new(subst_expr(el, map))),
        ),
        ExprKind::Match(scrut, arms) => ExprKind::Match(
            Box::new(subst_expr(scrut, map)),
            arms.iter()
                .map(|a| MatchExprArm {
                    pattern: a.pattern.clone(),
                    stmts: a.stmts.iter().map(|s| subst_stmt(s, map)).collect(),
                    value: a.value.as_ref().map(|v| Box::new(subst_expr(v, map))),
                    line: a.line,
                })
                .collect(),
        ),
        ExprKind::Lock { mutex, binding, is_mut, stmts, value } => ExprKind::Lock {
            mutex: Box::new(subst_expr(mutex, map)),
            binding: binding.clone(),
            is_mut: *is_mut,
            stmts: stmts.iter().map(|s| subst_stmt(s, map)).collect(),
            value: value.as_ref().map(|v| Box::new(subst_expr(v, map))),
        },
        ExprKind::Pipe(l, r) => ExprKind::Pipe(Box::new(subst_expr(l, map)), Box::new(subst_expr(r, map))),
    };
    Expr { id: 0, kind, line: expr.line }
}

pub fn subst_stmt(stmt: &Stmt, map: &HashMap<String, Type>) -> Stmt {
    let kind = match &stmt.kind {
        StmtKind::Let(n, m, ty, e) | StmtKind::ScopedLet(n, m, ty, e) => {
            let make = if matches!(stmt.kind, StmtKind::ScopedLet(..)) { StmtKind::ScopedLet } else { StmtKind::Let };
            make(n.clone(), *m, ty.as_ref().map(|t| subst_type(t, map)), subst_expr(e, map))
        }
        StmtKind::Handle(name, value, body) => StmtKind::Handle(name.clone(), subst_expr(value, map), body.iter().map(|s| subst_stmt(s, map)).collect()),
        StmtKind::Block(body) => StmtKind::Block(body.iter().map(|s| subst_stmt(s, map)).collect()),
        StmtKind::LetTuple(binds, ty, e) => {
            StmtKind::LetTuple(binds.clone(), ty.as_ref().map(|t| subst_type(t, map)), subst_expr(e, map))
        }
        StmtKind::Assign(n, e) => StmtKind::Assign(n.clone(), subst_expr(e, map)),
        StmtKind::FieldAssign(b, f, v) => {
            StmtKind::FieldAssign(subst_expr(b, map), f.clone(), subst_expr(v, map))
        }
        StmtKind::IndexAssign(b, i, v) => {
            StmtKind::IndexAssign(subst_expr(b, map), subst_expr(i, map), subst_expr(v, map))
        }
        StmtKind::CompoundAssign(target, op, v) => {
            let target = match target {
                CompoundTarget::Var(n) => CompoundTarget::Var(n.clone()),
                CompoundTarget::Field(b, f) => CompoundTarget::Field(subst_expr(b, map), f.clone()),
                CompoundTarget::Index(b, i) => CompoundTarget::Index(subst_expr(b, map), subst_expr(i, map)),
            };
            StmtKind::CompoundAssign(target, *op, subst_expr(v, map))
        }
        StmtKind::If(c, t, e) => StmtKind::If(
            subst_expr(c, map),
            t.iter().map(|s| subst_stmt(s, map)).collect(),
            e.iter().map(|s| subst_stmt(s, map)).collect(),
        ),
        StmtKind::While(c, invs, b) => StmtKind::While(
            subst_expr(c, map),
            invs.iter().map(|i| subst_expr(i, map)).collect(),
            b.iter().map(|s| subst_stmt(s, map)).collect(),
        ),
        StmtKind::WhileLet { pat, expr, body } => StmtKind::WhileLet {
            pat: pat.clone(),
            expr: subst_expr(expr, map),
            body: body.iter().map(|s| subst_stmt(s, map)).collect(),
        },
        StmtKind::For(v, it, invs, b) => StmtKind::For(
            v.clone(),
            subst_expr(it, map),
            invs.iter().map(|i| subst_expr(i, map)).collect(),
            b.iter().map(|s| subst_stmt(s, map)).collect(),
        ),
        StmtKind::ForRange(v, start, end, inc, invs, b) => StmtKind::ForRange(
            v.clone(),
            subst_expr(start, map),
            subst_expr(end, map),
            *inc,
            invs.iter().map(|i| subst_expr(i, map)).collect(),
            b.iter().map(|s| subst_stmt(s, map)).collect(),
        ),
        StmtKind::Break => StmtKind::Break,
        StmtKind::Continue => StmtKind::Continue,
        StmtKind::Match(scrut, arms) => StmtKind::Match(
            subst_expr(scrut, map),
            arms.iter()
                .map(|a| MatchArm {
                    pattern: a.pattern.clone(),
                    body: a.body.iter().map(|s| subst_stmt(s, map)).collect(),
                    line: a.line,
                })
                .collect(),
        ),
        StmtKind::Arena(b) => StmtKind::Arena(b.iter().map(|s| subst_stmt(s, map)).collect()),
        StmtKind::Scope(b) => StmtKind::Scope(b.iter().map(|s| subst_stmt(s, map)).collect()),
        StmtKind::Lock { mutex, binding, is_mut, body } => StmtKind::Lock {
            mutex: subst_expr(mutex, map),
            binding: binding.clone(),
            is_mut: *is_mut,
            body: body.iter().map(|s| subst_stmt(s, map)).collect(),
        },
        StmtKind::Defer(b) => StmtKind::Defer(b.iter().map(|s| subst_stmt(s, map)).collect()),
        StmtKind::Spawn(fname, args) => StmtKind::Spawn(
            fname.clone(),
            args.iter()
                .map(|a| CallArg {
                    is_move: a.is_move,
                    is_mut: a.is_mut,
                    expr: subst_expr(&a.expr, map),
                })
                .collect(),
        ),
        StmtKind::Assert(e) => StmtKind::Assert(subst_expr(e, map)),
        StmtKind::Return(opt) => StmtKind::Return(opt.as_ref().map(|e| subst_expr(e, map))),
        StmtKind::Expr(e) => StmtKind::Expr(subst_expr(e, map)),
    };
    Stmt { kind, line: stmt.line }
}

pub fn subst_func(f: &FuncDef, new_name: String, map: &HashMap<String, Type>) -> FuncDef {
    FuncDef {
        drop_target: f.drop_target.clone(),
        name: new_name,
        is_priv: f.is_priv,
        extern_c: f.extern_c.clone(),
        type_params: Vec::new(),
        type_bounds: Vec::new(),
        params: f
            .params
            .iter()
            .map(|p| Param { access: p.access,
                name: p.name.clone(),
                is_move: p.is_move,
                is_mut: p.is_mut,
                ty: subst_type(&p.ty, map),
            })
            .collect(),
        ret: subst_type(&f.ret, map),
        needs: f.needs.clone(),
        requires: f.requires.iter().map(|e| subst_expr(e, map)).collect(),
        ensures: f.ensures.iter().map(|e| subst_expr(e, map)).collect(),
        body: f.body.iter().map(|s| subst_stmt(s, map)).collect(),
        module: f.module.clone(),
        source_file: f.source_file.clone(),
        line: f.line,
    }
}

pub fn assign_func_expr_ids(f: &mut FuncDef, next: &mut usize) {
    AssignExprIds(next).func(f);
}


fn merge_unify_type(existing: &Type, incoming: &Type) -> Type {
    match (existing, incoming) {
        (Type::Unknown, other) => other.clone(),
        (other, Type::Unknown) => other.clone(),
        (Type::List(a), Type::List(b)) => Type::List(Box::new(merge_unify_type(a, b))),
        (Type::Map(k1, v1), Type::Map(k2, v2)) => {
            Type::Map(Box::new(merge_unify_type(k1, k2)), Box::new(merge_unify_type(v1, v2)))
        }
        (Type::Set(a), Type::Set(b)) => Type::Set(Box::new(merge_unify_type(a, b))),
        (Type::Chan(a), Type::Chan(b)) => Type::Chan(Box::new(merge_unify_type(a, b))),
        (Type::Mutex(a), Type::Mutex(b)) => Type::Mutex(Box::new(merge_unify_type(a, b))),
        (Type::Option(a), Type::Option(b)) => Type::Option(Box::new(merge_unify_type(a, b))),
        (Type::Pool(a), Type::Pool(b)) => Type::Pool(Box::new(merge_unify_type(a, b))),
        (Type::Id(a), Type::Id(b)) => Type::Id(Box::new(merge_unify_type(a, b))),
        (Type::Table(a), Type::Table(b)) => Type::Table(Box::new(merge_unify_type(a, b))),
        (Type::Idx(a), Type::Idx(b)) => Type::Idx(Box::new(merge_unify_type(a, b))),
        (Type::Result(a1, e1), Type::Result(a2, e2)) => {
            Type::Result(Box::new(merge_unify_type(a1, a2)), Box::new(merge_unify_type(e1, e2)))
        }
        (Type::Tuple(a), Type::Tuple(b)) if a.len() == b.len() => {
            Type::Tuple(a.iter().zip(b).map(|(x, y)| merge_unify_type(x, y)).collect())
        }
        (Type::Generic(n1, a1), Type::Generic(n2, a2)) if n1 == n2 && a1.len() == a2.len() => {
            Type::Generic(n1.clone(), a1.iter().zip(a2).map(|(x, y)| merge_unify_type(x, y)).collect())
        }
        _ => existing.clone(),
    }
}

#[derive(Default)]
pub struct ConcreteFuncMap {
    inner: HashMap<String, Arc<FuncDef>>,
}

impl ConcreteFuncMap {
    pub fn new() -> Self {
        Self {
            inner: HashMap::new(),
        }
    }

    pub fn insert(&mut self, name: String, f: FuncDef) -> Option<Arc<FuncDef>> {
        self.inner.insert(name, Arc::new(f))
    }

    pub fn contains_key<Q>(&self, k: &Q) -> bool
    where
        String: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.inner.contains_key(k)
    }

    pub fn get<Q>(&self, k: &Q) -> Option<&FuncDef>
    where
        String: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.inner.get(k).map(Arc::as_ref)
    }

    pub fn get_arc<Q>(&self, k: &Q) -> Option<Arc<FuncDef>>
    where
        String: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.inner.get(k).cloned()
    }

    pub fn get_mut_arc(&mut self, k: &str) -> Option<&mut Arc<FuncDef>> {
        self.inner.get_mut(k)
    }

    pub fn remove(&mut self, k: &str) -> Option<Arc<FuncDef>> {
        self.inner.remove(k)
    }
}

pub struct ConcreteImplDef {
    pub trait_name: Option<String>,
    pub struct_name: String,
    pub methods: Vec<Arc<FuncDef>>,
    pub module: Option<String>,
    pub line: usize,
}

pub struct MonoCheckpoint {
    pub concrete_struct_order_len: usize,
    pub concrete_func_order_len: usize,
    pub concrete_impls_len: usize,
    pub pending_funcs_len: usize,
    pub pending_methods_len: usize,
    pub resolving_structs_len: usize,
    pub next_expr_id: usize,
    method_undo_len: usize,
}

pub struct MonoState {
    pub generic_structs: HashMap<String, Arc<StructDef>>,
    pub generic_impls: HashMap<String, Arc<Vec<ImplDef>>>,
    pub generic_impl_methods: HashMap<(String, String), Arc<FuncDef>>,
    pub generic_funcs: HashMap<String, Arc<FuncDef>>,
    pub concrete_structs: HashMap<String, Arc<StructDef>>,
    pub concrete_struct_order: Vec<String>,
    pub concrete_enums: HashMap<String, Arc<EnumDef>>,
    pub concrete_enum_order: Vec<String>,
    pub concrete_funcs: ConcreteFuncMap,
    pub concrete_func_order: Vec<String>,
    pub concrete_methods: HashMap<(String, String), (Arc<FuncDef>, String)>,
    pub concrete_impls: Vec<ConcreteImplDef>,
    resolving_structs: Vec<String>,
    method_undo: Vec<((String, String), Option<(Arc<FuncDef>, String)>)>,
    checkpoint_depth: usize,
    pub reverse_struct: HashMap<String, (String, Vec<Type>)>,
    pub func_instantiations: HashMap<String, (String, Vec<Type>)>,
    pub pending_funcs: VecDeque<String>,
    pub pending_methods: VecDeque<(String, String)>,
    pub checked_funcs: HashSet<String>,
    pub checked_methods: HashSet<(String, String)>,
    pub next_expr_id: usize,
}

impl MonoState {
    pub fn from_program(prog: &Program, expr_count: usize) -> Self {
        let mut generic_structs = HashMap::new();
        let mut concrete_structs = HashMap::new();
        let mut concrete_struct_order = Vec::new();
        for s in &prog.structs {
            if s.type_params.is_empty() {
                concrete_struct_order.push(s.name.clone());
                concrete_structs.insert(s.name.clone(), Arc::new(s.clone()));
            } else {
                generic_structs.insert(s.name.clone(), Arc::new(s.clone()));
            }
        }
        let mut concrete_enums = HashMap::new();
        let mut concrete_enum_order = Vec::new();
        for e in &prog.enums {
            if !concrete_enums.contains_key(&e.name) {
                concrete_enum_order.push(e.name.clone());
            }
            concrete_enums.insert(e.name.clone(), Arc::new(e.clone()));
        }
        let mut generic_impls_raw: HashMap<String, Vec<ImplDef>> = HashMap::new();
        let mut generic_impl_methods: HashMap<(String, String), Arc<FuncDef>> = HashMap::new();
        let mut concrete_impls = Vec::new();
        let mut concrete_methods = HashMap::new();
        for imp in &prog.impls {
            if imp.type_params.is_empty() && !generic_structs.contains_key(&imp.struct_name) {
                let mut methods = Vec::with_capacity(imp.methods.len());
                for m in &imp.methods {
                    let mangled = format!("{}__{}", imp.struct_name, m.name);
                    let arc = Arc::new(m.clone());
                    concrete_methods.insert(
                        (imp.struct_name.clone(), m.name.clone()),
                        (Arc::clone(&arc), mangled),
                    );
                    methods.push(arc);
                }
                concrete_impls.push(ConcreteImplDef {
                    trait_name: imp.trait_name.clone(),
                    struct_name: imp.struct_name.clone(),
                    methods,
                    module: imp.module.clone(),
                    line: imp.line,
                });
            } else {
                for m in &imp.methods {
                    generic_impl_methods
                        .entry((imp.struct_name.clone(), m.name.clone()))
                        .or_insert_with(|| Arc::new(m.clone()));
                }
                generic_impls_raw
                    .entry(imp.struct_name.clone())
                    .or_default()
                    .push(imp.clone());
            }
        }
        let generic_impls: HashMap<String, Arc<Vec<ImplDef>>> = generic_impls_raw
            .into_iter()
            .map(|(k, v)| (k, Arc::new(v)))
            .collect();
        let mut generic_funcs = HashMap::new();
        let mut concrete_funcs = ConcreteFuncMap::new();
        let mut concrete_func_order = Vec::new();
        for f in &prog.funcs {
            if f.type_params.is_empty() {
                if !concrete_funcs.contains_key(&f.name) {
                    concrete_func_order.push(f.name.clone());
                    concrete_funcs.insert(f.name.clone(), f.clone());
                }
            } else {
                generic_funcs
                    .entry(f.name.clone())
                    .or_insert_with(|| Arc::new(f.clone()));
            }
        }
        Self {
            generic_structs,
            generic_impls,
            generic_impl_methods,
            generic_funcs,
            concrete_structs,
            concrete_struct_order,
            concrete_enums,
            concrete_enum_order,
            concrete_funcs,
            concrete_func_order,
            concrete_methods,
            concrete_impls,
            resolving_structs: Vec::new(),
            method_undo: Vec::new(),
            checkpoint_depth: 0,
            reverse_struct: HashMap::new(),
            func_instantiations: HashMap::new(),
            pending_funcs: VecDeque::new(),
            pending_methods: VecDeque::new(),
            checked_funcs: HashSet::new(),
            checked_methods: HashSet::new(),
            next_expr_id: expr_count,
        }
    }

    pub fn checkpoint(&mut self) -> MonoCheckpoint {
        self.checkpoint_depth += 1;
        MonoCheckpoint {
            concrete_struct_order_len: self.concrete_struct_order.len(),
            concrete_func_order_len: self.concrete_func_order.len(),
            concrete_impls_len: self.concrete_impls.len(),
            pending_funcs_len: self.pending_funcs.len(),
            pending_methods_len: self.pending_methods.len(),
            resolving_structs_len: self.resolving_structs.len(),
            next_expr_id: self.next_expr_id,
            method_undo_len: self.method_undo.len(),
        }
    }

    pub fn rollback(&mut self, cp: MonoCheckpoint) {
        while self.concrete_struct_order.len() > cp.concrete_struct_order_len {
            if let Some(sname) = self.concrete_struct_order.pop() {
                self.concrete_structs.remove(&sname);
                self.reverse_struct.remove(&sname);
            }
        }
        while self.concrete_func_order.len() > cp.concrete_func_order_len {
            if let Some(fname) = self.concrete_func_order.pop() {
                self.concrete_funcs.remove(&fname);
                self.func_instantiations.remove(&fname);
            }
        }
        while self.method_undo.len() > cp.method_undo_len {
            if let Some((key, prev)) = self.method_undo.pop() {
                if let Some(v) = prev {
                    self.concrete_methods.insert(key, v);
                } else {
                    self.concrete_methods.remove(&key);
                }
            }
        }
        self.pending_methods.truncate(cp.pending_methods_len);
        self.pending_funcs.truncate(cp.pending_funcs_len);
        self.concrete_impls.truncate(cp.concrete_impls_len);
        self.resolving_structs.truncate(cp.resolving_structs_len);
        self.next_expr_id = cp.next_expr_id;
        self.checkpoint_depth -= 1;
    }

    pub fn unify_type(
        &self,
        pattern: &Type,
        concrete: &Type,
        tparams: &[String],
        bindings: &mut HashMap<String, Type>,
    ) {
        if *concrete == Type::Unknown {
            return;
        }
        match (pattern, concrete) {
            (Type::Struct(n), _) if tparams.iter().any(|p| p == n) => {
                match bindings.get_mut(n) {
                    Some(prev) if prev.matches(concrete) => {
                        *prev = merge_unify_type(prev, concrete);
                    }
                    None => {
                        bindings.insert(n.clone(), concrete.clone());
                    }
                    _ => {}
                }
            }
            (Type::Array(p, n), Type::Array(c, m)) if n == m => self.unify_type(p, c, tparams, bindings),
            (Type::List(p), Type::List(c))
            | (Type::Set(p), Type::Set(c))
            | (Type::Option(p), Type::Option(c))
            | (Type::Pool(p), Type::Pool(c))
            | (Type::Id(p), Type::Id(c))
            | (Type::Table(p), Type::Table(c))
            | (Type::Idx(p), Type::Idx(c))
            | (Type::Chan(p), Type::Chan(c))
            | (Type::Mutex(p), Type::Mutex(c)) => self.unify_type(p, c, tparams, bindings),
            (Type::Map(pk, pv), Type::Map(ck, cv)) => {
                self.unify_type(pk, ck, tparams, bindings);
                self.unify_type(pv, cv, tparams, bindings);
            }
            (Type::Result(po, pe), Type::Result(co, ce)) => {
                self.unify_type(po, co, tparams, bindings);
                self.unify_type(pe, ce, tparams, bindings);
            }
            (Type::Tuple(pe), Type::Tuple(ce)) if pe.len() == ce.len() => {
                for (p, c) in pe.iter().zip(ce) {
                    self.unify_type(p, c, tparams, bindings);
                }
            }
            (Type::Generic(pn, pargs), Type::Generic(cn, cargs)) if pn == cn && pargs.len() == cargs.len() => {
                for (p, c) in pargs.iter().zip(cargs) {
                    self.unify_type(p, c, tparams, bindings);
                }
            }
            (Type::Generic(pn, pargs), Type::Struct(cname)) => {
                if let Some((base, cargs)) = self.reverse_struct.get(cname) {
                    if base == pn && pargs.len() == cargs.len() {
                        for (p, c) in pargs.iter().zip(cargs) {
                            self.unify_type(p, c, tparams, bindings);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    pub fn resolve_type(&mut self, ty: &Type, expr_types: &mut Vec<Type>) -> Result<Type, String> {
        match ty {
            Type::Struct(name) if !self.concrete_structs.contains_key(name)
                && !self.reverse_struct.contains_key(name) => Err(format!("unknown struct `{name}`")),
            Type::List(a) => Ok(Type::List(Box::new(self.resolve_type(a, expr_types)?))),
            Type::Array(a, n) => Ok(Type::Array(Box::new(self.resolve_type(a, expr_types)?), *n)),
            Type::Map(k, v) => Ok(Type::Map(
                Box::new(self.resolve_type(k, expr_types)?),
                Box::new(self.resolve_type(v, expr_types)?),
            )),
            Type::Set(a) => Ok(Type::Set(Box::new(self.resolve_type(a, expr_types)?))),
            Type::Chan(a) => Ok(Type::Chan(Box::new(self.resolve_type(a, expr_types)?))),
            Type::Mutex(a) => Ok(Type::Mutex(Box::new(self.resolve_type(a, expr_types)?))),
            Type::Result(o, e) => Ok(Type::Result(
                Box::new(self.resolve_type(o, expr_types)?),
                Box::new(self.resolve_type(e, expr_types)?),
            )),
            Type::Option(a) => Ok(Type::Option(Box::new(self.resolve_type(a, expr_types)?))),
            Type::Pool(a) => Ok(Type::Pool(Box::new(self.resolve_type(a, expr_types)?))),
            Type::Id(a) => Ok(Type::Id(Box::new(self.resolve_type(a, expr_types)?))),
            Type::Table(a) => Ok(Type::Table(Box::new(self.resolve_type(a, expr_types)?))),
            Type::Idx(a) => Ok(Type::Idx(Box::new(self.resolve_type(a, expr_types)?))),
            Type::Tuple(elems) => {
                let mut resolved = Vec::with_capacity(elems.len());
                for e in elems {
                    resolved.push(self.resolve_type(e, expr_types)?);
                }
                Ok(Type::Tuple(resolved))
            }
            Type::Generic(name, args) => {
                let mut resolved_args = Vec::with_capacity(args.len());
                for a in args {
                    resolved_args.push(self.resolve_type(a, expr_types)?);
                }
                if resolved_args.iter().any(type_has_unknown) {
                    return Ok(Type::Generic(name.clone(), resolved_args));
                }
                let mangled = self.instantiate_struct(name, &resolved_args, expr_types)?;
                Ok(Type::Struct(mangled))
            }
            _ => Ok(ty.clone()),
        }
    }

    pub fn instantiate_struct(
        &mut self,
        name: &str,
        args: &[Type],
        expr_types: &mut Vec<Type>,
    ) -> Result<String, String> {
        let Some(template) = self.generic_structs.get(name).cloned() else {
            return Err(format!("unknown generic struct `{name}`"));
        };
        if template.type_params.len() != args.len() {
            return Err(format!(
                "generic struct `{name}` expects {} type argument(s), got {}",
                template.type_params.len(),
                args.len()
            ));
        }
        let mangled = mangle_name(name, args);
        if let Some(prev) = self.reverse_struct.get(&mangled) {
            if prev.0 == name && prev.1 == args {
                return Ok(mangled);
            }
            return Err(format!(
                "instantiation `{mangled}` of generic struct `{name}` collides with `{}`",
                prev.0
            ));
        }
        if self.concrete_structs.contains_key(&mangled) {
            return Err(format!(
                "instantiation of generic struct `{name}` collides with user-defined struct `{mangled}`"
            ));
        }
        if self.resolving_structs.iter().filter(|s| *s == name).count() >= 16 {
            return Err(format!("recursive instantiation of `{name}` keeps changing its type arguments"));
        }
        let mut map = HashMap::new();
        for (p, a) in template.type_params.iter().zip(args) {
            map.insert(p.clone(), a.clone());
        }
        self.reverse_struct.insert(mangled.clone(), (name.to_string(), args.to_vec()));
        self.resolving_structs.push(name.to_string());
        let fields = template.fields.iter().map(|fd| {
            let ty = self.resolve_type(&subst_type(&fd.ty, &map), expr_types)?;
            let json = fd.json.as_ref().map(|ja| {
                let default = ja.default.as_ref().map(|e| {
                    let mut sub = subst_expr(e, &map);
                    AssignExprIds(&mut self.next_expr_id).expr(&mut sub);
                    sub
                });
                FieldJsonAttr { rename: ja.rename.clone(), default, line: ja.line }
            });
            Ok(FieldDef { name: fd.name.clone(), ty, json, line: fd.line })
        }).collect::<Result<Vec<_>, String>>();
        self.resolving_structs.pop();
        let fields = fields.inspect_err(|_| {
            self.reverse_struct.remove(&mangled);
        })?;
        let mut invariants: Vec<Expr> = template.invariants.iter().map(|inv| subst_expr(inv, &map)).collect();
        for inv in &mut invariants {
            AssignExprIds(&mut self.next_expr_id).expr(inv);
        }
        let concrete_sd = StructDef {
            source_file: template.source_file.clone(),
            name: mangled.clone(),
            type_params: Vec::new(),
            linear: template.linear,
            value: template.value,
            opaque: template.opaque,
            fields,
            invariants,
            module: template.module.clone(),
            line: template.line,
        };
        self.concrete_struct_order.push(mangled.clone());
        self.concrete_structs
            .insert(mangled.clone(), Arc::new(concrete_sd));

        if let Some(impl_list) = self.generic_impls.get(name).cloned() {
            for imp in impl_list.iter() {
                let mut imap = HashMap::new();
                for (p, a) in imp.type_params.iter().zip(args) {
                    imap.insert(p.clone(), a.clone());
                }
                let mut new_methods = Vec::with_capacity(imp.methods.len());
                for m in &imp.methods {
                    let mut cm = subst_func(m, m.name.clone(), &imap);
                    for p in &mut cm.params {
                        p.ty = self.resolve_type(&p.ty, expr_types)?;
                    }
                    cm.ret = self.resolve_type(&cm.ret, expr_types)?;
                    assign_func_expr_ids(&mut cm, &mut self.next_expr_id);
                    if expr_types.len() < self.next_expr_id {
                        expr_types.resize(self.next_expr_id, Type::Unknown);
                    }
                    let mangled_fn = format!("{mangled}__{}", cm.name);
                    let cm_name = cm.name.clone();
                    let cm_arc = Arc::new(cm);
                    let mkey = (mangled.clone(), cm_name.clone());
                    let prev_method = self.concrete_methods.insert(
                        mkey.clone(),
                        (Arc::clone(&cm_arc), mangled_fn),
                    );
                    if self.checkpoint_depth > 0 {
                        self.method_undo.push((mkey, prev_method));
                    }
                    self.pending_methods.push_back((mangled.clone(), cm_name));
                    new_methods.push(cm_arc);
                }
                self.concrete_impls.push(ConcreteImplDef {
                    trait_name: imp.trait_name.clone(),
                    struct_name: mangled.clone(),
                    methods: new_methods,
                    module: imp.module.clone(),
                    line: imp.line,
                });
            }
        }
        Ok(mangled)
    }

    pub fn instantiate_func(
        &mut self,
        name: &str,
        args: &[Type],
        expr_types: &mut Vec<Type>,
    ) -> Result<String, String> {
        let Some(template) = self.generic_funcs.get(name).cloned() else {
            return Err(format!("unknown generic function `{name}`"));
        };
        if template.type_params.len() != args.len() {
            return Err(format!(
                "generic function `{name}` expects {} type argument(s), got {}",
                template.type_params.len(),
                args.len()
            ));
        }
        let mangled = mangle_name(name, args);
        if self.concrete_funcs.contains_key(&mangled) {
            if self.func_instantiations.get(&mangled).is_some_and(|(n, a)| n == name && a == args) {
                return Ok(mangled);
            }
            return Err(format!(
                "instantiation of generic function `{name}` collides with existing function `{mangled}`"
            ));
        }
        let mut map = HashMap::new();
        for (p, a) in template.type_params.iter().zip(args) {
            map.insert(p.clone(), a.clone());
        }
        let mut cf = subst_func(&template, mangled.clone(), &map);
        for p in &mut cf.params {
            p.ty = self.resolve_type(&p.ty, expr_types)?;
        }
        cf.ret = self.resolve_type(&cf.ret, expr_types)?;
        assign_func_expr_ids(&mut cf, &mut self.next_expr_id);
        if expr_types.len() < self.next_expr_id {
            expr_types.resize(self.next_expr_id, Type::Unknown);
        }
        self.concrete_func_order.push(mangled.clone());
        self.concrete_funcs.insert(mangled.clone(), cf);
        self.pending_funcs.push_back(mangled.clone());
        self.func_instantiations
            .insert(mangled.clone(), (name.to_string(), args.to_vec()));
        Ok(mangled)
    }

    pub fn resolve_existing_concrete_sigs(&mut self, expr_types: &mut Vec<Type>) {
        let s_names: Vec<String> = self.concrete_struct_order.clone();
        for name in s_names {
            let field_tys: Vec<Type> = match self.concrete_structs.get(&name) {
                Some(sd) => sd.fields.iter().map(|f| f.ty.clone()).collect(),
                None => continue,
            };
            let mut updates: Vec<Option<Type>> = Vec::with_capacity(field_tys.len());
            let mut changed = false;
            for ty in &field_tys {
                match self.resolve_type(ty, expr_types) {
                    Ok(t) if t != *ty => {
                        changed = true;
                        updates.push(Some(t));
                    }
                    _ => updates.push(None),
                }
            }
            if changed {
                if let Some(arc) = self.concrete_structs.get_mut(&name) {
                    let sd = Arc::make_mut(arc);
                    for (f, upd) in sd.fields.iter_mut().zip(updates) {
                        if let Some(t) = upd {
                            f.ty = t;
                        }
                    }
                }
            }
        }
        let e_names: Vec<String> = self.concrete_enum_order.clone();
        for name in e_names {
            let variant_tys: Vec<Vec<Type>> = match self.concrete_enums.get(&name) {
                Some(ed) => ed.variants.iter().map(|v| v.fields.clone()).collect(),
                None => continue,
            };
            let mut updates: Vec<Vec<Option<Type>>> = Vec::with_capacity(variant_tys.len());
            let mut changed = false;
            for vfields in &variant_tys {
                let mut vu = Vec::with_capacity(vfields.len());
                for ft in vfields {
                    match self.resolve_type(ft, expr_types) {
                        Ok(t) if t != *ft => {
                            changed = true;
                            vu.push(Some(t));
                        }
                        _ => vu.push(None),
                    }
                }
                updates.push(vu);
            }
            if changed {
                if let Some(arc) = self.concrete_enums.get_mut(&name) {
                    let ed = Arc::make_mut(arc);
                    for (v, vu) in ed.variants.iter_mut().zip(updates) {
                        for (ft, upd) in v.fields.iter_mut().zip(vu) {
                            if let Some(t) = upd {
                                *ft = t;
                            }
                        }
                    }
                }
            }
        }
        let f_names: Vec<String> = self.concrete_func_order.clone();
        for name in f_names {
            let (param_tys, ret_ty): (Vec<Type>, Type) = match self.concrete_funcs.get(&name) {
                Some(fd) => (fd.params.iter().map(|p| p.ty.clone()).collect(), fd.ret.clone()),
                None => continue,
            };
            let mut p_updates: Vec<Option<Type>> = Vec::with_capacity(param_tys.len());
            let mut changed = false;
            for ty in &param_tys {
                match self.resolve_type(ty, expr_types) {
                    Ok(t) if t != *ty => {
                        changed = true;
                        p_updates.push(Some(t));
                    }
                    _ => p_updates.push(None),
                }
            }
            let r_update = match self.resolve_type(&ret_ty, expr_types) {
                Ok(t) if t != ret_ty => {
                    changed = true;
                    Some(t)
                }
                _ => None,
            };
            if changed {
                if let Some(arc) = self.concrete_funcs.get_mut_arc(&name) {
                    let fd = Arc::make_mut(arc);
                    for (p, upd) in fd.params.iter_mut().zip(p_updates) {
                        if let Some(t) = upd {
                            p.ty = t;
                        }
                    }
                    if let Some(t) = r_update {
                        fd.ret = t;
                    }
                }
            }
        }
        let impls = std::mem::take(&mut self.concrete_impls);
        let mut updated_impls = Vec::with_capacity(impls.len());
        for mut imp in impls {
            for m_arc in &mut imp.methods {
                let param_tys: Vec<Type> = m_arc.params.iter().map(|p| p.ty.clone()).collect();
                let ret_ty = m_arc.ret.clone();
                let mut p_updates: Vec<Option<Type>> = Vec::with_capacity(param_tys.len());
                let mut changed = false;
                for ty in &param_tys {
                    match self.resolve_type(ty, expr_types) {
                        Ok(t) if t != *ty => {
                            changed = true;
                            p_updates.push(Some(t));
                        }
                        _ => p_updates.push(None),
                    }
                }
                let r_update = match self.resolve_type(&ret_ty, expr_types) {
                    Ok(t) if t != ret_ty => {
                        changed = true;
                        Some(t)
                    }
                    _ => None,
                };
                if changed {
                    let key = (imp.struct_name.clone(), m_arc.name.clone());
                    self.concrete_methods.remove(&key);
                    let m = Arc::make_mut(m_arc);
                    for (p, upd) in m.params.iter_mut().zip(p_updates) {
                        if let Some(t) = upd {
                            p.ty = t;
                        }
                    }
                    if let Some(t) = r_update {
                        m.ret = t;
                    }
                    let mangled = format!("{}__{}", imp.struct_name, m_arc.name);
                    self.concrete_methods
                        .insert(key, (Arc::clone(m_arc), mangled));
                }
            }
            updated_impls.push(imp);
        }
        updated_impls.extend(self.concrete_impls.drain(..));
        self.concrete_impls = updated_impls;
    }

    pub fn build_concrete_program(
        &self,
        orig: &Program,
        struct_targets: &HashMap<usize, String>,
        call_targets: &HashMap<usize, String>,
    ) -> Program {
        let structs: Vec<StructDef> = self
            .concrete_struct_order
            .iter()
            .filter_map(|n| self.concrete_structs.get(n))
            .map(|s| StructDef {
                source_file: s.source_file.clone(),
                name: s.name.clone(),
                type_params: Vec::new(),
                linear: s.linear,
                value: s.value,
                opaque: s.opaque,
                fields: s.fields.clone(),
                invariants: s
                    .invariants
                    .iter()
                    .map(|inv| rewrite_expr_concrete(inv, struct_targets, call_targets))
                    .collect(),
                module: s.module.clone(),
                line: s.line,
            })
            .collect();
        let enums: Vec<EnumDef> = orig
            .enums
            .iter()
            .filter_map(|e| self.concrete_enums.get(&e.name).map(|ed| (**ed).clone()))
            .collect();
        let impls: Vec<ImplDef> = self
            .concrete_impls
            .iter()
            .map(|imp| ImplDef {
                trait_name: imp.trait_name.clone(),
                struct_name: imp.struct_name.clone(),
                type_params: Vec::new(),
                methods: imp
                    .methods
                    .iter()
                    .map(|m| rewrite_func_concrete(m, struct_targets, call_targets))
                    .collect(),
                module: imp.module.clone(),
                line: imp.line,
            })
            .collect();
        let funcs: Vec<FuncDef> = self
            .concrete_func_order
            .iter()
            .filter_map(|n| self.concrete_funcs.get(n))
            .map(|f| rewrite_func_concrete(f, struct_targets, call_targets))
            .collect();
        let tests: Vec<TestDef> = orig
            .tests
            .iter()
            .map(|t| TestDef {
                name: t.name.clone(),
                providers: t.providers.clone(),
                body: rewrite_stmts_concrete(&t.body, struct_targets, call_targets),
                module: t.module.clone(),
                source_file: t.source_file.clone(),
                line: t.line,
            })
            .collect();
        let fuzzes: Vec<FuzzDef> = orig
            .fuzzes
            .iter()
            .map(|fz| FuzzDef {
                name: fz.name.clone(),
                params: fz.params.clone(),
                body: rewrite_stmts_concrete(&fz.body, struct_targets, call_targets),
                module: fz.module.clone(),
                source_file: fz.source_file.clone(),
                line: fz.line,
            })
            .collect();
        Program {
            imports: orig.imports.clone(),
            items: Vec::new(),
            structs,
            enums,
            traits: orig.traits.clone(),
            impls,
            funcs,
            tests,
            fuzzes,
        }
    }
}

fn rewrite_type_concrete(ty: &Type) -> Type {
    match ty {
        Type::List(a) => Type::List(Box::new(rewrite_type_concrete(a))),
        Type::Array(a, n) => Type::Array(Box::new(rewrite_type_concrete(a)), *n),
        Type::Map(k, v) => Type::Map(Box::new(rewrite_type_concrete(k)), Box::new(rewrite_type_concrete(v))),
        Type::Set(a) => Type::Set(Box::new(rewrite_type_concrete(a))),
        Type::Chan(a) => Type::Chan(Box::new(rewrite_type_concrete(a))),
        Type::Mutex(a) => Type::Mutex(Box::new(rewrite_type_concrete(a))),
        Type::Result(o, e) => {
            Type::Result(Box::new(rewrite_type_concrete(o)), Box::new(rewrite_type_concrete(e)))
        }
        Type::Option(a) => Type::Option(Box::new(rewrite_type_concrete(a))),
        Type::Pool(a) => Type::Pool(Box::new(rewrite_type_concrete(a))),
        Type::Id(a) => Type::Id(Box::new(rewrite_type_concrete(a))),
        Type::Table(a) => Type::Table(Box::new(rewrite_type_concrete(a))),
        Type::Idx(a) => Type::Idx(Box::new(rewrite_type_concrete(a))),
        Type::Tuple(elems) => Type::Tuple(elems.iter().map(rewrite_type_concrete).collect()),
        Type::Generic(name, args) => {
            let rargs: Vec<Type> = args.iter().map(rewrite_type_concrete).collect();
            Type::Struct(mangle_name(name, &rargs))
        }
        _ => ty.clone(),
    }
}

fn rewrite_expr_concrete(
    expr: &Expr,
    struct_targets: &HashMap<usize, String>,
    call_targets: &HashMap<usize, String>,
) -> Expr {
    let kind = match &expr.kind {
        ExprKind::Int(n) => ExprKind::Int(*n),
        ExprKind::Float(x) => ExprKind::Float(*x),
        ExprKind::Bool(b) => ExprKind::Bool(*b),
        ExprKind::Str(s) => ExprKind::Str(s.clone()),
        ExprKind::RawStr(s, h) => ExprKind::RawStr(s.clone(), *h),
        ExprKind::Var(v) => {
            let final_name = call_targets.get(&expr.id).cloned().unwrap_or_else(|| v.clone());
            ExprKind::Var(final_name)
        }
        ExprKind::Interp(parts) => ExprKind::Interp(
            parts
                .iter()
                .map(|p| match p {
                    InterpPart::Text(t) => InterpPart::Text(t.clone()),
                    InterpPart::Expr(e) => InterpPart::Expr(rewrite_expr_concrete(e, struct_targets, call_targets)),
                })
                .collect(),
        ),
        ExprKind::Field(b, f) => {
            ExprKind::Field(Box::new(rewrite_expr_concrete(b, struct_targets, call_targets)), f.clone())
        }
        ExprKind::Index(a, b) => ExprKind::Index(
            Box::new(rewrite_expr_concrete(a, struct_targets, call_targets)),
            Box::new(rewrite_expr_concrete(b, struct_targets, call_targets)),
        ),
        ExprKind::Slice(base, start, end) => ExprKind::Slice(
            Box::new(rewrite_expr_concrete(base, struct_targets, call_targets)),
            start.as_ref().map(|s| Box::new(rewrite_expr_concrete(s, struct_targets, call_targets))),
            end.as_ref().map(|e| Box::new(rewrite_expr_concrete(e, struct_targets, call_targets))),
        ),
        ExprKind::MethodCall(b, m, args) => ExprKind::MethodCall(
            Box::new(rewrite_expr_concrete(b, struct_targets, call_targets)),
            m.clone(),
            args.iter()
                .map(|a| CallArg {
                    is_move: a.is_move,
                    is_mut: a.is_mut,
                    expr: rewrite_expr_concrete(&a.expr, struct_targets, call_targets),
                })
                .collect(),
        ),
        ExprKind::ListLit(items, count) => ExprKind::ListLit(
            items.iter().map(|i| rewrite_expr_concrete(i, struct_targets, call_targets)).collect(), *count,
        ),
        ExprKind::TupleLit(items) => ExprKind::TupleLit(
            items.iter().map(|i| rewrite_expr_concrete(i, struct_targets, call_targets)).collect(),
        ),
        ExprKind::MapLit(entries) => ExprKind::MapLit(
            entries
                .iter()
                .map(|(k, v)| {
                    (
                        rewrite_expr_concrete(k, struct_targets, call_targets),
                        rewrite_expr_concrete(v, struct_targets, call_targets),
                    )
                })
                .collect(),
        ),
        ExprKind::Lambda(ps, body) => {
            ExprKind::Lambda(ps.clone(), Box::new(rewrite_expr_concrete(body, struct_targets, call_targets)))
        }
        ExprKind::Binary(op, l, r) => ExprKind::Binary(
            *op,
            Box::new(rewrite_expr_concrete(l, struct_targets, call_targets)),
            Box::new(rewrite_expr_concrete(r, struct_targets, call_targets)),
        ),
        ExprKind::Unary(op, inner) => {
            ExprKind::Unary(*op, Box::new(rewrite_expr_concrete(inner, struct_targets, call_targets)))
        }
        ExprKind::StructLit(name, _targs, fields) => {
            let final_name = struct_targets.get(&expr.id).cloned().unwrap_or_else(|| name.clone());
            ExprKind::StructLit(
                final_name,
                Vec::new(),
                fields
                    .iter()
                    .map(|(k, v)| (k.clone(), rewrite_expr_concrete(v, struct_targets, call_targets)))
                    .collect(),
            )
        }
        ExprKind::Call(name, _targs, args) => {
            let final_name = call_targets.get(&expr.id).cloned().unwrap_or_else(|| name.clone());
            ExprKind::Call(
                final_name,
                Vec::new(),
                args.iter()
                    .map(|a| CallArg {
                        is_move: a.is_move,
                        is_mut: a.is_mut,
                        expr: rewrite_expr_concrete(&a.expr, struct_targets, call_targets),
                    })
                    .collect(),
            )
        }
        ExprKind::TypeRef(name, targs) => {
            let rargs: Vec<Type> = targs.iter().map(rewrite_type_concrete).collect();
            ExprKind::TypeRef(name.clone(), rargs)
        }
        ExprKind::Try(inner) => ExprKind::Try(Box::new(rewrite_expr_concrete(inner, struct_targets, call_targets))),
        ExprKind::Old(inner) => ExprKind::Old(Box::new(rewrite_expr_concrete(inner, struct_targets, call_targets))),
        ExprKind::Quantifier { is_forall, var, start, end, inclusive, body } => ExprKind::Quantifier {
            is_forall: *is_forall,
            var: var.clone(),
            start: Box::new(rewrite_expr_concrete(start, struct_targets, call_targets)),
            end: Box::new(rewrite_expr_concrete(end, struct_targets, call_targets)),
            inclusive: *inclusive,
            body: Box::new(rewrite_expr_concrete(body, struct_targets, call_targets)),
        },
        ExprKind::If(c, t, e) => ExprKind::If(
            Box::new(rewrite_expr_concrete(c, struct_targets, call_targets)),
            Box::new(rewrite_expr_concrete(t, struct_targets, call_targets)),
            e.as_ref().map(|el| Box::new(rewrite_expr_concrete(el, struct_targets, call_targets))),
        ),
        ExprKind::Match(scrut, arms) => ExprKind::Match(
            Box::new(rewrite_expr_concrete(scrut, struct_targets, call_targets)),
            arms.iter()
                .map(|a| MatchExprArm {
                    pattern: a.pattern.clone(),
                    stmts: rewrite_stmts_concrete(&a.stmts, struct_targets, call_targets),
                    value: a.value.as_ref().map(|v| Box::new(rewrite_expr_concrete(v, struct_targets, call_targets))),
                    line: a.line,
                })
                .collect(),
        ),
        ExprKind::Lock { mutex, binding, is_mut, stmts, value } => ExprKind::Lock {
            mutex: Box::new(rewrite_expr_concrete(mutex, struct_targets, call_targets)),
            binding: binding.clone(),
            is_mut: *is_mut,
            stmts: rewrite_stmts_concrete(stmts, struct_targets, call_targets),
            value: value.as_ref().map(|v| Box::new(rewrite_expr_concrete(v, struct_targets, call_targets))),
        },
        ExprKind::Pipe(l, r) => {
            let rl = rewrite_expr_concrete(l, struct_targets, call_targets);
            let mut rr = rewrite_expr_concrete(r, struct_targets, call_targets);
            if let Some(target) = call_targets.get(&expr.id) {
                match &mut rr.kind {
                    ExprKind::Call(name, targs, _) => {
                        *name = target.clone();
                        targs.clear();
                    }
                    ExprKind::Var(name) => {
                        *name = target.clone();
                    }
                    _ => {}
                }
            }
            ExprKind::Pipe(Box::new(rl), Box::new(rr))
        }
    };
    Expr { id: expr.id, kind, line: expr.line }
}

fn rewrite_stmts_concrete(
    stmts: &[Stmt],
    struct_targets: &HashMap<usize, String>,
    call_targets: &HashMap<usize, String>,
) -> Vec<Stmt> {
    stmts
        .iter()
        .map(|s| {
            let kind = match &s.kind {
                StmtKind::Let(n, m, ty, e) | StmtKind::ScopedLet(n, m, ty, e) => {
                    let make = if matches!(s.kind, StmtKind::ScopedLet(..)) { StmtKind::ScopedLet } else { StmtKind::Let };
                    make(n.clone(), *m, ty.as_ref().map(rewrite_type_concrete), rewrite_expr_concrete(e, struct_targets, call_targets))
                }
                StmtKind::Handle(name, value, body) => StmtKind::Handle(
                    name.clone(),
                    rewrite_expr_concrete(value, struct_targets, call_targets),
                    rewrite_stmts_concrete(body, struct_targets, call_targets),
                ),
                StmtKind::Block(body) => StmtKind::Block(rewrite_stmts_concrete(body, struct_targets, call_targets)),
                StmtKind::LetTuple(binds, ty, e) => StmtKind::LetTuple(
                    binds.clone(),
                    ty.as_ref().map(rewrite_type_concrete),
                    rewrite_expr_concrete(e, struct_targets, call_targets),
                ),
                StmtKind::Assign(n, e) => {
                    StmtKind::Assign(n.clone(), rewrite_expr_concrete(e, struct_targets, call_targets))
                }
                StmtKind::FieldAssign(b, f, v) => StmtKind::FieldAssign(
                    rewrite_expr_concrete(b, struct_targets, call_targets),
                    f.clone(),
                    rewrite_expr_concrete(v, struct_targets, call_targets),
                ),
                StmtKind::IndexAssign(b, i, v) => StmtKind::IndexAssign(
                    rewrite_expr_concrete(b, struct_targets, call_targets),
                    rewrite_expr_concrete(i, struct_targets, call_targets),
                    rewrite_expr_concrete(v, struct_targets, call_targets),
                ),
                StmtKind::CompoundAssign(target, op, v) => {
                    let target = match target {
                        CompoundTarget::Var(n) => CompoundTarget::Var(n.clone()),
                        CompoundTarget::Field(b, f) => CompoundTarget::Field(
                            rewrite_expr_concrete(b, struct_targets, call_targets),
                            f.clone(),
                        ),
                        CompoundTarget::Index(b, i) => CompoundTarget::Index(
                            rewrite_expr_concrete(b, struct_targets, call_targets),
                            rewrite_expr_concrete(i, struct_targets, call_targets),
                        ),
                    };
                    StmtKind::CompoundAssign(
                        target,
                        *op,
                        rewrite_expr_concrete(v, struct_targets, call_targets),
                    )
                }
                StmtKind::If(c, t, e) => StmtKind::If(
                    rewrite_expr_concrete(c, struct_targets, call_targets),
                    rewrite_stmts_concrete(t, struct_targets, call_targets),
                    rewrite_stmts_concrete(e, struct_targets, call_targets),
                ),
                StmtKind::While(c, invs, b) => StmtKind::While(
                    rewrite_expr_concrete(c, struct_targets, call_targets),
                    invs.iter().map(|i| rewrite_expr_concrete(i, struct_targets, call_targets)).collect(),
                    rewrite_stmts_concrete(b, struct_targets, call_targets),
                ),
                StmtKind::WhileLet { pat, expr, body } => StmtKind::WhileLet {
                    pat: pat.clone(),
                    expr: rewrite_expr_concrete(expr, struct_targets, call_targets),
                    body: rewrite_stmts_concrete(body, struct_targets, call_targets),
                },
                StmtKind::For(v, it, invs, b) => StmtKind::For(
                    v.clone(),
                    rewrite_expr_concrete(it, struct_targets, call_targets),
                    invs.iter().map(|i| rewrite_expr_concrete(i, struct_targets, call_targets)).collect(),
                    rewrite_stmts_concrete(b, struct_targets, call_targets),
                ),
                StmtKind::ForRange(v, start, end, inc, invs, b) => StmtKind::ForRange(
                    v.clone(),
                    rewrite_expr_concrete(start, struct_targets, call_targets),
                    rewrite_expr_concrete(end, struct_targets, call_targets),
                    *inc,
                    invs.iter().map(|i| rewrite_expr_concrete(i, struct_targets, call_targets)).collect(),
                    rewrite_stmts_concrete(b, struct_targets, call_targets),
                ),
                StmtKind::Break => StmtKind::Break,
                StmtKind::Continue => StmtKind::Continue,
                StmtKind::Match(scrut, arms) => StmtKind::Match(
                    rewrite_expr_concrete(scrut, struct_targets, call_targets),
                    arms.iter()
                        .map(|a| MatchArm {
                            pattern: a.pattern.clone(),
                            body: rewrite_stmts_concrete(&a.body, struct_targets, call_targets),
                            line: a.line,
                        })
                        .collect(),
                ),
                StmtKind::Arena(b) => StmtKind::Arena(rewrite_stmts_concrete(b, struct_targets, call_targets)),
                StmtKind::Scope(b) => StmtKind::Scope(rewrite_stmts_concrete(b, struct_targets, call_targets)),
                StmtKind::Lock { mutex, binding, is_mut, body } => StmtKind::Lock {
                    mutex: rewrite_expr_concrete(mutex, struct_targets, call_targets),
                    binding: binding.clone(),
                    is_mut: *is_mut,
                    body: rewrite_stmts_concrete(body, struct_targets, call_targets),
                },
                StmtKind::Defer(b) => StmtKind::Defer(rewrite_stmts_concrete(b, struct_targets, call_targets)),
                StmtKind::Spawn(fname, args) => StmtKind::Spawn(
                    fname.clone(),
                    args.iter()
                        .map(|a| CallArg {
                            is_move: a.is_move,
                            is_mut: a.is_mut,
                            expr: rewrite_expr_concrete(&a.expr, struct_targets, call_targets),
                        })
                        .collect(),
                ),
                StmtKind::Assert(e) => {
                    StmtKind::Assert(rewrite_expr_concrete(e, struct_targets, call_targets))
                }
                StmtKind::Return(opt) => StmtKind::Return(
                    opt.as_ref().map(|e| rewrite_expr_concrete(e, struct_targets, call_targets)),
                ),
                StmtKind::Expr(e) => {
                    StmtKind::Expr(rewrite_expr_concrete(e, struct_targets, call_targets))
                }
            };
            Stmt { kind, line: s.line }
        })
        .collect()
}

fn rewrite_func_concrete(
    f: &FuncDef,
    struct_targets: &HashMap<usize, String>,
    call_targets: &HashMap<usize, String>,
) -> FuncDef {
    FuncDef {
        drop_target: f.drop_target.clone(),
        name: f.name.clone(),
        is_priv: f.is_priv,
        extern_c: f.extern_c.clone(),
        type_params: Vec::new(),
        type_bounds: Vec::new(),
        params: f
            .params
            .iter()
            .map(|p| Param { access: p.access,
                name: p.name.clone(),
                is_move: p.is_move,
                is_mut: p.is_mut,
                ty: rewrite_type_concrete(&p.ty),
            })
            .collect(),
        ret: rewrite_type_concrete(&f.ret),
        needs: f.needs.clone(),
        requires: f.requires.iter().map(|e| rewrite_expr_concrete(e, struct_targets, call_targets)).collect(),
        ensures: f.ensures.iter().map(|e| rewrite_expr_concrete(e, struct_targets, call_targets)).collect(),
        body: rewrite_stmts_concrete(&f.body, struct_targets, call_targets),
        module: f.module.clone(),
        source_file: f.source_file.clone(),
        line: f.line,
    }
}
