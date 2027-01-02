use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::rc::Rc;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;

use crate::ast::*;
use crate::check::TypeInfo;
use crate::mir::{ProofFacts, ProofOp, ProofSite};

#[derive(Clone, Copy, PartialEq, Eq)]
enum WatchSort {
    Int,
    Bool,
}

#[derive(Clone)]
struct WatchTarget {
    label: String,
    expr: String,
    sort: WatchSort,
}

fn collect_val_watches(label: &str, val: &SymVal, out: &mut Vec<WatchTarget>) {
    match val {
        SymVal::Int(e, _) => out.push(WatchTarget {
            label: label.to_string(),
            expr: e.clone(),
            sort: WatchSort::Int,
        }),
        SymVal::Bool(e) => out.push(WatchTarget {
            label: label.to_string(),
            expr: e.clone(),
            sort: WatchSort::Bool,
        }),
        SymVal::Array { len, .. } => out.push(WatchTarget {
            label: format!("{label}.len()"),
            expr: len.clone(),
            sort: WatchSort::Int,
        }),
        SymVal::FixedArray { len, .. } => out.push(WatchTarget {
            label: format!("{label}.len()"),
            expr: len.to_string(),
            sort: WatchSort::Int,
        }),
        SymVal::Str { len, .. } => out.push(WatchTarget {
            label: format!("{label}.len()"),
            expr: len.clone(),
            sort: WatchSort::Int,
        }),
        SymVal::Struct(_, fields) => {
            let mut keys: Vec<&String> = fields.keys().collect();
            keys.sort();
            for k in keys {
                if let Some(fv) = fields.get(k) {
                    collect_val_watches(&format!("{label}.{k}"), fv, out);
                }
            }
        }
        SymVal::Tuple(elems) => {
            for (i, ev) in elems.iter().enumerate() {
                collect_val_watches(&format!("{label}.{i}"), ev, out);
            }
        }
        SymVal::Enum { .. } | SymVal::Opaque(_) => {}
    }
}

fn collect_env_watches(env: &SymEnv) -> Vec<WatchTarget> {
    let mut order: Vec<String> = Vec::new();
    let mut latest: HashMap<String, &SymVal> = HashMap::new();
    for frame in &env.frames {
        let mut keys: Vec<&String> = frame.keys().collect();
        keys.sort();
        for k in keys {
            if k == "_" || k == "result" || k.starts_with('$') || k.starts_with('\0') {
                continue;
            }
            if !latest.contains_key(k) {
                order.push(k.clone());
            }
            if let Some(v) = frame.get(k) {
                latest.insert(k.clone(), v);
            }
        }
    }
    let mut out = Vec::new();
    for name in order {
        if let Some(v) = latest.get(&name) {
            collect_val_watches(&name, v, &mut out);
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum IntKind {
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
}

impl IntKind {
    fn from_type(ty: &Type) -> Option<Self> {
        match ty {
            Type::I8 => Some(IntKind::I8),
            Type::I16 => Some(IntKind::I16),
            Type::I32 => Some(IntKind::I32),
            Type::I64 => Some(IntKind::I64),
            Type::U8 => Some(IntKind::U8),
            Type::U16 => Some(IntKind::U16),
            Type::U32 => Some(IntKind::U32),
            Type::U64 => Some(IntKind::U64),
            _ => None,
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        match name {
            "i8" => Some(IntKind::I8),
            "i16" => Some(IntKind::I16),
            "i32" => Some(IntKind::I32),
            "i64" => Some(IntKind::I64),
            "u8" => Some(IntKind::U8),
            "u16" => Some(IntKind::U16),
            "u32" => Some(IntKind::U32),
            "u64" => Some(IntKind::U64),
            _ => None,
        }
    }

    fn bounds(self) -> (i128, i128) {
        match self {
            IntKind::I8 => (i8::MIN as i128, i8::MAX as i128),
            IntKind::I16 => (i16::MIN as i128, i16::MAX as i128),
            IntKind::I32 => (i32::MIN as i128, i32::MAX as i128),
            IntKind::I64 => (i64::MIN as i128, i64::MAX as i128),
            IntKind::U8 => (0, u8::MAX as i128),
            IntKind::U16 => (0, u16::MAX as i128),
            IntKind::U32 => (0, u32::MAX as i128),
            IntKind::U64 => (0, u64::MAX as i128),
        }
    }

    fn bit_width(self) -> u32 {
        match self {
            IntKind::I8 | IntKind::U8 => 8,
            IntKind::I16 | IntKind::U16 => 16,
            IntKind::I32 | IntKind::U32 => 32,
            IntKind::I64 | IntKind::U64 => 64,
        }
    }

    fn is_signed(self) -> bool {
        matches!(self, IntKind::I8 | IntKind::I16 | IntKind::I32 | IntKind::I64)
    }

    fn label(self) -> &'static str {
        match self {
            IntKind::I8 => "i8",
            IntKind::I16 => "i16",
            IntKind::I32 => "i32",
            IntKind::I64 => "i64",
            IntKind::U8 => "u8",
            IntKind::U16 => "u16",
            IntKind::U32 => "u32",
            IntKind::U64 => "u64",
        }
    }

    fn to_type(self) -> Type {
        match self {
            IntKind::I8 => Type::I8,
            IntKind::I16 => Type::I16,
            IntKind::I32 => Type::I32,
            IntKind::I64 => Type::I64,
            IntKind::U8 => Type::U8,
            IntKind::U16 => Type::U16,
            IntKind::U32 => Type::U32,
            IntKind::U64 => Type::U64,
        }
    }
}

fn smt_int(n: i128) -> String {
    if n < 0 {
        format!("(- {})", -n)
    } else {
        n.to_string()
    }
}

fn int_to_bv_smt(expr: &str, kind: IntKind) -> String {
    format!("((_ int2bv {}) {expr})", kind.bit_width())
}

fn bv_to_int_smt(bv_expr: &str, kind: IntKind) -> String {
    if !kind.is_signed() {
        format!("(bv2int {bv_expr})")
    } else {
        let w = kind.bit_width();
        let half: u128 = 1u128 << (w - 1);
        let full: u128 = 1u128 << w;
        format!("(let ((__u (bv2int {bv_expr}))) (ite (>= __u {half}) (- __u {full}) __u))")
    }
}

fn wrap_arith_smt(op: &str, lhs: &str, rhs: &str, kind: IntKind) -> String {
    let w = kind.bit_width();
    let full: u128 = 1u128 << w;
    let raw = format!("({op} {lhs} {rhs})");
    if !kind.is_signed() {
        format!("(mod {raw} {full})")
    } else {
        let half: u128 = 1u128 << (w - 1);
        format!("(let ((__u (mod {raw} {full}))) (ite (>= __u {half}) (- __u {full}) __u))")
    }
}

fn narrow_to_kind_smt(expr: &str, kind: IntKind) -> String {
    let w = kind.bit_width();
    let full: u128 = 1u128 << w;
    if kind.is_signed() {
        let half: u128 = 1u128 << (w - 1);
        format!("(let ((__nw (mod {expr} {full}))) (ite (>= __nw {half}) (- __nw {full}) __nw))")
    } else {
        format!("(mod {expr} {full})")
    }
}

fn shifted_array_data_smt(data: &SymArrayData, lo: &str, qid: usize) -> SymArrayData {
    let q = format!("$sl_{qid}");
    match data {
        SymArrayData::Int(d, k) => {
            SymArrayData::Int(format!("(lambda (({q} Int)) (select {d} (+ {q} {lo})))"), *k)
        }
        SymArrayData::Bool(d) => {
            SymArrayData::Bool(format!("(lambda (({q} Int)) (select {d} (+ {q} {lo})))"))
        }
        SymArrayData::Struct(name, fields) => {
            let mut out = HashMap::new();
            for (k, fd) in fields {
                out.insert(k.clone(), shifted_array_data_smt(fd, lo, qid));
            }
            SymArrayData::Struct(name.clone(), out)
        }
        SymArrayData::Tuple(elems) => SymArrayData::Tuple(
            elems.iter().map(|e| shifted_array_data_smt(e, lo, qid)).collect(),
        ),
    }
}

fn str_data_smt(bytes: &[u8]) -> String {
    let mut data = "((as const (Array Int Int)) 0)".to_string();
    for (i, b) in bytes.iter().enumerate() {
        data = format!("(store {data} {i} {b})");
    }
    data
}

fn str_literal_val(bytes: Vec<u8>) -> SymVal {
    SymVal::Str {
        len: bytes.len().to_string(),
        data: str_data_smt(&bytes),
        literal: Some(bytes),
    }
}

fn utf8_lossy_bytes(bytes: &[u8], lo: i128, hi: i128) -> Vec<u8> {
    let start = lo.max(0).min(bytes.len() as i128) as usize;
    let end = hi.max(0).min(bytes.len() as i128) as usize;
    let end = end.max(start);
    String::from_utf8_lossy(&bytes[start..end]).as_bytes().to_vec()
}

fn smt_term_const_bool_env(term: &str, env: &HashMap<String, i128>, depth: usize) -> Option<bool> {
    if depth > 32 {
        return None;
    }
    let t = term.trim();
    if t == "true" {
        return Some(true);
    }
    if t == "false" {
        return Some(false);
    }
    if !(t.starts_with('(') && t.ends_with(')')) {
        return None;
    }
    let inner = t[1..t.len() - 1].trim();
    let (op, pos) = parse_sexp_token(inner, 0).ok()?;
    match op {
        "not" => {
            let (a_tok, pos) = parse_sexp_token(inner, pos).ok()?;
            if !inner[pos..].trim().is_empty() {
                return None;
            }
            Some(!smt_term_const_bool_env(a_tok, env, depth + 1)?)
        }
        "and" | "or" => {
            let mut cur = pos;
            let mut acc = op == "and";
            let mut count = 0usize;
            while !inner[cur..].trim().is_empty() {
                let (tok, next) = parse_sexp_token(inner, cur).ok()?;
                let v = smt_term_const_bool_env(tok, env, depth + 1)?;
                acc = if op == "and" { acc && v } else { acc || v };
                cur = next;
                count += 1;
            }
            (count > 0).then_some(acc)
        }
        "=" | "<" | "<=" | ">" | ">=" => {
            let (a_tok, pos) = parse_sexp_token(inner, pos).ok()?;
            let (b_tok, pos) = parse_sexp_token(inner, pos).ok()?;
            if !inner[pos..].trim().is_empty() {
                return None;
            }
            let a = smt_term_const_int_env(a_tok, env, depth + 1)?;
            let b = smt_term_const_int_env(b_tok, env, depth + 1)?;
            Some(match op {
                "=" => a == b,
                "<" => a < b,
                "<=" => a <= b,
                ">" => a > b,
                ">=" => a >= b,
                _ => unreachable!(),
            })
        }
        _ => None,
    }
}

fn smt_term_const_int_env(term: &str, env: &HashMap<String, i128>, depth: usize) -> Option<i128> {
    if depth > 32 {
        return None;
    }
    let t = term.trim();
    if let Ok(n) = t.parse::<i128>() {
        return Some(n);
    }
    if let Some(&v) = env.get(t) {
        return Some(v);
    }
    if !(t.starts_with('(') && t.ends_with(')')) {
        return None;
    }
    let inner = t[1..t.len() - 1].trim();
    let (op, pos) = parse_sexp_token(inner, 0).ok()?;
    if op == "let" {
        let (binds_tok, pos) = parse_sexp_token(inner, pos).ok()?;
        let (body_tok, pos) = parse_sexp_token(inner, pos).ok()?;
        if !inner[pos..].trim().is_empty() || !(binds_tok.starts_with('(') && binds_tok.ends_with(')')) {
            return None;
        }
        let binds_inner = binds_tok[1..binds_tok.len() - 1].trim();
        let mut next_env = env.clone();
        let mut bpos = 0usize;
        while !binds_inner[bpos..].trim().is_empty() {
            let (pair_tok, next_bpos) = parse_sexp_token(binds_inner, bpos).ok()?;
            bpos = next_bpos;
            if !(pair_tok.starts_with('(') && pair_tok.ends_with(')')) {
                return None;
            }
            let pinner = pair_tok[1..pair_tok.len() - 1].trim();
            let (name, ppos) = parse_sexp_token(pinner, 0).ok()?;
            let (val_tok, ppos) = parse_sexp_token(pinner, ppos).ok()?;
            if !pinner[ppos..].trim().is_empty() {
                return None;
            }
            let val = smt_term_const_int_env(val_tok, env, depth + 1)?;
            next_env.insert(name.to_string(), val);
        }
        return smt_term_const_int_env(body_tok, &next_env, depth + 1);
    }
    if op == "ite" {
        let (c_tok, pos) = parse_sexp_token(inner, pos).ok()?;
        let (t_tok, pos) = parse_sexp_token(inner, pos).ok()?;
        let (e_tok, pos) = parse_sexp_token(inner, pos).ok()?;
        if !inner[pos..].trim().is_empty() {
            return None;
        }
        let cond = smt_term_const_bool_env(c_tok, env, depth + 1)?;
        return if cond {
            smt_term_const_int_env(t_tok, env, depth + 1)
        } else {
            smt_term_const_int_env(e_tok, env, depth + 1)
        };
    }
    let (a_tok, pos) = parse_sexp_token(inner, pos).ok()?;
    let a = smt_term_const_int_env(a_tok, env, depth + 1)?;
    if inner[pos..].trim().is_empty() {
        return match op {
            "-" => a.checked_neg(),
            _ => None,
        };
    }
    let (b_tok, pos) = parse_sexp_token(inner, pos).ok()?;
    if !inner[pos..].trim().is_empty() {
        return None;
    }
    let b = smt_term_const_int_env(b_tok, env, depth + 1)?;
    match op {
        "+" => a.checked_add(b),
        "-" => a.checked_sub(b),
        "*" => a.checked_mul(b),
        "div" => (b != 0).then(|| a.checked_div_euclid(b)).flatten(),
        "mod" => (b != 0).then(|| a.checked_rem_euclid(b)).flatten(),
        _ => None,
    }
}

fn smt_term_const_int(term: &str) -> Option<i128> {
    smt_term_const_int_env(term, &HashMap::new(), 0)
}

fn is_full_string_range(lo: &str, hi: &str, len: &str) -> bool {
    let lo_zero = lo.trim() == "0" || smt_term_const_int(lo) == Some(0);
    if !lo_zero {
        return false;
    }
    hi.trim() == len.trim()
        || smt_term_const_int(hi).is_some_and(|h| smt_term_const_int(len) == Some(h))
}

fn str_slice_value(base: SymVal, lo_v: &SymVal, hi_v: &SymVal, ctx: &mut ProveCtx) -> Result<SymVal, String> {
    let SymVal::Str { len, data, literal } = base else {
        return Err("slice range on unsupported value".into());
    };
    let lo = lo_v.as_scalar()?.to_string();
    let hi = hi_v.as_scalar()?.to_string();
    if let Some(bytes) = &literal {
        if let (Some(l), Some(h)) = (smt_term_const_int(&lo), smt_term_const_int(&hi)) {
            return Ok(str_literal_val(utf8_lossy_bytes(bytes, l, h)));
        }
    }
    if is_full_string_range(&lo, &hi, &len) {
        return Ok(SymVal::Str { len, data, literal });
    }
    if let (Some(l), Some(h)) = (smt_term_const_int(&lo), smt_term_const_int(&hi)) {
        if l >= h || h <= 0 {
            return Ok(str_literal_val(Vec::new()));
        }
    }
    let _ = ctx;
    Err("symbolic partial string slicing is not symbolically proved yet".into())
}

const FLOAT_PROOF_ERROR: &str = "unsupported floating-point proof (the verifier does not model IEEE 754 semantics)";

#[derive(Debug, Clone)]
pub struct ProofResult {
    pub func: String,
    pub obligations: usize,
    pub passed: bool,
    pub cached: bool,
    pub failure_reason: Option<String>,
    pub counterexample: Vec<(String, String)>,
    pub elapsed_ms: f64,
}

#[derive(Clone)]
enum SymArrayData {
    Int(String, IntKind),
    Bool(String),
    Struct(String, HashMap<String, SymArrayData>),
    Tuple(Vec<SymArrayData>),
}

impl SymArrayData {
    fn select(&self, idx: &str) -> SymVal {
        match self {
            SymArrayData::Int(d, k) => SymVal::Int(format!("(select {d} {idx})"), *k),
            SymArrayData::Bool(d) => SymVal::Bool(format!("(select {d} {idx})")),
            SymArrayData::Struct(name, fields) => {
                let mut map = HashMap::new();
                for (k, fd) in fields {
                    map.insert(k.clone(), fd.select(idx));
                }
                SymVal::Struct(name.clone(), map)
            }
            SymArrayData::Tuple(elems) => SymVal::Tuple(elems.iter().map(|e| e.select(idx)).collect()),
        }
    }

    fn store(&self, idx: &str, val: &SymVal) -> Result<Self, String> {
        match (self, val) {
            (SymArrayData::Int(d, k), SymVal::Int(v, vk)) if *k == *vk => {
                Ok(SymArrayData::Int(format!("(store {d} {idx} {v})"), *k))
            }
            (SymArrayData::Bool(d), SymVal::Bool(v)) => {
                Ok(SymArrayData::Bool(format!("(store {d} {idx} {v})")))
            }
            (SymArrayData::Struct(name, fields), SymVal::Struct(_, vfields)) => {
                let mut out = HashMap::new();
                for (k, fd) in fields {
                    let vv = vfields.get(k).ok_or_else(|| format!("missing field {k} in array store"))?;
                    out.insert(k.clone(), fd.store(idx, vv)?);
                }
                Ok(SymArrayData::Struct(name.clone(), out))
            }
            (SymArrayData::Tuple(elems), SymVal::Tuple(velems)) if elems.len() == velems.len() => {
                let mut out = Vec::with_capacity(elems.len());
                for (ed, vv) in elems.iter().zip(velems) {
                    out.push(ed.store(idx, vv)?);
                }
                Ok(SymArrayData::Tuple(out))
            }
            _ => Err("mismatched element type in slice store".into()),
        }
    }

    fn ite(cond: &str, a: &Self, b: &Self) -> Result<Self, String> {
        match (a, b) {
            (SymArrayData::Int(da, ka), SymArrayData::Int(db, kb)) if *ka == *kb => {
                Ok(SymArrayData::Int(format!("(ite {cond} {da} {db})"), *ka))
            }
            (SymArrayData::Bool(da), SymArrayData::Bool(db)) => {
                Ok(SymArrayData::Bool(format!("(ite {cond} {da} {db})")))
            }
            (SymArrayData::Struct(na, fa), SymArrayData::Struct(_, fb)) => {
                let mut out = HashMap::new();
                for (k, va) in fa {
                    let vb = fb.get(k).ok_or_else(|| format!("mismatched struct array field {k}"))?;
                    out.insert(k.clone(), SymArrayData::ite(cond, va, vb)?);
                }
                Ok(SymArrayData::Struct(na.clone(), out))
            }
            (SymArrayData::Tuple(ea), SymArrayData::Tuple(eb)) if ea.len() == eb.len() => {
                let mut out = Vec::with_capacity(ea.len());
                for (va, vb) in ea.iter().zip(eb) {
                    out.push(SymArrayData::ite(cond, va, vb)?);
                }
                Ok(SymArrayData::Tuple(out))
            }
            _ => Err("mismatched slice types in branch merge".into()),
        }
    }

    fn from_const(val: &SymVal) -> Result<Self, String> {
        match val {
            SymVal::Int(s, k) => Ok(SymArrayData::Int(format!("((as const (Array Int Int)) {s})"), *k)),
            SymVal::Bool(s) => Ok(SymArrayData::Bool(format!("((as const (Array Int Bool)) {s})"))),
            SymVal::Struct(name, fields) => {
                let mut out = HashMap::new();
                for (k, v) in fields {
                    out.insert(k.clone(), SymArrayData::from_const(v)?);
                }
                Ok(SymArrayData::Struct(name.clone(), out))
            }
            SymVal::Tuple(elems) => {
                let mut out = Vec::with_capacity(elems.len());
                for e in elems {
                    out.push(SymArrayData::from_const(e)?);
                }
                Ok(SymArrayData::Tuple(out))
            }
            _ => Err("unsupported slice element type in arena.slice proof".into()),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum AliasOrigin {
    Fresh(usize),
    External(usize),
}

#[derive(Clone)]
enum SymVal {
    Int(String, IntKind),
    Bool(String),
    Struct(String, HashMap<String, SymVal>),
    Array {
        data: SymArrayData,
        len: String,
        elem_ty: Type,
        origins: BTreeSet<AliasOrigin>,
    },
    FixedArray {
        data: SymArrayData,
        len: usize,
        elem_ty: Type,
    },
    Enum {
        ty: Type,
        tag: String,
        payloads: Vec<Vec<SymVal>>,
    },
    Tuple(Vec<SymVal>),
    Str {
        len: String,
        data: String,
        literal: Option<Vec<u8>>,
    },
    Opaque(Type),
}

impl SymVal {
    fn as_scalar(&self) -> Result<&str, String> {
        match self {
            SymVal::Int(s, _) | SymVal::Bool(s) => Ok(s),
            SymVal::Struct(n, _) => Err(format!("expected scalar, got struct {n}")),
            SymVal::Array { .. } => Err("expected scalar, got slice".into()),
            SymVal::FixedArray { .. } => Err("expected scalar, got fixed array".into()),
            SymVal::Enum { ty, .. } => Err(format!("expected scalar, got {}", ty.display())),
            SymVal::Tuple(_) => Err("expected scalar, got tuple".into()),
            SymVal::Str { .. } => Err("expected scalar, got str".into()),
            SymVal::Opaque(ty) => Err(format!("cannot prove expressions of type {}", ty.display())),
        }
    }

    fn int_kind(&self) -> IntKind {
        match self {
            SymVal::Int(_, k) => *k,
            _ => IntKind::I64,
        }
    }

    fn to_type(&self) -> Type {
        match self {
            SymVal::Int(_, k) => k.to_type(),
            SymVal::Bool(_) => Type::Bool,
            SymVal::Struct(n, _) => Type::Struct(n.clone()),
            SymVal::Array { elem_ty, .. } => Type::List(Box::new(elem_ty.clone())),
            SymVal::FixedArray { elem_ty, len, .. } => Type::Array(Box::new(elem_ty.clone()), *len),
            SymVal::Enum { ty, .. } => ty.clone(),
            SymVal::Tuple(elems) => Type::Tuple(elems.iter().map(SymVal::to_type).collect()),
            SymVal::Str { .. } => Type::Str,
            SymVal::Opaque(ty) => ty.clone(),
        }
    }

    fn field(&self, name: &str) -> Result<SymVal, String> {
        match self {
            SymVal::Struct(_, fields) => fields.get(name).cloned().ok_or_else(|| format!("missing field {name}")),
            SymVal::Tuple(elems) => {
                let idx = tuple_field_index(name)?;
                elems.get(idx).cloned().ok_or_else(|| format!("tuple index {idx} out of range"))
            }
            _ => Err(format!("field access `{name}` on unsupported value")),
        }
    }

    fn ite(cond: &str, a: &SymVal, b: &SymVal) -> Result<SymVal, String> {
        match (a, b) {
            (SymVal::Int(sa, ka), SymVal::Int(sb, _)) => Ok(SymVal::Int(format!("(ite {cond} {sa} {sb})"), *ka)),
            (SymVal::Opaque(ty), SymVal::Opaque(other)) if ty.is_float() && ty == other => Ok(a.clone()),
            (SymVal::Opaque(Type::Unknown), other) => Ok(other.clone()),
            (other, SymVal::Opaque(Type::Unknown)) => Ok(other.clone()),
            (SymVal::Opaque(t1), SymVal::Opaque(t2)) if t1 == t2 => Ok(a.clone()),
            (SymVal::Bool(sa), SymVal::Bool(sb)) => Ok(SymVal::Bool(format!("(ite {cond} {sa} {sb})"))),
            (SymVal::Struct(na, fa), SymVal::Struct(_, fb)) => {
                let mut out = HashMap::new();
                for (k, va) in fa {
                    let vb = fb.get(k).ok_or_else(|| format!("mismatched struct field {k}"))?;
                    out.insert(k.clone(), SymVal::ite(cond, va, vb)?);
                }
                Ok(SymVal::Struct(na.clone(), out))
            }
            (
                SymVal::Array { data: da, len: la, elem_ty, origins: oa },
                SymVal::Array { data: db, len: lb, origins: ob, .. },
            ) => {
                let mut origins = oa.clone();
                origins.extend(ob.iter().copied());
                Ok(SymVal::Array {
                    data: SymArrayData::ite(cond, da, db)?,
                    len: format!("(ite {cond} {la} {lb})"),
                    elem_ty: elem_ty.clone(),
                    origins,
                })
            }
            (
                SymVal::FixedArray { data: da, len: la, elem_ty: ta },
                SymVal::FixedArray { data: db, len: lb, elem_ty: tb },
            ) if la == lb && ta == tb => Ok(SymVal::FixedArray {
                data: SymArrayData::ite(cond, da, db)?,
                len: *la,
                elem_ty: ta.clone(),
            }),
            (
                SymVal::Enum { ty: ta, tag: tag_a, payloads: pa },
                SymVal::Enum { tag: tag_b, payloads: pb, .. },
            ) if pa.len() == pb.len() => {
                let mut payloads = Vec::with_capacity(pa.len());
                for (va, vb) in pa.iter().zip(pb) {
                    if va.len() != vb.len() {
                        return Err("mismatched enum payload arity in branch merge".into());
                    }
                    let mut p = Vec::with_capacity(va.len());
                    for (fa, fb) in va.iter().zip(vb) {
                        p.push(SymVal::ite(cond, fa, fb)?);
                    }
                    payloads.push(p);
                }
                Ok(SymVal::Enum {
                    ty: ta.clone(),
                    tag: format!("(ite {cond} {tag_a} {tag_b})"),
                    payloads,
                })
            }
            (SymVal::Tuple(ea), SymVal::Tuple(eb)) if ea.len() == eb.len() => {
                let mut out = Vec::with_capacity(ea.len());
                for (va, vb) in ea.iter().zip(eb) {
                    out.push(SymVal::ite(cond, va, vb)?);
                }
                Ok(SymVal::Tuple(out))
            }
            (
                SymVal::Str { len: la, data: da, literal: lit_a },
                SymVal::Str { len: lb, data: db, literal: lit_b },
            ) => {
                let literal = match (lit_a, lit_b) {
                    (Some(a), Some(b)) if a == b => Some(a.clone()),
                    _ => None,
                };
                Ok(SymVal::Str {
                    len: format!("(ite {cond} {la} {lb})"),
                    data: format!("(ite {cond} {da} {db})"),
                    literal,
                })
            }
            _ => Err("mismatched types in if/else".into()),
        }
    }

    fn eq_expr(&self, other: &SymVal, depth: usize) -> Result<String, String> {
        match (self, other) {
            (SymVal::Int(a, _), SymVal::Int(b, _))
            | (SymVal::Bool(a), SymVal::Bool(b)) => Ok(format!("(= {a} {b})")),
            (SymVal::Struct(_, fa), SymVal::Struct(_, fb)) => {
                let mut parts = Vec::new();
                let mut keys: Vec<&String> = fa.keys().collect();
                keys.sort();
                for k in keys {
                    let va = &fa[k];
                    let vb = fb.get(k).ok_or_else(|| format!("mismatched field {k}"))?;
                    parts.push(va.eq_expr(vb, depth)?);
                }
                if parts.is_empty() {
                    Ok("true".into())
                } else {
                    Ok(format!("(and {})", parts.join(" ")))
                }
            }
            (SymVal::Tuple(ea), SymVal::Tuple(eb)) if ea.len() == eb.len() => {
                let mut parts = Vec::with_capacity(ea.len());
                for (va, vb) in ea.iter().zip(eb) {
                    parts.push(va.eq_expr(vb, depth)?);
                }
                if parts.is_empty() {
                    Ok("true".into())
                } else {
                    Ok(format!("(and {})", parts.join(" ")))
                }
            }
            (
                SymVal::Array { data: da, len: la, .. },
                SymVal::Array { data: db, len: lb, .. },
            ) => {
                let qvar = format!("$eq_i_{depth}");
                let elem_eq = da.select(&qvar).eq_expr(&db.select(&qvar), depth + 1)?;
                Ok(format!(
                    "(and (= {la} {lb}) (forall (({qvar} Int)) (=> (and (>= {qvar} 0) (< {qvar} {la})) {elem_eq})))"
                ))
            }
            (
                SymVal::FixedArray { data: da, len: la, .. },
                SymVal::FixedArray { data: db, len: lb, .. },
            ) => {
                if la != lb {
                    return Ok("false".into());
                }
                let qvar = format!("$eq_i_{depth}");
                let elem_eq = da.select(&qvar).eq_expr(&db.select(&qvar), depth + 1)?;
                Ok(format!(
                    "(forall (({qvar} Int)) (=> (and (>= {qvar} 0) (< {qvar} {la})) {elem_eq}))"
                ))
            }
            (
                SymVal::Enum { tag: ta, payloads: pa, .. },
                SymVal::Enum { tag: tb, payloads: pb, .. },
            ) if pa.len() == pb.len() => {
                let mut parts = vec![format!("(= {ta} {tb})")];
                for (vi, (va, vb)) in pa.iter().zip(pb).enumerate() {
                    if !va.is_empty() {
                        let mut fparts = Vec::with_capacity(va.len());
                        for (fa, fb) in va.iter().zip(vb) {
                            fparts.push(fa.eq_expr(fb, depth)?);
                        }
                        let conj = if fparts.len() == 1 {
                            fparts.pop().unwrap()
                        } else {
                            format!("(and {})", fparts.join(" "))
                        };
                        parts.push(format!("(=> (= {ta} {vi}) {conj})"));
                    }
                }
                if parts.len() == 1 {
                    Ok(parts.pop().unwrap())
                } else {
                    Ok(format!("(and {})", parts.join(" ")))
                }
            }
            (
                SymVal::Str { len: la, data: da, literal: lit_a },
                SymVal::Str { len: lb, data: db, literal: lit_b },
            ) => {
                if let (Some(a), Some(b)) = (lit_a, lit_b) {
                    return Ok(if a == b { "true".into() } else { "false".into() });
                }
                let qvar = format!("$eq_s_{depth}");
                Ok(format!(
                    "(and (= {la} {lb}) (forall (({qvar} Int)) (=> (and (>= {qvar} 0) (< {qvar} {la})) (= (select {da} {qvar}) (select {db} {qvar})))))"
                ))
            }
            (SymVal::Opaque(ty), _) if ty.is_float() => Err(FLOAT_PROOF_ERROR.into()),
            (SymVal::Opaque(ty), _) | (_, SymVal::Opaque(ty)) => {
                Err(format!("cannot prove equality of type {}", ty.display()))
            }
            _ => Err("cannot compare mismatched types".into()),
        }
    }
}

type BindingStamp = Option<(usize, Option<Rc<()>>)>;

#[derive(Clone)]
struct SymEnv {
    frames: Vec<HashMap<String, SymVal>>,
    rebindings: Vec<HashMap<String, Rc<()>>>,
}

impl SymEnv {
    fn new() -> Self {
        Self::from_map(HashMap::new())
    }

    fn from_map(map: HashMap<String, SymVal>) -> Self {
        Self { frames: vec![map], rebindings: vec![HashMap::new()] }
    }

    fn push_frame(&mut self) {
        self.frames.push(HashMap::new());
        self.rebindings.push(HashMap::new());
    }

    fn pop_frame(&mut self) {
        if self.frames.len() > 1 {
            self.frames.pop();
            self.rebindings.pop();
        }
    }

    fn declare(&mut self, name: String, val: SymVal) {
        if self.frames.last_mut().unwrap().insert(name.clone(), val).is_some() {
            self.rebindings.last_mut().unwrap().insert(name, Rc::new(()));
        }
    }

    fn assign(&mut self, name: &str, val: SymVal) -> Result<(), String> {
        self.update(name, val, true)
    }

    fn update(&mut self, name: &str, val: SymVal, rebind: bool) -> Result<(), String> {
        for (i, frame) in self.frames.iter_mut().enumerate().rev() {
            if let Some(current) = frame.get_mut(name) {
                *current = val;
                if rebind {
                    self.rebindings[i].insert(name.to_string(), Rc::new(()));
                }
                return Ok(());
            }
        }
        Err(format!("unknown var {name} in proof"))
    }

    fn binding_stamp(&self, name: &str) -> BindingStamp {
        self.get_with_frame(name).map(|(i, _)| (i, self.rebindings[i].get(name).cloned()))
    }

    fn binding_changed(&self, name: &str, saved: &BindingStamp) -> bool {
        match (saved, self.binding_stamp(name)) {
            (Some((saved_frame, saved_stamp)), Some((frame, stamp))) => {
                *saved_frame != frame || !Self::same_stamp(saved_stamp.as_ref(), stamp.as_ref())
            }
            (None, None) => false,
            _ => true,
        }
    }

    fn same_stamp(a: Option<&Rc<()>>, b: Option<&Rc<()>>) -> bool {
        match (a, b) {
            (Some(a), Some(b)) => Rc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }

    fn get(&self, name: &str) -> Option<&SymVal> {
        for frame in self.frames.iter().rev() {
            if let Some(v) = frame.get(name) {
                return Some(v);
            }
        }
        None
    }

    fn get_with_frame(&self, name: &str) -> Option<(usize, &SymVal)> {
        for (idx, frame) in self.frames.iter().enumerate().rev() {
            if let Some(v) = frame.get(name) {
                return Some((idx, v));
            }
        }
        None
    }

    fn contains_key(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    fn ite(cond: &str, a: &SymEnv, b: &SymEnv) -> Result<SymEnv, String> {
        let n = a.frames.len().min(b.frames.len());
        let mut frames = Vec::with_capacity(n);
        let mut rebindings = Vec::with_capacity(n);
        for i in 0..n {
            let mut merged = HashMap::new();
            let mut stamps = HashMap::new();
            for (k, va) in &a.frames[i] {
                if let Some(vb) = b.frames[i].get(k) {
                    merged.insert(k.clone(), SymVal::ite(cond, va, vb)?);
                    let sa = a.rebindings[i].get(k);
                    let sb = b.rebindings[i].get(k);
                    if !Self::same_stamp(sa, sb) {
                        stamps.insert(k.clone(), Rc::new(()));
                    } else if let Some(stamp) = sa {
                        stamps.insert(k.clone(), stamp.clone());
                    }
                }
            }
            frames.push(merged);
            rebindings.push(stamps);
        }
        Ok(SymEnv { frames, rebindings })
    }
}

#[derive(Clone, PartialEq, Eq)]
enum AccessSeg {
    Field(String),
    Tuple(usize),
    Enum(usize, usize),
}

impl AccessSeg {
    fn for_field(base: &SymVal, field: &str) -> Result<Self, String> {
        if matches!(base, SymVal::Tuple(_)) {
            Ok(Self::Tuple(tuple_field_index(field)?))
        } else {
            Ok(Self::Field(field.to_string()))
        }
    }
}

fn tuple_field_index(field: &str) -> Result<usize, String> {
    field.parse().map_err(|_| format!("invalid tuple field `{field}`"))
}

fn collect_array_slots<'a>(
    val: &'a SymVal,
    path: &mut Vec<AccessSeg>,
    out: &mut Vec<(Vec<AccessSeg>, &'a Type, &'a BTreeSet<AliasOrigin>)>,
) {
    match val {
        SymVal::Array { elem_ty, origins, .. } => {
            out.push((path.clone(), elem_ty, origins));
        }
        SymVal::Struct(_, fields) => {
            for (k, fv) in fields {
                path.push(AccessSeg::Field(k.clone()));
                collect_array_slots(fv, path, out);
                path.pop();
            }
        }
        SymVal::Tuple(elems) => {
            for (i, ev) in elems.iter().enumerate() {
                path.push(AccessSeg::Tuple(i));
                collect_array_slots(ev, path, out);
                path.pop();
            }
        }
        SymVal::Enum { payloads, .. } => {
            for (vi, p) in payloads.iter().enumerate() {
                for (fi, fv) in p.iter().enumerate() {
                    path.push(AccessSeg::Enum(vi, fi));
                    collect_array_slots(fv, path, out);
                    path.pop();
                }
            }
        }
        _ => {}
    }
}

fn origins_may_alias(
    a: &BTreeSet<AliasOrigin>,
    aty: &Type,
    b: &BTreeSet<AliasOrigin>,
    bty: &Type,
) -> bool {
    if aty != bty {
        return false;
    }
    if a.iter().any(|x| b.contains(x)) {
        return true;
    }
    let a_ext = a.iter().any(|x| matches!(x, AliasOrigin::External(_)));
    let b_ext = b.iter().any(|x| matches!(x, AliasOrigin::External(_)));
    a_ext && b_ext
}

fn check_array_mutation_aliasing(
    env: &SymEnv,
    target_frame: usize,
    target_name: &str,
    target_path: &[AccessSeg],
    target_elem_ty: &Type,
    target_origins: &BTreeSet<AliasOrigin>,
    line: usize,
) -> Result<(), String> {
    for (fi, frame) in env.frames.iter().enumerate() {
        for (vname, val) in frame {
            let mut path = Vec::new();
            let mut slots = Vec::new();
            collect_array_slots(val, &mut path, &mut slots);
            for (spath, sty, sorigins) in slots {
                if fi == target_frame && vname == target_name && spath == target_path {
                    continue;
                }
                if origins_may_alias(target_origins, target_elem_ty, sorigins, sty) {
                    return Err(format!(
                        "cannot prove mutation through aliased collection `{target_name}` (may alias `{vname}`) at line {line}"
                    ));
                }
            }
        }
    }
    Ok(())
}

fn absorb_arg_array_origins(val: &mut SymVal, arg_vals: &[SymVal]) {
    match val {
        SymVal::Array { elem_ty, origins, .. } => {
            for av in arg_vals {
                let mut path = Vec::new();
                let mut slots = Vec::new();
                collect_array_slots(av, &mut path, &mut slots);
                for (_, sty, sorigins) in slots {
                    if sty == elem_ty {
                        origins.extend(sorigins.iter().copied());
                    }
                }
            }
        }
        SymVal::Struct(_, fields) => {
            for fv in fields.values_mut() {
                absorb_arg_array_origins(fv, arg_vals);
            }
        }
        SymVal::Tuple(elems) => {
            for ev in elems {
                absorb_arg_array_origins(ev, arg_vals);
            }
        }
        SymVal::Enum { payloads, .. } => {
            for p in payloads {
                for fv in p {
                    absorb_arg_array_origins(fv, arg_vals);
                }
            }
        }
        _ => {}
    }
}

fn absorb_env_array_origins(val: &mut SymVal, env: &SymEnv) {
    match val {
        SymVal::Array { elem_ty, origins, .. } => {
            for frame in &env.frames {
                for ev in frame.values() {
                    let mut path = Vec::new();
                    let mut slots = Vec::new();
                    collect_array_slots(ev, &mut path, &mut slots);
                    for (_, sty, sorigins) in slots {
                        if sty == elem_ty {
                            origins.extend(sorigins.iter().copied());
                        }
                    }
                }
            }
        }
        SymVal::Struct(_, fields) => {
            for fv in fields.values_mut() {
                absorb_env_array_origins(fv, env);
            }
        }
        SymVal::Tuple(elems) => {
            for ev in elems {
                absorb_env_array_origins(ev, env);
            }
        }
        SymVal::Enum { payloads, .. } => {
            for p in payloads {
                for fv in p {
                    absorb_env_array_origins(fv, env);
                }
            }
        }
        _ => {}
    }
}

fn preserve_array_origins(dst: &mut SymVal, src: &SymVal) {
    match (dst, src) {
        (SymVal::Array { origins: d_o, .. }, SymVal::Array { origins: s_o, .. }) => {
            *d_o = s_o.clone();
        }
        (SymVal::Struct(_, df), SymVal::Struct(_, sf)) => {
            for (k, dv) in df.iter_mut() {
                if let Some(sv) = sf.get(k) {
                    preserve_array_origins(dv, sv);
                }
            }
        }
        (SymVal::Tuple(de), SymVal::Tuple(se)) if de.len() == se.len() => {
            for (dv, sv) in de.iter_mut().zip(se) {
                preserve_array_origins(dv, sv);
            }
        }
        (SymVal::Enum { payloads: dp, .. }, SymVal::Enum { payloads: sp, .. }) if dp.len() == sp.len() => {
            for (dv, sv) in dp.iter_mut().zip(sp) {
                for (df, sf) in dv.iter_mut().zip(sv) {
                    preserve_array_origins(df, sf);
                }
            }
        }
        _ => {}
    }
}

#[derive(Clone)]
struct ReturnPath {
    path_cond: String,
    ret_val: SymVal,
    post_env: SymEnv,
}

struct ProveCtx<'a> {
    structs: &'a HashMap<&'a str, &'a StructDef>,
    enums: &'a HashMap<&'a str, &'a EnumDef>,
    funcs: &'a HashMap<&'a str, &'a FuncDef>,
    type_info: &'a TypeInfo,
    current_func: String,
    current_ret_ty: Type,
    decls: Vec<String>,
    bounds: Vec<String>,
    watched: Vec<WatchTarget>,
    current_watches: Vec<WatchTarget>,
    obligation_watches: HashMap<usize, Vec<WatchTarget>>,
    obligation_sites: HashMap<usize, ProofSite>,
    stmt_site_occ: HashMap<(usize, usize, usize, ProofOp), u32>,
    site_occ_counter: HashMap<(usize, usize, ProofOp), u32>,
    obligations: Vec<(String, String)>,
    returns: Vec<ReturnPath>,
    arena_slots: HashMap<usize, String>,
    fresh_id: usize,
    inline_calls: Vec<String>,
    req_calls: Vec<String>,
    inv_structs: Vec<String>,
    decl_types: Vec<String>,
    declared_syms: HashSet<String>,
    assumed_contracts: BTreeSet<String>,
    array_mutations: Vec<(Type, BTreeSet<AliasOrigin>)>,
    array_len_mutations: Vec<(Type, BTreeSet<AliasOrigin>)>,
    quantifier_depth: usize,
    entry_snapshot: Option<Box<SymEnv>>,
    defer_write_invariants: bool,
}

impl<'a> ProveCtx<'a> {
    fn record_array_mutations(&mut self, value: &SymVal) {
        let mut slots = Vec::new();
        collect_array_slots(value, &mut Vec::new(), &mut slots);
        self.array_mutations.extend(slots.into_iter().map(|(_, ty, origins)| (ty.clone(), origins.clone())));
    }

    fn record_array_len_mutations(&mut self, value: &SymVal) {
        let mut slots = Vec::new();
        collect_array_slots(value, &mut Vec::new(), &mut slots);
        self.array_len_mutations.extend(slots.into_iter().map(|(_, ty, origins)| (ty.clone(), origins.clone())));
    }

    fn array_mutated_since(&self, mark: usize, value: &SymVal) -> bool {
        let mut slots = Vec::new();
        collect_array_slots(value, &mut Vec::new(), &mut slots);
        slots.iter().any(|(_, ty, origins)| {
            self.array_mutations[mark..].iter().any(|(other_ty, other_origins)| {
                origins_may_alias(origins, ty, other_origins, other_ty)
            })
        })
    }

    fn check_captured_unmutated(&self, mark: usize, value: &SymVal, operation: &str) -> Result<(), String> {
        if self.array_mutations.len() != mark && self.array_mutated_since(mark, value) {
            return Err(format!("proof_unsupported: {operation} mutates captured collection"));
        }
        Ok(())
    }
    fn safety_mark(&self) -> usize {
        self.obligations.len()
    }

    fn set_watches(&mut self, env: &SymEnv) {
        if self.quantifier_depth == 0 {
            self.current_watches = collect_env_watches(env)
                .into_iter()
                .filter(|w| !w.expr.contains("$q_") && !w.expr.contains("$ai_") && !w.expr.contains("$qp_"))
                .collect();
        }
    }

    fn push_obligation(&mut self, desc: String, formula: String) {
        let watches = self.current_watches.clone();
        self.push_obligation_with_watches(desc, formula, (!watches.is_empty()).then_some(watches));
    }

    fn push_obligation_with_watches(
        &mut self,
        desc: String,
        formula: String,
        watches: Option<Vec<WatchTarget>>,
    ) {
        let idx = self.obligations.len();
        if let Some(w) = watches {
            if !w.is_empty() {
                self.obligation_watches.insert(idx, w);
            }
        }
        self.obligations.push((desc, formula));
    }

    fn make_site(
        &mut self,
        stmt_ptr: usize,
        expr_id: usize,
        stmt_line: usize,
        op: ProofOp,
        width_bits: u8,
        signed: bool,
    ) -> Option<ProofSite> {
        if !self.inline_calls.is_empty() || self.quantifier_depth > 0 {
            return None;
        }
        let occ = if expr_id > 0 && stmt_ptr == 0 {
            0
        } else {
            let key = (stmt_ptr, expr_id, stmt_line, op);
            if let Some(&existing) = self.stmt_site_occ.get(&key) {
                existing
            } else {
                let counter = self.site_occ_counter.entry((expr_id, stmt_line, op)).or_insert(0);
                let next = *counter;
                *counter += 1;
                self.stmt_site_occ.insert(key, next);
                next
            }
        };
        Some(ProofSite::new(self.current_func.clone(), expr_id, stmt_line, op, occ, width_bits, signed))
    }

    fn push_site_obligation(&mut self, desc: String, formula: String, site: Option<ProofSite>) {
        let idx = self.obligations.len();
        self.push_obligation(desc, formula);
        if let Some(s) = site {
            self.obligation_sites.insert(idx, s);
        }
    }

    fn capture_safety(&mut self, mark: usize) -> Vec<(String, Option<Vec<WatchTarget>>)> {
        let mut captured = Vec::with_capacity(self.obligations.len().saturating_sub(mark));
        for idx in mark..self.obligations.len() {
            let formula = self.obligations[idx].1.clone();
            let watches = self.obligation_watches.remove(&idx);
            self.obligation_sites.remove(&idx);
            captured.push((formula, watches));
        }
        self.obligations.truncate(mark);
        self.obligation_watches.retain(|&idx, _| idx < mark);
        self.obligation_sites.retain(|&idx, _| idx < mark);
        captured
    }

    fn next_id(&mut self) -> usize {
        let id = self.fresh_id;
        self.fresh_id += 1;
        id
    }

    fn unique_const(&mut self, _base: String) -> String {
        loop {
            let id = self.next_id();
            let cand = format!("mg_v{id}");
            if self.declared_syms.insert(cand.clone()) {
                return cand;
            }
        }
    }

    fn enum_variant_schemas(&self, ty: &Type) -> Option<Vec<(String, Vec<Type>)>> {
        match ty {
            Type::Option(inner) => Some(vec![
                ("None".into(), Vec::new()),
                ("Some".into(), vec![inner.as_ref().clone()]),
            ]),
            Type::Result(ok, err) => Some(vec![
                ("Ok".into(), if **ok == Type::Void { Vec::new() } else { vec![ok.as_ref().clone()] }),
                ("Err".into(), vec![err.as_ref().clone()]),
            ]),
            Type::Enum(name) => self.enums.get(name.as_str()).map(|ed| {
                ed.variants.iter().map(|v| (v.name.clone(), v.fields.clone())).collect()
            }),
            _ => None,
        }
    }

    fn declare_array_data(&mut self, prefix: &str, len_smt: &str, elem_ty: &Type) -> Result<SymArrayData, String> {
        if let Some(kind) = IntKind::from_type(elem_ty) {
            let dname = self.unique_const(format!("{prefix}$data"));
            let (lo, hi) = kind.bounds();
            self.decls.push(format!("(declare-const {dname} (Array Int Int))"));
            self.bounds.push(format!(
                "(assert (forall (($idx Int)) (! (=> (and (>= $idx 0) (< $idx {len_smt})) (and (>= (select {dname} $idx) {}) (<= (select {dname} $idx) {}))) :pattern ((select {dname} $idx)))))",
                smt_int(lo),
                smt_int(hi)
            ));
            return Ok(SymArrayData::Int(dname, kind));
        }
        match elem_ty {
            Type::Bool => {
                let dname = self.unique_const(format!("{prefix}$data"));
                self.decls.push(format!("(declare-const {dname} (Array Int Bool))"));
                Ok(SymArrayData::Bool(dname))
            }
            Type::Struct(sname) => {
                let sd = self.structs.get(sname.as_str()).ok_or_else(|| format!("unknown struct {sname}"))?;
                let mut fields = HashMap::new();
                for fd in &sd.fields {
                    let sub = format!("{prefix}$f${}", fd.name);
                    fields.insert(fd.name.clone(), self.declare_array_data(&sub, len_smt, &fd.ty)?);
                }
                Ok(SymArrayData::Struct(sname.clone(), fields))
            }
            Type::Tuple(elems) => {
                let mut out = Vec::with_capacity(elems.len());
                for (i, ety) in elems.iter().enumerate() {
                    let sub = format!("{prefix}$t${i}");
                    out.push(self.declare_array_data(&sub, len_smt, ety)?);
                }
                Ok(SymArrayData::Tuple(out))
            }
            _ => Err(format!("slice element type {} is not supported in Z3 proofs", elem_ty.display())),
        }
    }

    fn arena_id_of(origins: &BTreeSet<AliasOrigin>, slots: &HashMap<usize, String>) -> Option<usize> {
        origins.iter().find_map(|o| match o {
            AliasOrigin::Fresh(id) if slots.contains_key(id) => Some(*id),
            _ => None,
        })
    }

    fn exact_arena_slot(origins: &BTreeSet<AliasOrigin>, slots: &HashMap<usize, String>) -> Option<usize> {
        if origins.len() != 1 {
            return None;
        }
        match origins.iter().next() {
            Some(AliasOrigin::Fresh(id)) if slots.contains_key(id) => Some(*id),
            _ => None,
        }
    }

    fn declare_arena_list(&mut self, prefix: &str, elem_ty: &Type, cap: String) -> Result<SymVal, String> {
        let id = self.next_id();
        let data = self.declare_array_data(prefix, "0", elem_ty)?;
        self.arena_slots.insert(id, cap);
        let mut origins = BTreeSet::new();
        origins.insert(AliasOrigin::Fresh(id));
        Ok(SymVal::Array { data, len: "0".into(), elem_ty: elem_ty.clone(), origins })
    }

    fn havoc_arena_slot(&mut self, prefix: &str, elem_ty: &Type, cap: &str) -> Result<(SymArrayData, String), String> {
        let len = self.unique_const(format!("{prefix}$alen"));
        self.decls.push(format!("(declare-const {len} Int)"));
        self.bounds.push(format!(
            "(assert (and (>= {len} 0) (<= {len} {}) (=> (>= {cap} 0) (<= {len} {cap}))))",
            smt_int(i64::MAX as i128)
        ));
        let data = self.declare_array_data(prefix, &len, elem_ty)?;
        Ok((data, len))
    }

    fn declare_sym(&mut self, prefix: &str, ty: &Type, _watch: bool) -> SymVal {
        if let Type::Array(inner, len) = ty {
            if *len > 0 && *len <= 65536 {
                if let Ok(data) = self.declare_array_data(prefix, &len.to_string(), inner) {
                    return SymVal::FixedArray {
                        data,
                        len: *len,
                        elem_ty: inner.as_ref().clone(),
                    };
                }
            }
            return SymVal::Opaque(ty.clone());
        }
        if let Some(kind) = IntKind::from_type(ty) {
            let sym = self.unique_const(prefix.to_string());
            let (lo, hi) = kind.bounds();
            self.decls.push(format!("(declare-const {sym} Int)"));
            self.bounds.push(format!(
                "(assert (and (>= {sym} {}) (<= {sym} {})))",
                smt_int(lo),
                smt_int(hi)
            ));
            return SymVal::Int(sym, kind);
        }
        match ty {
            Type::Bool => {
                let sym = self.unique_const(prefix.to_string());
                self.decls.push(format!("(declare-const {sym} Bool)"));
                SymVal::Bool(sym)
            }
            Type::Str => {
                let len = self.unique_const(format!("{prefix}$len"));
                self.decls.push(format!("(declare-const {len} Int)"));
                self.bounds.push(format!(
                    "(assert (and (>= {len} 0) (<= {len} {})))",
                    smt_int(i64::MAX as i128)
                ));
                let data = self.unique_const(format!("{prefix}$data"));
                self.decls.push(format!("(declare-const {data} (Array Int Int))"));
                SymVal::Str { len, data, literal: None }
            }
            Type::Struct(sname) => {
                if self.decl_types.iter().any(|n| n == sname) {
                    return SymVal::Opaque(ty.clone());
                }
                let Some(sd) = self.structs.get(sname.as_str()) else {
                    return SymVal::Opaque(ty.clone());
                };
                self.decl_types.push(sname.clone());
                let mut fields = HashMap::new();
                for fd in &sd.fields {
                    let sub = format!("{prefix}$f${}", fd.name);
                    fields.insert(fd.name.clone(), self.declare_sym(&sub, &fd.ty, false));
                }
                self.decl_types.pop();
                SymVal::Struct(sname.clone(), fields)
            }
            Type::Tuple(elems) => {
                let mut vals = Vec::with_capacity(elems.len());
                for (i, ety) in elems.iter().enumerate() {
                    let sub = format!("{prefix}$t${i}");
                    vals.push(self.declare_sym(&sub, ety, false));
                }
                SymVal::Tuple(vals)
            }
            Type::List(elem_ty) => {
                let len_name = self.unique_const(format!("{prefix}$len"));
                self.decls.push(format!("(declare-const {len_name} Int)"));
                self.bounds.push(format!(
                    "(assert (and (>= {len_name} 0) (<= {len_name} {})))",
                    smt_int(i64::MAX as i128)
                ));
                let origin_id = self.next_id();
                match self.declare_array_data(prefix, &len_name, elem_ty) {
                    Ok(data) => {
                        let mut origins = BTreeSet::new();
                        origins.insert(AliasOrigin::External(origin_id));
                        SymVal::Array {
                            data,
                            len: len_name,
                            elem_ty: elem_ty.as_ref().clone(),
                            origins,
                        }
                    }
                    Err(_) => SymVal::Opaque(ty.clone()),
                }
            }
            Type::Option(_) | Type::Result(_, _) | Type::Enum(_) => {
                if let Type::Enum(ename) = ty {
                    if self.decl_types.iter().any(|n| n == ename) {
                        return SymVal::Opaque(ty.clone());
                    }
                    self.decl_types.push(ename.clone());
                }
                let Some(schemas) = self.enum_variant_schemas(ty) else {
                    if matches!(ty, Type::Enum(_)) {
                        self.decl_types.pop();
                    }
                    return SymVal::Opaque(ty.clone());
                };
                let tag_name = self.unique_const(format!("{prefix}$tag"));
                self.decls.push(format!("(declare-const {tag_name} Int)"));
                self.bounds.push(format!(
                    "(assert (and (>= {tag_name} 0) (< {tag_name} {})))",
                    schemas.len()
                ));
                let mut payloads = Vec::with_capacity(schemas.len());
                for (vi, (_, ftypes)) in schemas.iter().enumerate() {
                    let mut p = Vec::with_capacity(ftypes.len());
                    for (fi, fty) in ftypes.iter().enumerate() {
                        let sub = format!("{prefix}$v${vi}${fi}");
                        p.push(self.declare_sym(&sub, fty, false));
                    }
                    payloads.push(p);
                }
                if matches!(ty, Type::Enum(_)) {
                    self.decl_types.pop();
                }
                SymVal::Enum {
                    ty: ty.clone(),
                    tag: tag_name,
                    payloads,
                }
            }
            _ => SymVal::Opaque(ty.clone()),
        }
    }

    fn construct_enum(&mut self, ty: &Type, variant_idx: usize, chosen: Vec<SymVal>) -> Result<SymVal, String> {
        let schemas = self
            .enum_variant_schemas(ty)
            .ok_or_else(|| format!("unsupported enum type {}", ty.display()))?;
        let cid = self.next_id();
        let mut payloads = Vec::with_capacity(schemas.len());
        for (vi, (_, ftypes)) in schemas.iter().enumerate() {
            if vi == variant_idx {
                payloads.push(chosen.clone());
            } else {
                let mut ph = Vec::with_capacity(ftypes.len());
                for (fi, fty) in ftypes.iter().enumerate() {
                    ph.push(self.declare_sym(&format!("$ph_{cid}_{vi}_{fi}"), fty, false));
                }
                payloads.push(ph);
            }
        }
        Ok(SymVal::Enum {
            ty: ty.clone(),
            tag: variant_idx.to_string(),
            payloads,
        })
    }
}

fn conjoin(a: &str, b: &str) -> String {
    if a == "true" {
        b.to_string()
    } else if b == "true" {
        a.to_string()
    } else {
        format!("(and {a} {b})")
    }
}

fn record_trap_checks(
    ctx: &mut ProveCtx,
    desc: String,
    guard: &str,
    trap_checks: Vec<(String, Option<Vec<WatchTarget>>)>,
) {
    for (check, watches) in trap_checks {
        let formula = if guard == "true" {
            check
        } else {
            format!("(=> {guard} {check})")
        };
        ctx.push_obligation_with_watches(desc.clone(), formula, watches);
    }
}

fn root_var_of_expr(expr: &Expr) -> Option<String> {
    match &expr.kind {
        ExprKind::Var(n) => Some(n.clone()),
        ExprKind::Field(base, _) | ExprKind::Index(base, _) => root_var_of_expr(base),
        _ => None,
    }
}

#[derive(Default)]
struct LoopModInfo {
    whole: BTreeSet<String>,
    fields: HashMap<String, BTreeSet<String>>,
    indices_only: BTreeSet<String>,
    field_indices_only: HashMap<String, BTreeSet<String>>,
    rebinds: BTreeSet<String>,
    mut_call_args: Vec<(String, String, usize)>,
    callees: BTreeSet<String>,
    writes_collection: bool,
}

fn is_scalar_copy_type(ty: &Type) -> bool {
    matches!(
        ty,
        Type::I8
            | Type::I16
            | Type::I32
            | Type::I64
            | Type::U8
            | Type::U16
            | Type::U32
            | Type::U64
            | Type::F32
            | Type::F64
            | Type::Bool
            | Type::Str
            | Type::Void
            | Type::Simd(..)
            | Type::Mask(_)
            | Type::Idx(_)
            | Type::Id(_)
    )
}

fn expr_outer_roots(
    expr: &Expr,
    type_info: &TypeInfo,
    shadowed: &HashSet<String>,
    local_aliases: &HashMap<String, HashSet<String>>,
    out: &mut HashSet<String>,
) {
    if is_scalar_copy_type(type_info.expr_type(expr.id)) {
        return;
    }
    match &expr.kind {
        ExprKind::Var(name) => {
            if shadowed.contains(name) {
                if let Some(roots) = local_aliases.get(name) {
                    out.extend(roots.iter().cloned());
                }
            } else {
                out.insert(name.clone());
            }
        }
        ExprKind::Field(base, _) | ExprKind::Unary(_, base) | ExprKind::Try(base) | ExprKind::Old(base) => {
            expr_outer_roots(base, type_info, shadowed, local_aliases, out);
        }
        ExprKind::Index(base, idx) | ExprKind::Binary(_, base, idx) | ExprKind::Pipe(base, idx) => {
            expr_outer_roots(base, type_info, shadowed, local_aliases, out);
            expr_outer_roots(idx, type_info, shadowed, local_aliases, out);
        }
        ExprKind::Slice(base, start, end) => {
            expr_outer_roots(base, type_info, shadowed, local_aliases, out);
            if let Some(s) = start {
                expr_outer_roots(s, type_info, shadowed, local_aliases, out);
            }
            if let Some(e) = end {
                expr_outer_roots(e, type_info, shadowed, local_aliases, out);
            }
        }
        ExprKind::If(c, t, e) => {
            expr_outer_roots(c, type_info, shadowed, local_aliases, out);
            expr_outer_roots(t, type_info, shadowed, local_aliases, out);
            if let Some(el) = e {
                expr_outer_roots(el, type_info, shadowed, local_aliases, out);
            }
        }
        ExprKind::Match(scrut, arms) => {
            expr_outer_roots(scrut, type_info, shadowed, local_aliases, out);
            for arm in arms {
                if let Some(v) = &arm.value {
                    expr_outer_roots(v, type_info, shadowed, local_aliases, out);
                }
            }
        }
        ExprKind::Call(_, _, args) => {
            for a in args {
                expr_outer_roots(&a.expr, type_info, shadowed, local_aliases, out);
            }
        }
        ExprKind::MethodCall(base, _, args) => {
            expr_outer_roots(base, type_info, shadowed, local_aliases, out);
            for a in args {
                expr_outer_roots(&a.expr, type_info, shadowed, local_aliases, out);
            }
        }
        ExprKind::ListLit(items, _) | ExprKind::TupleLit(items) => {
            for it in items {
                expr_outer_roots(it, type_info, shadowed, local_aliases, out);
            }
        }
        ExprKind::StructLit(_, _, fs) => {
            for (_, v) in fs {
                expr_outer_roots(v, type_info, shadowed, local_aliases, out);
            }
        }
        ExprKind::MapLit(entries) => {
            for (k, v) in entries {
                expr_outer_roots(k, type_info, shadowed, local_aliases, out);
                expr_outer_roots(v, type_info, shadowed, local_aliases, out);
            }
        }
        ExprKind::Lock { mutex, value, .. } => {
            expr_outer_roots(mutex, type_info, shadowed, local_aliases, out);
            if let Some(v) = value {
                expr_outer_roots(v, type_info, shadowed, local_aliases, out);
            }
        }
        _ => {}
    }
}

fn mark_mutated_root(
    root: &str,
    whole: bool,
    shadowed: &HashSet<String>,
    local_aliases: &HashMap<String, HashSet<String>>,
    out: &mut LoopModInfo,
) {
    if !shadowed.contains(root) {
        if whole {
            out.whole.insert(root.to_string());
        } else {
            out.indices_only.insert(root.to_string());
        }
    } else if let Some(roots) = local_aliases.get(root) {
        for r in roots {
            if whole {
                out.whole.insert(r.clone());
            } else {
                out.indices_only.insert(r.clone());
            }
        }
    }
}

fn collect_call_effects(
    name: &str,
    receiver: Option<&Expr>,
    args: &[CallArg],
    funcs: &HashMap<&str, &FuncDef>,
    shadowed: &HashSet<String>,
    local_aliases: &HashMap<String, HashSet<String>>,
    out: &mut LoopModInfo,
) {
    let callee = funcs.get(name);
    if callee.is_some() {
        out.callees.insert(name.to_string());
    }
    let inputs = receiver.into_iter().map(|e| (e, false)).chain(args.iter().map(|a| (&a.expr, a.is_mut)));
    for (idx, (expr, explicit_mut)) in inputs.enumerate() {
        let param = callee.and_then(|f| f.params.get(idx));
        if !explicit_mut && !param.is_some_and(|p| p.is_mut) {
            continue;
        }
        let whole_var = matches!(expr.kind, ExprKind::Var(_));
        if !whole_var || param.is_none() {
            out.writes_collection = true;
        }
        if let Some(root) = root_var_of_expr(expr) {
            if !shadowed.contains(&root) {
                out.whole.insert(root.clone());
                if whole_var || matches!(expr.kind, ExprKind::Field(..)) {
                    if param.is_some() {
                        out.mut_call_args.push((root, name.to_string(), idx));
                    } else {
                        out.rebinds.insert(root);
                    }
                }
            } else if let Some(roots) = local_aliases.get(&root) {
                for r in roots {
                    out.whole.insert(r.clone());
                }
            }
        }
    }
}

fn collect_modified_in_expr(
    expr: &Expr,
    funcs: &HashMap<&str, &FuncDef>,
    type_info: &TypeInfo,
    shadowed: &HashSet<String>,
    local_aliases: &HashMap<String, HashSet<String>>,
    out: &mut LoopModInfo,
) {
    match &expr.kind {
        ExprKind::MethodCall(base, method, args) => {
            if let Some(res) = type_info.method_targets.get(&expr.id) {
                collect_call_effects(&res.func_name, res.has_self.then_some(base), args, funcs, shadowed, local_aliases, out);
            } else {
                if matches!(method.as_str(), "push" | "pop" | "extend" | "sort" | "sort_by") {
                    out.writes_collection = true;
                    if let Some(root) = root_var_of_expr(base) {
                        mark_mutated_root(&root, true, shadowed, local_aliases, out);
                    }
                }
                collect_call_effects("", None, args, funcs, shadowed, local_aliases, out);
            }
            collect_modified_in_expr(base, funcs, type_info, shadowed, local_aliases, out);
            for a in args {
                collect_modified_in_expr(&a.expr, funcs, type_info, shadowed, local_aliases, out);
            }
        }
        ExprKind::Call(name, _, args) => {
            collect_call_effects(name, None, args, funcs, shadowed, local_aliases, out);
            for a in args {
                collect_modified_in_expr(&a.expr, funcs, type_info, shadowed, local_aliases, out);
            }
        }
        ExprKind::Field(b, _) | ExprKind::Unary(_, b) | ExprKind::Try(b) | ExprKind::Old(b) => {
            collect_modified_in_expr(b, funcs, type_info, shadowed, local_aliases, out);
        }
        ExprKind::Pipe(a, b) => {
            let target = match &b.kind {
                ExprKind::Call(name, _, args) => Some((name.as_str(), args.as_slice())),
                ExprKind::Var(name) => Some((name.as_str(), &[][..])),
                _ => None,
            };
            if let Some((name, args)) = target {
                if type_info.pipe_as_method.contains(&expr.id) {
                    if let Some(res) = type_info.method_targets.get(&expr.id) {
                        collect_call_effects(&res.func_name, res.has_self.then_some(a), args, funcs, shadowed, local_aliases, out);
                    } else {
                        if matches!(name, "push" | "pop" | "extend" | "sort" | "sort_by") {
                            out.writes_collection = true;
                            if let Some(root) = root_var_of_expr(a) {
                                mark_mutated_root(&root, true, shadowed, local_aliases, out);
                            }
                        }
                        collect_call_effects("", None, args, funcs, shadowed, local_aliases, out);
                    }
                } else {
                    collect_call_effects(name, Some(a), args, funcs, shadowed, local_aliases, out);
                }
                collect_modified_in_expr(a, funcs, type_info, shadowed, local_aliases, out);
                for arg in args {
                    collect_modified_in_expr(&arg.expr, funcs, type_info, shadowed, local_aliases, out);
                }
            } else {
                out.writes_collection = true;
            }
        }
        ExprKind::Index(a, b) | ExprKind::Binary(_, a, b) => {
            collect_modified_in_expr(a, funcs, type_info, shadowed, local_aliases, out);
            collect_modified_in_expr(b, funcs, type_info, shadowed, local_aliases, out);
        }
        ExprKind::If(c, t, e) => {
            collect_modified_in_expr(c, funcs, type_info, shadowed, local_aliases, out);
            collect_modified_in_expr(t, funcs, type_info, shadowed, local_aliases, out);
            if let Some(el) = e {
                collect_modified_in_expr(el, funcs, type_info, shadowed, local_aliases, out);
            }
        }
        ExprKind::Match(scrut, arms) => {
            collect_modified_in_expr(scrut, funcs, type_info, shadowed, local_aliases, out);
            let mut scrut_roots = HashSet::new();
            expr_outer_roots(scrut, type_info, shadowed, local_aliases, &mut scrut_roots);
            for arm in arms {
                let mut arm_shadowed = shadowed.clone();
                let mut arm_aliases = local_aliases.clone();
                if let Pattern::Variant(_, _, binds) = &arm.pattern {
                    for b in binds {
                        if b != "_" {
                            arm_shadowed.insert(b.clone());
                            if !scrut_roots.is_empty() {
                                arm_aliases.insert(b.clone(), scrut_roots.clone());
                            } else {
                                arm_aliases.remove(b);
                            }
                        }
                    }
                }
                collect_modified_vars_inner(&arm.stmts, funcs, type_info, &arm_shadowed, &arm_aliases, out);
                if let Some(v) = &arm.value {
                    collect_modified_in_expr(v, funcs, type_info, &arm_shadowed, &arm_aliases, out);
                }
            }
        }
        ExprKind::Lock { mutex, binding, stmts, value, .. } => {
            collect_modified_in_expr(mutex, funcs, type_info, shadowed, local_aliases, out);
            let mut lock_shadowed = shadowed.clone();
            let mut lock_aliases = local_aliases.clone();
            lock_shadowed.insert(binding.clone());
            lock_aliases.remove(binding);
            collect_modified_vars_inner(stmts, funcs, type_info, &lock_shadowed, &lock_aliases, out);
            if let Some(v) = value {
                collect_modified_in_expr(v, funcs, type_info, &lock_shadowed, &lock_aliases, out);
            }
        }
        ExprKind::ListLit(items, _) | ExprKind::TupleLit(items) => {
            for it in items {
                collect_modified_in_expr(it, funcs, type_info, shadowed, local_aliases, out);
            }
        }
        ExprKind::StructLit(_, _, fs) => {
            for (_, v) in fs {
                collect_modified_in_expr(v, funcs, type_info, shadowed, local_aliases, out);
            }
        }
        ExprKind::Interp(parts) => {
            for part in parts {
                if let InterpPart::Expr(sub) = part {
                    collect_modified_in_expr(sub, funcs, type_info, shadowed, local_aliases, out);
                }
            }
        }
        ExprKind::Quantifier { var, start, end, body, .. } => {
            collect_modified_in_expr(start, funcs, type_info, shadowed, local_aliases, out);
            collect_modified_in_expr(end, funcs, type_info, shadowed, local_aliases, out);
            let mut inner = shadowed.clone();
            let mut inner_aliases = local_aliases.clone();
            inner.insert(var.clone());
            inner_aliases.remove(var);
            collect_modified_in_expr(body, funcs, type_info, &inner, &inner_aliases, out);
        }
        ExprKind::Slice(base, start, end) => {
            for e in std::iter::once(base).chain(start).chain(end) {
                collect_modified_in_expr(e, funcs, type_info, shadowed, local_aliases, out);
            }
        }
        ExprKind::MapLit(entries) => {
            for (key, value) in entries {
                collect_modified_in_expr(key, funcs, type_info, shadowed, local_aliases, out);
                collect_modified_in_expr(value, funcs, type_info, shadowed, local_aliases, out);
            }
        }
        _ => {}
    }
}

fn collect_modified_vars(
    stmts: &[Stmt],
    funcs: &HashMap<&str, &FuncDef>,
    type_info: &TypeInfo,
    outer_shadowed: &HashSet<String>,
    out: &mut LoopModInfo,
) {
    collect_modified_vars_inner(stmts, funcs, type_info, outer_shadowed, &HashMap::new(), out);
}

fn collect_modified_vars_inner(
    stmts: &[Stmt],
    funcs: &HashMap<&str, &FuncDef>,
    type_info: &TypeInfo,
    outer_shadowed: &HashSet<String>,
    outer_aliases: &HashMap<String, HashSet<String>>,
    out: &mut LoopModInfo,
) {
    let mut shadowed = outer_shadowed.clone();
    let mut local_aliases = outer_aliases.clone();
    for s in stmts {
        match &s.kind {
            StmtKind::Let(name, _, _, e) => {
                collect_modified_in_expr(e, funcs, type_info, &shadowed, &local_aliases, out);
                let mut roots = HashSet::new();
                expr_outer_roots(e, type_info, &shadowed, &local_aliases, &mut roots);
                shadowed.insert(name.clone());
                if !roots.is_empty() {
                    local_aliases.insert(name.clone(), roots);
                } else {
                    local_aliases.remove(name);
                }
            }
            StmtKind::LetTuple(binds, _, e) => {
                collect_modified_in_expr(e, funcs, type_info, &shadowed, &local_aliases, out);
                let mut roots = HashSet::new();
                expr_outer_roots(e, type_info, &shadowed, &local_aliases, &mut roots);
                for b in binds {
                    if b.name != "_" {
                        shadowed.insert(b.name.clone());
                        if !roots.is_empty() {
                            local_aliases.insert(b.name.clone(), roots.clone());
                        } else {
                            local_aliases.remove(&b.name);
                        }
                    }
                }
            }
            StmtKind::Assert(e) | StmtKind::Expr(e) => {
                collect_modified_in_expr(e, funcs, type_info, &shadowed, &local_aliases, out);
            }
            StmtKind::Return(Some(e)) => {
                collect_modified_in_expr(e, funcs, type_info, &shadowed, &local_aliases, out);
            }
            StmtKind::Assign(name, e) => {
                if !shadowed.contains(name) {
                    out.rebinds.insert(name.clone());
                    out.whole.insert(name.clone());
                } else {
                    let mut roots = HashSet::new();
                    expr_outer_roots(e, type_info, &shadowed, &local_aliases, &mut roots);
                    if !roots.is_empty() {
                        local_aliases.entry(name.clone()).or_default().extend(roots);
                    }
                }
                collect_modified_in_expr(e, funcs, type_info, &shadowed, &local_aliases, out);
            }
            StmtKind::FieldAssign(base, field, val) => {
                out.writes_collection = true;
                if let ExprKind::Var(root) = &base.kind {
                    if !shadowed.contains(root) {
                        out.fields.entry(root.clone()).or_default().insert(field.clone());
                    } else if let Some(roots) = local_aliases.get(root) {
                        for r in roots {
                            out.whole.insert(r.clone());
                        }
                    }
                } else if let Some(root) = root_var_of_expr(base) {
                    if !shadowed.contains(&root) {
                        out.rebinds.insert(root.clone());
                        out.whole.insert(root);
                    } else if let Some(roots) = local_aliases.get(&root) {
                        for r in roots {
                            out.whole.insert(r.clone());
                        }
                    }
                }
                collect_modified_in_expr(base, funcs, type_info, &shadowed, &local_aliases, out);
                collect_modified_in_expr(val, funcs, type_info, &shadowed, &local_aliases, out);
            }
            StmtKind::IndexAssign(base, idx, val) => {
                out.writes_collection = true;
                if let ExprKind::Var(root) = &base.kind {
                    mark_mutated_root(root, false, &shadowed, &local_aliases, out);
                } else if let ExprKind::Field(inner, field) = &base.kind {
                    if let ExprKind::Var(root) = &inner.kind {
                        if !shadowed.contains(root) {
                            out.field_indices_only.entry(root.clone()).or_default().insert(field.clone());
                        } else if let Some(roots) = local_aliases.get(root) {
                            for r in roots {
                                out.whole.insert(r.clone());
                            }
                        }
                    } else if let Some(root) = root_var_of_expr(base) {
                        mark_mutated_root(&root, true, &shadowed, &local_aliases, out);
                    }
                } else if let Some(root) = root_var_of_expr(base) {
                    mark_mutated_root(&root, true, &shadowed, &local_aliases, out);
                }
                collect_modified_in_expr(base, funcs, type_info, &shadowed, &local_aliases, out);
                collect_modified_in_expr(idx, funcs, type_info, &shadowed, &local_aliases, out);
                collect_modified_in_expr(val, funcs, type_info, &shadowed, &local_aliases, out);
            }
            StmtKind::CompoundAssign(target, _, val) => {
                match target {
                    CompoundTarget::Var(name) => {
                        if !shadowed.contains(name) {
                            out.rebinds.insert(name.clone());
                            out.whole.insert(name.clone());
                        }
                    }
                    CompoundTarget::Field(base, field) => {
                        out.writes_collection = true;
                        if let ExprKind::Var(root) = &base.kind {
                            if !shadowed.contains(root) {
                                out.fields.entry(root.clone()).or_default().insert(field.clone());
                            } else if let Some(roots) = local_aliases.get(root) {
                                for r in roots {
                                    out.whole.insert(r.clone());
                                }
                            }
                        } else if let Some(root) = root_var_of_expr(base) {
                            if !shadowed.contains(&root) {
                                out.rebinds.insert(root.clone());
                                out.whole.insert(root);
                            } else if let Some(roots) = local_aliases.get(&root) {
                                for r in roots {
                                    out.whole.insert(r.clone());
                                }
                            }
                        }
                        collect_modified_in_expr(base, funcs, type_info, &shadowed, &local_aliases, out);
                    }
                    CompoundTarget::Index(base, idx) => {
                        out.writes_collection = true;
                        if let ExprKind::Var(root) = &base.kind {
                            mark_mutated_root(root, false, &shadowed, &local_aliases, out);
                        } else if let ExprKind::Field(inner, field) = &base.kind {
                            if let ExprKind::Var(root) = &inner.kind {
                                if !shadowed.contains(root) {
                                    out.field_indices_only.entry(root.clone()).or_default().insert(field.clone());
                                } else if let Some(roots) = local_aliases.get(root) {
                                    for r in roots {
                                        out.whole.insert(r.clone());
                                    }
                                }
                            } else if let Some(root) = root_var_of_expr(base) {
                                mark_mutated_root(&root, true, &shadowed, &local_aliases, out);
                            }
                        } else if let Some(root) = root_var_of_expr(base) {
                            mark_mutated_root(&root, true, &shadowed, &local_aliases, out);
                        }
                        collect_modified_in_expr(base, funcs, type_info, &shadowed, &local_aliases, out);
                        collect_modified_in_expr(idx, funcs, type_info, &shadowed, &local_aliases, out);
                    }
                }
                collect_modified_in_expr(val, funcs, type_info, &shadowed, &local_aliases, out);
            }
            StmtKind::If(c, t, e) => {
                collect_modified_in_expr(c, funcs, type_info, &shadowed, &local_aliases, out);
                collect_modified_vars_inner(t, funcs, type_info, &shadowed, &local_aliases, out);
                collect_modified_vars_inner(e, funcs, type_info, &shadowed, &local_aliases, out);
            }
            StmtKind::While(c, _, b) => {
                collect_modified_in_expr(c, funcs, type_info, &shadowed, &local_aliases, out);
                collect_modified_vars_inner(b, funcs, type_info, &shadowed, &local_aliases, out);
            }
            StmtKind::WhileLet { pat, expr, body } => {
                collect_modified_in_expr(expr, funcs, type_info, &shadowed, &local_aliases, out);
                let mut scrut_roots = HashSet::new();
                expr_outer_roots(expr, type_info, &shadowed, &local_aliases, &mut scrut_roots);
                let mut inner = shadowed.clone();
                let mut inner_aliases = local_aliases.clone();
                if let Pattern::Variant(_, _, binds) = pat {
                    for b in binds {
                        if b != "_" {
                            inner.insert(b.clone());
                            if !scrut_roots.is_empty() {
                                inner_aliases.insert(b.clone(), scrut_roots.clone());
                            } else {
                                inner_aliases.remove(b);
                            }
                        }
                    }
                }
                collect_modified_vars_inner(body, funcs, type_info, &inner, &inner_aliases, out);
            }
            StmtKind::For(var, it, invs, b) => {
                collect_modified_in_expr(it, funcs, type_info, &shadowed, &local_aliases, out);
                let mut it_roots = HashSet::new();
                expr_outer_roots(it, type_info, &shadowed, &local_aliases, &mut it_roots);
                let mut inner = shadowed.clone();
                let mut inner_aliases = local_aliases.clone();
                inner.insert(var.clone());
                if !it_roots.is_empty() {
                    inner_aliases.insert(var.clone(), it_roots);
                } else {
                    inner_aliases.remove(var);
                }
                for inv in invs {
                    collect_modified_in_expr(inv, funcs, type_info, &inner, &inner_aliases, out);
                }
                collect_modified_vars_inner(b, funcs, type_info, &inner, &inner_aliases, out);
            }
            StmtKind::ForRange(var, st, en, _, _, b) => {
                collect_modified_in_expr(st, funcs, type_info, &shadowed, &local_aliases, out);
                collect_modified_in_expr(en, funcs, type_info, &shadowed, &local_aliases, out);
                let mut inner = shadowed.clone();
                let mut inner_aliases = local_aliases.clone();
                inner.insert(var.clone());
                inner_aliases.remove(var);
                collect_modified_vars_inner(b, funcs, type_info, &inner, &inner_aliases, out);
            }
            StmtKind::Spawn(name, args) => {
                collect_call_effects(name, None, args, funcs, &shadowed, &local_aliases, out);
                for arg in args {
                    collect_modified_in_expr(&arg.expr, funcs, type_info, &shadowed, &local_aliases, out);
                }
            }
            StmtKind::Arena(b) | StmtKind::Scope(b) | StmtKind::Defer(b) | StmtKind::Block(b) => {
                collect_modified_vars_inner(b, funcs, type_info, &shadowed, &local_aliases, out);
            }
            StmtKind::Handle(_, provider, b) => {
                collect_modified_in_expr(provider, funcs, type_info, &shadowed, &local_aliases, out);
                collect_modified_vars_inner(b, funcs, type_info, &shadowed, &local_aliases, out);
            }
            StmtKind::Lock { mutex, binding, body, .. } => {
                collect_modified_in_expr(mutex, funcs, type_info, &shadowed, &local_aliases, out);
                let mut inner = shadowed.clone();
                let mut inner_aliases = local_aliases.clone();
                inner.insert(binding.clone());
                inner_aliases.remove(binding);
                collect_modified_vars_inner(body, funcs, type_info, &inner, &inner_aliases, out);
            }
            StmtKind::Match(scrut, arms) => {
                collect_modified_in_expr(scrut, funcs, type_info, &shadowed, &local_aliases, out);
                let mut scrut_roots = HashSet::new();
                expr_outer_roots(scrut, type_info, &shadowed, &local_aliases, &mut scrut_roots);
                for arm in arms {
                    let mut arm_shadowed = shadowed.clone();
                    let mut arm_aliases = local_aliases.clone();
                    if let Pattern::Variant(_, _, binds) = &arm.pattern {
                        for b in binds {
                            if b != "_" {
                                arm_shadowed.insert(b.clone());
                                if !scrut_roots.is_empty() {
                                    arm_aliases.insert(b.clone(), scrut_roots.clone());
                                } else {
                                    arm_aliases.remove(b);
                                }
                            }
                        }
                    }
                    collect_modified_vars_inner(&arm.body, funcs, type_info, &arm_shadowed, &arm_aliases, out);
                }
            }
            _ => {}
        }
    }
}

fn check_loop_mutations_covered(
    arr_mark: usize,
    len_mark: usize,
    pre_env: &SymEnv,
    _modified: &[String],
    mods: &LoopModInfo,
    synced_slots: &BTreeMap<usize, Type>,
    ctx: &ProveCtx,
    line: usize,
) -> Result<(), String> {
    if ctx.array_mutations.len() == arr_mark && ctx.array_len_mutations.len() == len_mark {
        return Ok(());
    }
    for frame in &pre_env.frames {
        for (name, val) in frame {
            let mut slots = Vec::new();
            collect_array_slots(val, &mut Vec::new(), &mut slots);
            for (path, ty, origins) in slots {
                let slot_synced = origins.len() == 1
                    && origins
                        .iter()
                        .all(|o| matches!(o, AliasOrigin::Fresh(id) if synced_slots.contains_key(id)));
                let field_whole = matches!(
                    path.first(),
                    Some(AccessSeg::Field(f)) if mods.fields.get(name).is_some_and(|fs| fs.contains(f))
                );
                let field_idx = path.len() == 1
                    && matches!(
                        path.first(),
                        Some(AccessSeg::Field(f)) if mods.field_indices_only.get(name).is_some_and(|fs| fs.contains(f))
                    );
                let len_covered = mods.whole.contains(name) || field_whole || slot_synced;
                let data_covered = len_covered || mods.indices_only.contains(name) || field_idx;
                if !len_covered
                    && ctx.array_len_mutations.len() != len_mark
                    && ctx.array_len_mutations[len_mark..]
                        .iter()
                        .any(|(other_ty, other_origins)| origins_may_alias(origins, ty, other_origins, other_ty))
                {
                    return Err(format!(
                        "proof_unsupported: loop at line {line} resizes `{name}` through an untracked alias"
                    ));
                }
                if !data_covered
                    && ctx.array_mutations.len() != arr_mark
                    && ctx.array_mutations[arr_mark..]
                        .iter()
                        .any(|(other_ty, other_origins)| origins_may_alias(origins, ty, other_origins, other_ty))
                {
                    return Err(format!(
                        "proof_unsupported: loop at line {line} mutates `{name}` through an untracked alias"
                    ));
                }
            }
        }
    }
    Ok(())
}

fn fn_modifications(func: &FuncDef, ctx: &ProveCtx) -> LoopModInfo {
    let mut mods = LoopModInfo::default();
    collect_modified_vars(&func.body, ctx.funcs, ctx.type_info, &HashSet::new(), &mut mods);
    mods
}

fn fn_rebinds_param(
    func: &FuncDef,
    param_idx: usize,
    ctx: &ProveCtx,
    visited: &mut HashSet<(String, usize)>,
) -> bool {
    let Some(param) = func.params.get(param_idx) else { return true };
    if param.name == "_" {
        return false;
    }
    if func.extern_c.is_some() {
        return true;
    }
    if !visited.insert((func.name.clone(), param_idx)) {
        return false;
    }
    let mods = fn_modifications(func, ctx);
    mods.rebinds.contains(&param.name)
        || mods.fields.contains_key(&param.name)
        || mods.mut_call_args.iter().any(|(arg, callee, idx)| {
            arg == &param.name && ctx.funcs.get(callee.as_str()).is_none_or(|f| fn_rebinds_param(f, *idx, ctx, visited))
        })
}

fn fn_mutates_collections(func: &FuncDef, ctx: &ProveCtx, visited: &mut HashSet<String>) -> bool {
    if func.extern_c.is_some() {
        return true;
    }
    if !visited.insert(func.name.clone()) {
        return false;
    }
    let mods = fn_modifications(func, ctx);
    mods.writes_collection || mods.callees.iter().any(|name| {
        ctx.funcs.get(name.as_str()).is_none_or(|callee| fn_mutates_collections(callee, ctx, visited))
    })
}

fn val_all_arena_id_exact(val: &SymVal, id: usize, in_inv_struct: bool, ctx: &ProveCtx) -> bool {
    match val {
        SymVal::Array { origins, .. } => {
            if origins.contains(&AliasOrigin::Fresh(id)) {
                !in_inv_struct && origins.len() == 1
            } else {
                true
            }
        }
        SymVal::Struct(sname, fields) => {
            let has_inv = in_inv_struct
                || ctx.structs.get(sname.as_str()).is_some_and(|sd| !sd.invariants.is_empty());
            fields.values().all(|fv| val_all_arena_id_exact(fv, id, has_inv, ctx))
        }
        SymVal::Tuple(elems) => elems.iter().all(|ev| val_all_arena_id_exact(ev, id, in_inv_struct, ctx)),
        SymVal::Enum { payloads, .. } => payloads
            .iter()
            .all(|p| p.iter().all(|fv| val_all_arena_id_exact(fv, id, in_inv_struct, ctx))),
        _ => true,
    }
}

fn can_sync_arena_slot(env: &SymEnv, id: usize, ctx: &ProveCtx) -> bool {
    env.frames
        .iter()
        .all(|frame| frame.values().all(|v| val_all_arena_id_exact(v, id, false, ctx)))
}

fn sync_arena_slot_in_val(val: &mut SymVal, id: usize, new_data: &SymArrayData, new_len: &str) {
    match val {
        SymVal::Array { data, len, origins, .. } => {
            if origins.len() == 1 && origins.contains(&AliasOrigin::Fresh(id)) {
                *data = new_data.clone();
                *len = new_len.to_string();
            }
        }
        SymVal::Struct(_, fields) => {
            for fv in fields.values_mut() {
                sync_arena_slot_in_val(fv, id, new_data, new_len);
            }
        }
        SymVal::Tuple(elems) => {
            for ev in elems {
                sync_arena_slot_in_val(ev, id, new_data, new_len);
            }
        }
        SymVal::Enum { payloads, .. } => {
            for p in payloads {
                for fv in p {
                    sync_arena_slot_in_val(fv, id, new_data, new_len);
                }
            }
        }
        _ => {}
    }
}

fn sync_arena_slot_in_env(env: &mut SymEnv, id: usize, new_data: &SymArrayData, new_len: &str) {
    for frame in &mut env.frames {
        for val in frame.values_mut() {
            sync_arena_slot_in_val(val, id, new_data, new_len);
        }
    }
}

fn val_uses_any_arena_slot(val: &SymVal, slot_ids: &BTreeMap<usize, Type>) -> bool {
    match val {
        SymVal::Array { origins, .. } => origins.iter().any(|o| match o {
            AliasOrigin::Fresh(id) => slot_ids.contains_key(id),
            _ => false,
        }),
        SymVal::Struct(_, fields) => fields.values().any(|fv| val_uses_any_arena_slot(fv, slot_ids)),
        SymVal::Tuple(elems) => elems.iter().any(|ev| val_uses_any_arena_slot(ev, slot_ids)),
        SymVal::Enum { payloads, .. } => payloads
            .iter()
            .any(|p| p.iter().any(|fv| val_uses_any_arena_slot(fv, slot_ids))),
        _ => false,
    }
}

fn havoc_loop_env(
    tag_prefix: &str,
    modified: &[String],
    mods: &LoopModInfo,
    base_env: &SymEnv,
    target_env: &mut SymEnv,
    ctx: &mut ProveCtx,
) -> Result<BTreeMap<usize, Type>, String> {
    let mut synced_slots: BTreeMap<usize, Type> = BTreeMap::new();
    for v in modified {
        if !mods.rebinds.contains(v) {
            if let Some(SymVal::Array { elem_ty, origins, .. }) = base_env.get(v) {
                if let Some(slot_id) = ProveCtx::exact_arena_slot(origins, &ctx.arena_slots) {
                    if can_sync_arena_slot(base_env, slot_id, ctx) {
                        synced_slots.entry(slot_id).or_insert_with(|| elem_ty.clone());
                    }
                }
            }
        }
    }
    for (&slot_id, elem_ty) in &synced_slots {
        let cap = ctx.arena_slots.get(&slot_id).cloned().unwrap_or_else(|| "0".to_string());
        let mut origins = BTreeSet::new();
        origins.insert(AliasOrigin::Fresh(slot_id));
        ctx.array_mutations.push((elem_ty.clone(), origins));
        let (fresh_data, fresh_len) =
            ctx.havoc_arena_slot(&format!("{tag_prefix}$slot${slot_id}"), elem_ty, &cap)?;
        sync_arena_slot_in_env(target_env, slot_id, &fresh_data, &fresh_len);
    }
    for v in modified {
        if !mods.rebinds.contains(v) {
            if let Some(SymVal::Array { origins, .. }) = base_env.get(v) {
                if ProveCtx::exact_arena_slot(origins, &ctx.arena_slots)
                    .is_some_and(|id| synced_slots.contains_key(&id))
                {
                    continue;
                }
            }
        }
        let cur = target_env.get(v).unwrap().clone();
        let fresh = havoc_var(tag_prefix, v, &cur, mods, base_env, ctx)?;
        target_env.assign(v, fresh)?;
    }
    Ok(synced_slots)
}

fn merge_loop_exit_env(
    env: &mut SymEnv,
    pre_env: &SymEnv,
    exit_env: &SymEnv,
    non_empty: &str,
    modified: &[String],
    synced_slots: &BTreeMap<usize, Type>,
) -> Result<(), String> {
    let mod_set: HashSet<&str> = modified.iter().map(String::as_str).collect();
    for i in 0..env.frames.len().min(pre_env.frames.len()).min(exit_env.frames.len()) {
        let keys: Vec<String> = pre_env.frames[i].keys().cloned().collect();
        for k in keys {
            let pre_v = &pre_env.frames[i][&k];
            if mod_set.contains(k.as_str()) || val_uses_any_arena_slot(pre_v, synced_slots) {
                if let Some(exit_v) = exit_env.frames[i].get(&k) {
                    let merged = SymVal::ite(non_empty, exit_v, pre_v)?;
                    env.frames[i].insert(k, merged);
                }
            }
        }
    }
    Ok(())
}

fn havoc_var(
    tag_prefix: &str,
    name: &str,
    cur: &SymVal,
    mods: &LoopModInfo,
    env: &SymEnv,
    ctx: &mut ProveCtx,
) -> Result<SymVal, String> {
    ctx.record_array_mutations(cur);
    if mods.whole.contains(name) {
        let ty = cur.to_type();
        let mut fresh = ctx.declare_sym(&format!("{tag_prefix}$v${name}"), &ty, true);
        absorb_env_array_origins(&mut fresh, env);
        return Ok(fresh);
    }
    if mods.indices_only.contains(name) {
        if let SymVal::Array { len, elem_ty, origins, .. } = cur {
            let new_data = ctx.declare_array_data(&format!("{tag_prefix}$v${name}"), len, elem_ty)?;
            return Ok(SymVal::Array {
                data: new_data,
                len: len.clone(),
                elem_ty: elem_ty.clone(),
                origins: origins.clone(),
            });
        }
        if let SymVal::FixedArray { len, elem_ty, .. } = cur {
            let new_data = ctx.declare_array_data(&format!("{tag_prefix}$v${name}"), &len.to_string(), elem_ty)?;
            return Ok(SymVal::FixedArray {
                data: new_data,
                len: *len,
                elem_ty: elem_ty.clone(),
            });
        }
        let ty = cur.to_type();
        let mut fresh = ctx.declare_sym(&format!("{tag_prefix}$v${name}"), &ty, true);
        preserve_array_origins(&mut fresh, cur);
        return Ok(fresh);
    }
    let has_fields = mods.fields.contains_key(name);
    let has_field_idx = mods.field_indices_only.contains_key(name);
    if has_fields || has_field_idx {
        if let SymVal::Struct(sname, cur_fields) = cur {
            let mut next_fields = cur_fields.clone();
            if let Some(fi_set) = mods.field_indices_only.get(name) {
                for fname in fi_set {
                    if let Some(SymVal::Array { len, elem_ty, origins, .. }) = cur_fields.get(fname) {
                        let new_data = ctx.declare_array_data(&format!("{tag_prefix}$v${name}$f${fname}"), len, elem_ty)?;
                        next_fields.insert(
                            fname.clone(),
                            SymVal::Array {
                                data: new_data,
                                len: len.clone(),
                                elem_ty: elem_ty.clone(),
                                origins: origins.clone(),
                            },
                        );
                    } else if let Some(SymVal::FixedArray { len, elem_ty, .. }) = cur_fields.get(fname) {
                        let new_data = ctx.declare_array_data(&format!("{tag_prefix}$v${name}$f${fname}"), &len.to_string(), elem_ty)?;
                        next_fields.insert(
                            fname.clone(),
                            SymVal::FixedArray {
                                data: new_data,
                                len: *len,
                                elem_ty: elem_ty.clone(),
                            },
                        );
                    }
                }
            }
            if let Some(mfields) = mods.fields.get(name) {
                for fname in mfields {
                    if let Some(fval) = cur_fields.get(fname) {
                        let fty = fval.to_type();
                        let mut fresh = ctx.declare_sym(&format!("{tag_prefix}$v${name}$f${fname}"), &fty, true);
                        absorb_env_array_origins(&mut fresh, env);
                        next_fields.insert(fname.clone(), fresh);
                    }
                }
            }
            return Ok(SymVal::Struct(sname.clone(), next_fields));
        }
        let ty = cur.to_type();
        let mut fresh = ctx.declare_sym(&format!("{tag_prefix}$v${name}"), &ty, true);
        absorb_env_array_origins(&mut fresh, env);
        return Ok(fresh);
    }
    Ok(cur.clone())
}

fn expr_has_loop_invariants(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Match(scrut, arms) => {
            expr_has_loop_invariants(scrut)
                || arms.iter().any(|arm| {
                    has_loop_invariants(&arm.stmts)
                        || arm.value.as_ref().is_some_and(|e| expr_has_loop_invariants(e))
                })
        }
        ExprKind::If(c, t, e) => {
            expr_has_loop_invariants(c)
                || expr_has_loop_invariants(t)
                || e.as_ref().is_some_and(|x| expr_has_loop_invariants(x))
        }
        ExprKind::Binary(_, l, r) | ExprKind::Pipe(l, r) | ExprKind::Index(l, r) => {
            expr_has_loop_invariants(l) || expr_has_loop_invariants(r)
        }
        ExprKind::Unary(_, x) | ExprKind::Field(x, _) | ExprKind::Try(x) | ExprKind::Old(x) => {
            expr_has_loop_invariants(x)
        }
        ExprKind::Slice(b, lo, hi) => {
            expr_has_loop_invariants(b)
                || lo.as_ref().is_some_and(|e| expr_has_loop_invariants(e))
                || hi.as_ref().is_some_and(|e| expr_has_loop_invariants(e))
        }
        ExprKind::Call(_, _, args) => args.iter().any(|a| expr_has_loop_invariants(&a.expr)),
        ExprKind::MethodCall(b, _, args) => {
            expr_has_loop_invariants(b) || args.iter().any(|a| expr_has_loop_invariants(&a.expr))
        }
        ExprKind::StructLit(_, _, fields) => fields.iter().any(|(_, v)| expr_has_loop_invariants(v)),
        ExprKind::ListLit(items, _) | ExprKind::TupleLit(items) => items.iter().any(expr_has_loop_invariants),
        ExprKind::MapLit(pairs) => pairs
            .iter()
            .any(|(k, v)| expr_has_loop_invariants(k) || expr_has_loop_invariants(v)),
        ExprKind::Interp(parts) => parts.iter().any(|p| match p {
            InterpPart::Expr(e) => expr_has_loop_invariants(e),
            InterpPart::Text(_) => false,
        }),
        ExprKind::Lambda(_, body) => expr_has_loop_invariants(body),
        _ => false,
    }
}

fn has_loop_invariants(stmts: &[Stmt]) -> bool {
    for s in stmts {
        match &s.kind {
            StmtKind::While(cond, invs, body) => {
                if !invs.is_empty() || expr_has_loop_invariants(cond) || has_loop_invariants(body) {
                    return true;
                }
            }
            StmtKind::ForRange(_, lo, hi, _, invs, body) => {
                if !invs.is_empty()
                    || expr_has_loop_invariants(lo)
                    || expr_has_loop_invariants(hi)
                    || has_loop_invariants(body)
                {
                    return true;
                }
            }
            StmtKind::For(_, iter, invs, body) => {
                if !invs.is_empty() || expr_has_loop_invariants(iter) || has_loop_invariants(body) {
                    return true;
                }
            }
            StmtKind::WhileLet { expr, body, .. } => {
                if expr_has_loop_invariants(expr) || has_loop_invariants(body) {
                    return true;
                }
            }
            StmtKind::If(cond, t, e) => {
                if expr_has_loop_invariants(cond) || has_loop_invariants(t) || has_loop_invariants(e) {
                    return true;
                }
            }
            StmtKind::Block(b)
            | StmtKind::Arena(b)
            | StmtKind::Scope(b)
            | StmtKind::Defer(b)
            | StmtKind::Lock { body: b, .. } => {
                if has_loop_invariants(b) {
                    return true;
                }
            }
            StmtKind::Handle(_, provider, b) => {
                if expr_has_loop_invariants(provider) || has_loop_invariants(b) {
                    return true;
                }
            }
            StmtKind::Match(scrut, arms) => {
                if expr_has_loop_invariants(scrut) || arms.iter().any(|a| has_loop_invariants(&a.body)) {
                    return true;
                }
            }
            StmtKind::Let(_, _, _, e)
            | StmtKind::ScopedLet(_, _, _, e)
            | StmtKind::LetTuple(_, _, e)
            | StmtKind::Assign(_, e)
            | StmtKind::Expr(e)
            | StmtKind::Assert(e)
            | StmtKind::Return(Some(e)) => {
                if expr_has_loop_invariants(e) {
                    return true;
                }
            }
            StmtKind::FieldAssign(b, _, v) => {
                if expr_has_loop_invariants(b) || expr_has_loop_invariants(v) {
                    return true;
                }
            }
            StmtKind::IndexAssign(b, i, v) => {
                if expr_has_loop_invariants(b) || expr_has_loop_invariants(i) || expr_has_loop_invariants(v) {
                    return true;
                }
            }
            StmtKind::CompoundAssign(_, _, rhs) => {
                if expr_has_loop_invariants(rhs) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn body_has_local_invariant_work(
    stmts: &[Stmt],
    structs: &HashMap<&str, &StructDef>,
    enums: &HashMap<&str, &EnumDef>,
    type_info: &TypeInfo,
) -> bool {
    stmts
        .iter()
        .any(|s| stmt_has_local_invariant_work(s, structs, enums, type_info))
}

fn type_directly_has_invariant(ty: &Type, structs: &HashMap<&str, &StructDef>) -> bool {
    matches!(
        ty,
        Type::Struct(name) if structs.get(name.as_str()).is_some_and(|sd| !sd.invariants.is_empty())
    )
}

fn place_has_direct_invariant(
    expr: &Expr,
    structs: &HashMap<&str, &StructDef>,
    type_info: &TypeInfo,
) -> bool {
    if type_directly_has_invariant(type_info.expr_type(expr.id), structs) {
        return true;
    }
    match &expr.kind {
        ExprKind::Field(base, _) | ExprKind::Index(base, _) => {
            place_has_direct_invariant(base, structs, type_info)
        }
        _ => false,
    }
}

fn place_ancestor_has_direct_invariant(
    expr: &Expr,
    structs: &HashMap<&str, &StructDef>,
    type_info: &TypeInfo,
) -> bool {
    match &expr.kind {
        ExprKind::Field(base, _) | ExprKind::Index(base, _) => {
            place_has_direct_invariant(base, structs, type_info)
        }
        _ => false,
    }
}

fn is_mutating_builtin_method(method: &str) -> bool {
    matches!(
        method,
        "push"
            | "pop"
            | "extend"
            | "insert"
            | "remove"
            | "clear"
            | "reverse"
            | "sort"
            | "sort_by"
            | "truncate"
            | "swap_remove"
            | "retain"
            | "drain"
            | "append"
            | "push_str"
            | "push_byte"
    )
}

fn expr_has_local_invariant_work(
    expr: &Expr,
    structs: &HashMap<&str, &StructDef>,
    enums: &HashMap<&str, &EnumDef>,
    type_info: &TypeInfo,
) -> bool {
    match &expr.kind {
        ExprKind::StructLit(_, _, fields) => {
            type_directly_has_invariant(type_info.expr_type(expr.id), structs)
                || fields
                    .iter()
                    .any(|(_, v)| expr_has_local_invariant_work(v, structs, enums, type_info))
        }
        ExprKind::ListLit(items, _) | ExprKind::TupleLit(items) => items
            .iter()
            .any(|item| expr_has_local_invariant_work(item, structs, enums, type_info)),
        ExprKind::MapLit(pairs) => pairs.iter().any(|(k, v)| {
            expr_has_local_invariant_work(k, structs, enums, type_info)
                || expr_has_local_invariant_work(v, structs, enums, type_info)
        }),
        ExprKind::Call(_, _, args) => args.iter().any(|a| {
            (a.is_mut && place_ancestor_has_direct_invariant(&a.expr, structs, type_info))
                || expr_has_local_invariant_work(&a.expr, structs, enums, type_info)
        }),
        ExprKind::MethodCall(base, method, args) => {
            expr_has_local_invariant_work(base, structs, enums, type_info)
                || args.iter().any(|a| {
                    (a.is_mut && place_ancestor_has_direct_invariant(&a.expr, structs, type_info))
                        || expr_has_local_invariant_work(&a.expr, structs, enums, type_info)
                })
                || (is_mutating_builtin_method(method) && place_has_direct_invariant(base, structs, type_info))
                || (type_info.method_targets.contains_key(&expr.id)
                    && place_ancestor_has_direct_invariant(base, structs, type_info))
        }
        ExprKind::Pipe(lhs, rhs) => {
            let pipe_mutates = if type_info.pipe_as_method.contains(&expr.id) {
                let mname = match &rhs.kind {
                    ExprKind::Call(n, _, _) | ExprKind::Var(n) => Some(n.as_str()),
                    _ => None,
                };
                mname.is_some_and(|m| {
                    (is_mutating_builtin_method(m) && place_has_direct_invariant(lhs, structs, type_info))
                        || (type_info.method_targets.contains_key(&expr.id)
                            && place_ancestor_has_direct_invariant(lhs, structs, type_info))
                })
            } else {
                false
            };
            pipe_mutates
                || expr_has_local_invariant_work(lhs, structs, enums, type_info)
                || expr_has_local_invariant_work(rhs, structs, enums, type_info)
        }
        ExprKind::Binary(_, l, r) => {
            expr_has_local_invariant_work(l, structs, enums, type_info)
                || expr_has_local_invariant_work(r, structs, enums, type_info)
        }
        ExprKind::Unary(_, inner) | ExprKind::Field(inner, _) | ExprKind::Try(inner) | ExprKind::Old(inner) => {
            expr_has_local_invariant_work(inner, structs, enums, type_info)
        }
        ExprKind::Index(base, idx) => {
            expr_has_local_invariant_work(base, structs, enums, type_info)
                || expr_has_local_invariant_work(idx, structs, enums, type_info)
        }
        ExprKind::Slice(base, lo, hi) => {
            expr_has_local_invariant_work(base, structs, enums, type_info)
                || lo.as_ref().is_some_and(|e| expr_has_local_invariant_work(e, structs, enums, type_info))
                || hi.as_ref().is_some_and(|e| expr_has_local_invariant_work(e, structs, enums, type_info))
        }
        ExprKind::If(cond, then_e, else_e) => {
            expr_has_local_invariant_work(cond, structs, enums, type_info)
                || expr_has_local_invariant_work(then_e, structs, enums, type_info)
                || else_e.as_ref().is_some_and(|e| expr_has_local_invariant_work(e, structs, enums, type_info))
        }
        ExprKind::Match(scrut, arms) => {
            expr_has_local_invariant_work(scrut, structs, enums, type_info)
                || arms.iter().any(|arm| {
                    body_has_local_invariant_work(&arm.stmts, structs, enums, type_info)
                        || arm
                            .value
                            .as_ref()
                            .is_some_and(|v| expr_has_local_invariant_work(v, structs, enums, type_info))
                })
        }
        ExprKind::Interp(parts) => parts.iter().any(|part| match part {
            InterpPart::Expr(sub) => expr_has_local_invariant_work(sub, structs, enums, type_info),
            _ => false,
        }),
        ExprKind::Quantifier { start, end, body, .. } => {
            expr_has_local_invariant_work(start, structs, enums, type_info)
                || expr_has_local_invariant_work(end, structs, enums, type_info)
                || expr_has_local_invariant_work(body, structs, enums, type_info)
        }
        ExprKind::Lambda(_, body) => expr_has_local_invariant_work(body, structs, enums, type_info),
        ExprKind::Lock { mutex, stmts, value, .. } => {
            expr_has_local_invariant_work(mutex, structs, enums, type_info)
                || body_has_local_invariant_work(stmts, structs, enums, type_info)
                || value
                    .as_ref()
                    .is_some_and(|v| expr_has_local_invariant_work(v, structs, enums, type_info))
        }
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::RawStr(_, _)
        | ExprKind::Var(_)
        | ExprKind::TypeRef(_, _) => false,
    }
}

fn stmt_has_local_invariant_work(
    stmt: &Stmt,
    structs: &HashMap<&str, &StructDef>,
    enums: &HashMap<&str, &EnumDef>,
    type_info: &TypeInfo,
) -> bool {
    match &stmt.kind {
        StmtKind::Let(_, _, _, e)
        | StmtKind::ScopedLet(_, _, _, e)
        | StmtKind::LetTuple(_, _, e)
        | StmtKind::Assign(_, e)
        | StmtKind::Expr(e)
        | StmtKind::Assert(e) => expr_has_local_invariant_work(e, structs, enums, type_info),
        StmtKind::FieldAssign(base, _, val) => {
            place_has_direct_invariant(base, structs, type_info)
                || expr_has_local_invariant_work(base, structs, enums, type_info)
                || expr_has_local_invariant_work(val, structs, enums, type_info)
        }
        StmtKind::IndexAssign(base, idx, val) => {
            place_has_direct_invariant(base, structs, type_info)
                || expr_has_local_invariant_work(base, structs, enums, type_info)
                || expr_has_local_invariant_work(idx, structs, enums, type_info)
                || expr_has_local_invariant_work(val, structs, enums, type_info)
        }
        StmtKind::CompoundAssign(target, _, rhs) => {
            let target_work = match target {
                CompoundTarget::Var(_) => false,
                CompoundTarget::Field(base, _) => {
                    place_has_direct_invariant(base, structs, type_info)
                        || expr_has_local_invariant_work(base, structs, enums, type_info)
                }
                CompoundTarget::Index(base, idx) => {
                    place_has_direct_invariant(base, structs, type_info)
                        || expr_has_local_invariant_work(base, structs, enums, type_info)
                        || expr_has_local_invariant_work(idx, structs, enums, type_info)
                }
            };
            target_work || expr_has_local_invariant_work(rhs, structs, enums, type_info)
        }
        StmtKind::Return(Some(e)) => expr_has_local_invariant_work(e, structs, enums, type_info),
        StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => false,
        StmtKind::If(cond, t, e) => {
            expr_has_local_invariant_work(cond, structs, enums, type_info)
                || body_has_local_invariant_work(t, structs, enums, type_info)
                || body_has_local_invariant_work(e, structs, enums, type_info)
        }
        StmtKind::While(cond, invariants, body) => {
            !invariants.is_empty()
                || expr_has_local_invariant_work(cond, structs, enums, type_info)
                || body_has_local_invariant_work(body, structs, enums, type_info)
        }
        StmtKind::Block(body)
        | StmtKind::Arena(body)
        | StmtKind::Scope(body)
        | StmtKind::Defer(body) => body_has_local_invariant_work(body, structs, enums, type_info),
        StmtKind::WhileLet { expr, body, .. } => {
            expr_has_local_invariant_work(expr, structs, enums, type_info)
                || body_has_local_invariant_work(body, structs, enums, type_info)
        }
        StmtKind::For(_, iter, invariants, body) => {
            !invariants.is_empty()
                || expr_has_local_invariant_work(iter, structs, enums, type_info)
                || body_has_local_invariant_work(body, structs, enums, type_info)
        }
        StmtKind::ForRange(_, start, end, _, invariants, body) => {
            !invariants.is_empty()
                || expr_has_local_invariant_work(start, structs, enums, type_info)
                || expr_has_local_invariant_work(end, structs, enums, type_info)
                || body_has_local_invariant_work(body, structs, enums, type_info)
        }
        StmtKind::Match(scrut, arms) => {
            expr_has_local_invariant_work(scrut, structs, enums, type_info)
                || arms
                    .iter()
                    .any(|a| body_has_local_invariant_work(&a.body, structs, enums, type_info))
        }
        StmtKind::Lock { mutex, body, .. } => {
            expr_has_local_invariant_work(mutex, structs, enums, type_info)
                || body_has_local_invariant_work(body, structs, enums, type_info)
        }
        StmtKind::Handle(_, expr, body) => {
            expr_has_local_invariant_work(expr, structs, enums, type_info)
                || body_has_local_invariant_work(body, structs, enums, type_info)
        }
        StmtKind::Spawn(_, args) => args.iter().any(|a| {
            (a.is_mut && place_ancestor_has_direct_invariant(&a.expr, structs, type_info))
                || expr_has_local_invariant_work(&a.expr, structs, enums, type_info)
        }),
    }
}

fn type_has_struct_invariant(
    ty: &Type,
    structs: &HashMap<&str, &StructDef>,
    enums: &HashMap<&str, &EnumDef>,
) -> bool {
    fn inner(
        ty: &Type,
        structs: &HashMap<&str, &StructDef>,
        enums: &HashMap<&str, &EnumDef>,
        visited: &mut HashSet<String>,
    ) -> bool {
        match ty {
            Type::Struct(name) => {
                let key = format!("S:{name}");
                if !visited.insert(key.clone()) {
                    return false;
                }
                let res = structs.get(name.as_str()).is_some_and(|sd| {
                    !sd.invariants.is_empty()
                        || sd.fields.iter().any(|f| inner(&f.ty, structs, enums, visited))
                });
                visited.remove(&key);
                res
            }
            Type::Enum(name) => {
                let key = format!("E:{name}");
                if !visited.insert(key.clone()) {
                    return false;
                }
                let res = enums.get(name.as_str()).is_some_and(|ed| {
                    ed.variants
                        .iter()
                        .any(|v| v.fields.iter().any(|f| inner(f, structs, enums, visited)))
                });
                visited.remove(&key);
                res
            }
            Type::Option(sub) | Type::List(sub) => inner(sub, structs, enums, visited),
            Type::Result(ok, err) => {
                inner(ok, structs, enums, visited) || inner(err, structs, enums, visited)
            }
            Type::Tuple(elems) => elems.iter().any(|e| inner(e, structs, enums, visited)),
            _ => false,
        }
    }
    let mut visited = HashSet::new();
    inner(ty, structs, enums, &mut visited)
}

fn collect_struct_own_invariants(
    val: &SymVal,
    guard: &str,
    ctx: &mut ProveCtx,
    out: &mut Vec<(String, String)>,
) -> Result<(), String> {
    if let SymVal::Struct(sname, fields) = val {
        if let Some(&sd) = ctx.structs.get(sname.as_str()) {
            if !sd.invariants.is_empty() {
                if ctx.inv_structs.iter().any(|s| s == sname) || ctx.inv_structs.len() >= 32 {
                    return Err(format!("cannot expand recursive or deeply nested struct invariant for `{sname}` in proof"));
                }
                ctx.inv_structs.push(sname.clone());
                let inv_res = (|| -> Result<(), String> {
                    let mut inv_map = fields.clone();
                    if !inv_map.contains_key("self") {
                        inv_map.insert("self".into(), val.clone());
                    }
                    let mut inv_env = SymEnv::from_map(inv_map);
                    let mut dummy_pc = "true".to_string();
                    for inv in &sd.invariants {
                        let inv_mark = ctx.safety_mark();
                        let iv = eval_expr(inv, &mut inv_env, None, ctx, &mut dummy_pc, true, true)?;
                        let inv_safety = ctx.capture_safety(inv_mark);
                        for (safety, _) in inv_safety {
                            let guarded_safety = if guard == "true" {
                                safety
                            } else {
                                format!("(=> {guard} {safety})")
                            };
                            out.push((
                                format!("struct `{sname}` invariant trap check at line {}: {}", inv.line, inv.fmt_clean()),
                                guarded_safety,
                            ));
                        }
                        let is = iv.as_scalar()?.to_string();
                        let formula = if guard == "true" {
                            is
                        } else {
                            format!("(=> {guard} {is})")
                        };
                        out.push((
                            format!("struct `{sname}` invariant at line {}: {}", inv.line, inv.fmt_clean()),
                            formula,
                        ));
                    }
                    Ok(())
                })();
                ctx.inv_structs.pop();
                inv_res?;
            }
        }
    }
    Ok(())
}

fn collect_value_invariants(
    val: &SymVal,
    guard: &str,
    ctx: &mut ProveCtx,
    out: &mut Vec<(String, String)>,
) -> Result<(), String> {
    match val {
        SymVal::Struct(sname, fields) => {
            if let Some(&sd) = ctx.structs.get(sname.as_str()) {
                for fd in &sd.fields {
                    if let Some(fv) = fields.get(&fd.name) {
                        collect_value_invariants(fv, guard, ctx, out)?;
                    }
                }
                collect_struct_own_invariants(val, guard, ctx, out)?;
            }
        }
        SymVal::Tuple(elems) => {
            for e in elems {
                collect_value_invariants(e, guard, ctx, out)?;
            }
        }
        SymVal::Enum { tag, payloads, .. } => {
            for (vi, p) in payloads.iter().enumerate() {
                if !p.is_empty() {
                    let vguard = conjoin(guard, &format!("(= {tag} {vi})"));
                    for elem in p {
                        collect_value_invariants(elem, &vguard, ctx, out)?;
                    }
                }
            }
        }
        SymVal::Array { data, len, elem_ty, .. } => {
            if type_has_struct_invariant(elem_ty, ctx.structs, ctx.enums) {
                let qid = ctx.next_id();
                let idx_var = format!("$ai_{qid}");
                let elem = data.select(&idx_var);
                let elem_guard = format!("(and (>= {idx_var} 0) (< {idx_var} {len}))");
                let mut sub = Vec::new();
                collect_value_invariants(&elem, &elem_guard, ctx, &mut sub)?;
                for (desc, formula) in sub {
                    let wrapped = format!("(forall (({idx_var} Int)) {formula})");
                    let final_formula = if guard == "true" {
                        wrapped
                    } else {
                        format!("(=> {guard} {wrapped})")
                    };
                    out.push((desc, final_formula));
                }
            }
        }
        SymVal::FixedArray { data, len, elem_ty } => {
            if type_has_struct_invariant(elem_ty, ctx.structs, ctx.enums) {
                let qid = ctx.next_id();
                let idx_var = format!("$ai_{qid}");
                let elem = data.select(&idx_var);
                let elem_guard = format!("(and (>= {idx_var} 0) (< {idx_var} {len}))");
                let mut sub = Vec::new();
                collect_value_invariants(&elem, &elem_guard, ctx, &mut sub)?;
                for (desc, formula) in sub {
                    let wrapped = format!("(forall (({idx_var} Int)) {formula})");
                    let final_formula = if guard == "true" {
                        wrapped
                    } else {
                        format!("(=> {guard} {wrapped})")
                    };
                    out.push((desc, final_formula));
                }
            }
        }
        _ => {}
    }
    Ok(())
}

enum LvalStep {
    Field(String),
    Index(String, usize, String, usize, usize),
}

fn peel_lval(
    target: &Expr,
    stmt_ptr: usize,
    env: &mut SymEnv,
    old_env: Option<&SymEnv>,
    ctx: &mut ProveCtx,
    path_cond: &mut String,
    record_overflow: bool,
) -> Result<(String, Vec<LvalStep>), String> {
    match &target.kind {
        ExprKind::Var(name) => Ok((name.clone(), Vec::new())),
        ExprKind::Field(base, field) => {
            let (root, mut steps) = peel_lval(base, 0, env, old_env, ctx, path_cond, record_overflow)?;
            steps.push(LvalStep::Field(field.clone()));
            Ok((root, steps))
        }
        ExprKind::Index(base, idx) => {
            let (root, mut steps) = peel_lval(base, 0, env, old_env, ctx, path_cond, record_overflow)?;
            let stamp = env.binding_stamp(&root);
            let captured = (!steps.is_empty()).then(|| env.get(&root).cloned()).flatten();
            let mark = ctx.array_mutations.len();
            let iv = eval_expr(idx, env, old_env, ctx, path_cond, false, record_overflow)?;
            if env.binding_changed(&root, &stamp) {
                return Err("proof_unsupported: target index rebinds collection".into());
            }
            if let Some(captured) = captured {
                ctx.check_captured_unmutated(mark, &captured, "target index")?;
            }
            let is = iv.as_scalar()?.to_string();
            steps.push(LvalStep::Index(is, target.line, target.fmt_clean(), target.id, stmt_ptr));
            Ok((root, steps))
        }
        _ => Err(format!("unsupported assignment target at line {}", target.line)),
    }
}

fn check_lval_aliasing(
    env: &SymEnv,
    target_frame: usize,
    root: &str,
    cur: &SymVal,
    steps: &[LvalStep],
    ctx: &mut ProveCtx,
) -> Result<(), String> {
    let mut prefix: Vec<AccessSeg> = Vec::new();
    let mut node: SymVal = cur.clone();
    for step in steps {
        match step {
            LvalStep::Field(fname) => {
                prefix.push(AccessSeg::for_field(&node, fname)?);
                node = node.field(fname)?;
            }
            LvalStep::Index(idx_smt, line, ..) => {
                if let SymVal::Array { data, elem_ty, origins, .. } = &node {
                    check_array_mutation_aliasing(env, target_frame, root, &prefix, elem_ty, origins, *line)?;
                    ctx.array_mutations.push((elem_ty.clone(), origins.clone()));
                    node = data.select(idx_smt);
                } else if let SymVal::FixedArray { data, .. } = &node {
                    node = data.select(idx_smt);
                } else {
                    break;
                }
            }
        }
    }
    Ok(())
}

fn check_lval_mutated_struct_invariants(
    updated: &SymVal,
    steps: &[LvalStep],
    line: usize,
    ctx: &mut ProveCtx,
    path_cond: &str,
) -> Result<(), String> {
    if steps.is_empty() {
        return Ok(());
    }
    let mut cur = updated.clone();
    for step in &steps[..steps.len() - 1] {
        if matches!(cur, SymVal::Struct(_, _)) {
            let mut obs = Vec::new();
            collect_struct_own_invariants(&cur, path_cond, ctx, &mut obs)?;
            for (desc, formula) in obs {
                ctx.push_obligation(format!("mutation at line {line}: {desc}"), formula);
            }
        }
        match step {
            LvalStep::Field(fname) => {
                cur = cur.field(fname)?;
            }
            LvalStep::Index(idx_smt, ..) => {
                if let SymVal::Array { data, .. } | SymVal::FixedArray { data, .. } = cur {
                    cur = data.select(idx_smt);
                } else {
                    return Ok(());
                }
            }
        }
    }
    if matches!(cur, SymVal::Struct(_, _)) {
        let mut obs = Vec::new();
        collect_struct_own_invariants(&cur, path_cond, ctx, &mut obs)?;
        for (desc, formula) in obs {
            ctx.push_obligation(format!("mutation at line {line}: {desc}"), formula);
        }
    }
    Ok(())
}

fn update_symval_steps(
    cur: &SymVal,
    steps: &[LvalStep],
    new_val: SymVal,
    ctx: &mut ProveCtx,
    path_cond: &str,
    record_overflow: bool,
) -> Result<SymVal, String> {
    let Some((first, rest)) = steps.split_first() else {
        return Ok(new_val);
    };
    match first {
        LvalStep::Field(fname) => match cur {
            SymVal::Struct(sname, fields) => {
                let mut next = fields.clone();
                let old_f = next.get(fname).ok_or_else(|| format!("missing field {fname}"))?;
                let updated_f = update_symval_steps(old_f, rest, new_val, ctx, path_cond, record_overflow)?;
                next.insert(fname.clone(), updated_f);
                Ok(SymVal::Struct(sname.clone(), next))
            }
            SymVal::Tuple(elems) => {
                let idx = tuple_field_index(fname)?;
                let mut next = elems.clone();
                let elem = next.get_mut(idx).ok_or_else(|| format!("tuple index {idx} out of range"))?;
                *elem = update_symval_steps(elem, rest, new_val, ctx, path_cond, record_overflow)?;
                Ok(SymVal::Tuple(next))
            }
            _ => Err(format!("field assignment `.{fname}` on unsupported value")),
        },
        LvalStep::Index(idx_smt, line, desc, site_expr_id, site_stmt_ptr) => match cur {
            SymVal::Array { data, len, elem_ty, origins } => {
                if record_overflow {
                    let site = if rest.is_empty() && *site_expr_id > 0 && *site_stmt_ptr > 0 {
                        ctx.make_site(*site_stmt_ptr, *site_expr_id, *line, ProofOp::SliceSet, 64, true)
                    } else {
                        None
                    };
                    ctx.push_site_obligation(
                        format!("slice index bounds check at line {line}: {desc}"),
                        format!("(=> {path_cond} (and (>= {idx_smt} 0) (< {idx_smt} {len})))"),
                        site,
                    );
                }
                let updated_elem = if rest.is_empty() {
                    new_val
                } else {
                    let old_elem = data.select(idx_smt);
                    update_symval_steps(&old_elem, rest, new_val, ctx, path_cond, record_overflow)?
                };
                let new_data = data.store(idx_smt, &updated_elem)?;
                Ok(SymVal::Array {
                    data: new_data,
                    len: len.clone(),
                    elem_ty: elem_ty.clone(),
                    origins: origins.clone(),
                })
            }
            SymVal::FixedArray { data, len, elem_ty } => {
                if record_overflow {
                    let site = if rest.is_empty() && *site_expr_id > 0 && *site_stmt_ptr > 0 {
                        ctx.make_site(*site_stmt_ptr, *site_expr_id, *line, ProofOp::SliceSet, 64, true)
                    } else {
                        None
                    };
                    ctx.push_site_obligation(
                        format!("slice index bounds check at line {line}: {desc}"),
                        format!("(=> {path_cond} (and (>= {idx_smt} 0) (< {idx_smt} {len})))"),
                        site,
                    );
                }
                let updated_elem = if rest.is_empty() {
                    new_val
                } else {
                    let old_elem = data.select(idx_smt);
                    update_symval_steps(&old_elem, rest, new_val, ctx, path_cond, record_overflow)?
                };
                let new_data = data.store(idx_smt, &updated_elem)?;
                Ok(SymVal::FixedArray {
                    data: new_data,
                    len: *len,
                    elem_ty: elem_ty.clone(),
                })
            }
            _ => Err(format!("index assignment at line {line} on unsupported value")),
        },
    }
}

fn read_index(
    base: SymVal,
    index: &str,
    line: usize,
    desc: &str,
    ctx: &mut ProveCtx,
    path_cond: &str,
    record_overflow: bool,
    site: Option<ProofSite>,
) -> Result<SymVal, String> {
    match base {
        SymVal::Array { data, len, .. } => {
            if record_overflow {
                ctx.push_site_obligation(
                    format!("slice index bounds check at line {line}: {desc}"),
                    format!("(=> {path_cond} (and (>= {index} 0) (< {index} {len})))"),
                    site,
                );
            }
            Ok(data.select(index))
        }
        SymVal::FixedArray { data, len, .. } => {
            if record_overflow {
                ctx.push_site_obligation(
                    format!("slice index bounds check at line {line}: {desc}"),
                    format!("(=> {path_cond} (and (>= {index} 0) (< {index} {len})))"),
                    site,
                );
            }
            Ok(data.select(index))
        }
        _ => Err(format!("indexing unsupported value at line {line}")),
    }
}

fn read_resolved_lval(
    root: &str,
    steps: &[LvalStep],
    env: &SymEnv,
    ctx: &mut ProveCtx,
    path_cond: &str,
    record_overflow: bool,
) -> Result<SymVal, String> {
    let mut cur = env.get(root).cloned().ok_or_else(|| format!("unknown var {root} in proof"))?;
    let last_idx = steps.len().saturating_sub(1);
    for (si, step) in steps.iter().enumerate() {
        cur = match step {
            LvalStep::Field(field) => cur.field(field)?,
            LvalStep::Index(index, line, desc, site_expr_id, site_stmt_ptr) => {
                let site = if si == last_idx && *site_expr_id > 0 && *site_stmt_ptr > 0 {
                    ctx.make_site(*site_stmt_ptr, *site_expr_id, *line, ProofOp::SliceGet, 64, true)
                } else {
                    None
                };
                read_index(cur, index, *line, desc, ctx, path_cond, record_overflow, site)?
            }
        };
    }
    Ok(cur)
}

fn eval_assignment_rhs(
    root: &str,
    steps: &[LvalStep],
    rhs: &Expr,
    env: &mut SymEnv,
    ctx: &mut ProveCtx,
    path_cond: &mut String,
    record_overflow: bool,
) -> Result<SymVal, String> {
    let stamp = env.binding_stamp(root);
    let captured = match steps {
        [] | [LvalStep::Index(..)] => None,
        _ => env.get(root).cloned(),
    };
    let mark = ctx.array_mutations.len();
    let value = eval_expr(rhs, env, None, ctx, path_cond, false, record_overflow)?;
    if !steps.is_empty() && env.binding_changed(root, &stamp) {
        return Err("proof_unsupported: assignment RHS rebinds target collection".into());
    }
    if let Some(captured) = captured {
        ctx.check_captured_unmutated(mark, &captured, "assignment RHS")?;
    }
    Ok(value)
}

fn write_resolved_lval(
    root: &str,
    steps: &[LvalStep],
    line: usize,
    new_val: SymVal,
    env: &mut SymEnv,
    ctx: &mut ProveCtx,
    path_cond: &str,
    record_overflow: bool,
    replaces_target: bool,
) -> Result<(), String> {
    let (target_frame, cur) = env
        .get_with_frame(root)
        .map(|(fi, v)| (fi, v.clone()))
        .ok_or_else(|| format!("unknown var {root} in proof"))?;
    if let [LvalStep::Index(..)] = steps {
        if let SymVal::Array { origins, .. } = &cur {
            if let Some(slot_id) = ProveCtx::exact_arena_slot(origins, &ctx.arena_slots) {
                if can_sync_arena_slot(env, slot_id, ctx) {
                    ctx.record_array_mutations(&cur);
                    let updated = update_symval_steps(&cur, steps, new_val, ctx, path_cond, record_overflow)?;
                    if let SymVal::Array { data, len, .. } = updated {
                        sync_arena_slot_in_env(env, slot_id, &data, &len);
                    }
                    return Ok(());
                }
            }
        }
    }
    check_lval_aliasing(env, target_frame, root, &cur, steps, ctx)?;
    let rebind = replaces_target && (steps.is_empty()
        || matches!(steps.last(), Some(LvalStep::Field(_)))
        || new_val.as_scalar().is_err());
    let updated = update_symval_steps(&cur, steps, new_val, ctx, path_cond, record_overflow)?;
    env.update(root, updated.clone(), rebind)?;
    if record_overflow && !ctx.defer_write_invariants && steps.iter().any(|s| matches!(s, LvalStep::Field(_))) {
        check_lval_mutated_struct_invariants(&updated, steps, line, ctx, path_cond)?;
    }
    Ok(())
}

fn check_mut_arg_aliasing_resolved(
    root: &str,
    steps: &[LvalStep],
    env: &SymEnv,
    line: usize,
) -> Result<(), String> {
    let (target_frame, cur) = env
        .get_with_frame(root)
        .map(|(fi, v)| (fi, v.clone()))
        .ok_or_else(|| format!("unknown var {root} in proof"))?;
    let mut prefix: Vec<AccessSeg> = Vec::new();
    let mut node = cur;
    for step in steps {
        match step {
            LvalStep::Field(f) => {
                prefix.push(AccessSeg::for_field(&node, f)?);
                node = node.field(f)?;
            }
            LvalStep::Index(idx_smt, ..) => {
                if let SymVal::Array { data, elem_ty, origins, .. } = &node {
                    check_array_mutation_aliasing(env, target_frame, root, &prefix, elem_ty, origins, line)?;
                    node = data.select(idx_smt);
                } else if let SymVal::FixedArray { data, .. } = &node {
                    node = data.select(idx_smt);
                } else {
                    return Ok(());
                }
            }
        }
    }
    let mut sub_path = prefix;
    let mut slots = Vec::new();
    collect_array_slots(&node, &mut sub_path, &mut slots);
    for (spath, sty, sorigins) in slots {
        check_array_mutation_aliasing(env, target_frame, root, &spath, sty, sorigins, line)?;
    }
    Ok(())
}

fn find_unique_enum_variant<'a>(
    enums: &'a HashMap<&'a str, &'a EnumDef>,
    variant_name: &str,
) -> Option<(&'a str, usize)> {
    let mut found = None;
    for (&ename, &ed) in enums {
        for (vi, v) in ed.variants.iter().enumerate() {
            if v.name == variant_name {
                if found.is_some() {
                    return None;
                }
                found = Some((ename, vi));
            }
        }
    }
    found
}

fn eval_call_callee(
    callee_name: &str,
    callee: &FuncDef,
    arg_exprs: &[&Expr],
    line: usize,
    env: &mut SymEnv,
    old_env: Option<&SymEnv>,
    ctx: &mut ProveCtx,
    path_cond: &mut String,
    in_spec: bool,
    record_overflow: bool,
) -> Result<SymVal, String> {
    enum PendingArg {
        Value(SymVal, usize),
        Mut {
            root: String,
            steps: Vec<LvalStep>,
            line: usize,
            stamp: BindingStamp,
            bounds_guard: String,
        },
    }

    let mut pending_args = Vec::with_capacity(arg_exprs.len());
    for (idx, a) in arg_exprs.iter().enumerate() {
        if callee.params.get(idx).is_some_and(|p| p.is_mut) {
            let (root, steps) = peel_lval(a, 0, env, old_env, ctx, path_cond, record_overflow)?;
            let stamp = env.binding_stamp(&root);
            pending_args.push(PendingArg::Mut { root, steps, line: a.line, stamp, bounds_guard: path_cond.clone() });
        } else {
            let val = eval_expr(a, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
            pending_args.push(PendingArg::Value(val, ctx.array_mutations.len()));
        }
    }
    let mut arg_vals = Vec::with_capacity(arg_exprs.len());
    let mut mut_targets = Vec::with_capacity(arg_exprs.len());
    for arg in pending_args {
        match arg {
            PendingArg::Value(val, mark) => {
                ctx.check_captured_unmutated(mark, &val, "later argument")?;
                arg_vals.push(val);
                mut_targets.push(None);
            }
            PendingArg::Mut { root, steps, line: arg_line, stamp, bounds_guard } => {
                let captures_collection = !steps.is_empty() || env.get(&root).is_some_and(|v| v.as_scalar().is_err());
                if captures_collection && env.binding_changed(&root, &stamp) {
                    return Err("proof_unsupported: later argument rebinds mutable argument collection".into());
                }
                arg_vals.push(read_resolved_lval(&root, &steps, env, ctx, &bounds_guard, record_overflow)?);
                if !in_spec {
                    check_mut_arg_aliasing_resolved(&root, &steps, env, line)?;
                }
                mut_targets.push(Some((root, steps, arg_line)));
            }
        }
    }
    let mut pre_sub_map = HashMap::new();
    for (idx, (p, av)) in callee.params.iter().zip(&arg_vals).enumerate() {
        pre_sub_map.insert(param_sym_key(&p.name, idx), av.clone());
    }
    let mut pre_sub_env = SymEnv::from_map(pre_sub_map);

    let callee_has_struct_inv = type_has_struct_invariant(&callee.ret, ctx.structs, ctx.enums)
        || callee
            .params
            .iter()
            .any(|p| type_has_struct_invariant(&p.ty, ctx.structs, ctx.enums));

    if (!in_spec || record_overflow) && (!callee.requires.is_empty() || callee_has_struct_inv) {
        if ctx.req_calls.iter().any(|n| n == callee_name) || ctx.req_calls.len() >= 32 {
            return Err(format!("cannot expand recursive or deeply nested precondition call to `{callee_name}` in proof"));
        }
        ctx.req_calls.push(callee_name.to_string());
        let pre_res = (|| -> Result<(), String> {
            let mut dummy_pc = "true".to_string();
            for (p, av) in callee.params.iter().zip(&arg_vals) {
                if type_has_struct_invariant(&p.ty, ctx.structs, ctx.enums) {
                    let mut inv_obs = Vec::new();
                    collect_value_invariants(av, path_cond, ctx, &mut inv_obs)?;
                    for (desc, formula) in inv_obs {
                        ctx.push_obligation(
                            format!("call `{}` argument `{}` {desc} at line {line}", callee.name, p.name),
                            formula,
                        );
                    }
                }
            }
            for req in &callee.requires {
                let req_mark = ctx.safety_mark();
                let rv = eval_expr(req, &mut pre_sub_env, None, ctx, &mut dummy_pc, true, true)?;
                let req_safety = ctx.capture_safety(req_mark);
                for (formula, watches) in req_safety {
                    let guarded = if path_cond == "true" {
                        formula
                    } else {
                        format!("(=> {path_cond} {formula})")
                    };
                    ctx.push_obligation_with_watches(
                        format!("call `{}` requires trap check at line {line}: {}", callee.name, req.fmt_clean()),
                        guarded,
                        watches,
                    );
                }
                let rs = rv.as_scalar()?.to_string();
                ctx.push_obligation(
                    format!("call `{}` requires at line {line}: {}", callee.name, req.fmt_clean()),
                    format!("(=> {path_cond} {rs})"),
                );
            }
            Ok(())
        })();
        ctx.req_calls.pop();
        pre_res?;
    }

    if !in_spec
        && ctx.quantifier_depth == 0
        && (!callee.requires.is_empty() || !callee.ensures.is_empty() || callee_has_struct_inv)
    {
        let mut dummy_pc = "true".to_string();
        let cid = ctx.next_id();
        let mut post_sub_env = pre_sub_env.clone();
        let may_mutate = fn_mutates_collections(callee, ctx, &mut HashSet::new());
        if may_mutate && callee.params.iter().zip(&arg_vals).any(|(param, value)| {
            let mut slots = Vec::new();
            collect_array_slots(value, &mut Vec::new(), &mut slots);
            !param.is_mut && !slots.is_empty()
        }) {
            return Err("proof_unsupported: callee may mutate collection passed by value".into());
        }
        let saved_defer = ctx.defer_write_invariants;
        ctx.defer_write_invariants = true;
        for (idx, p) in callee.params.iter().enumerate() {
            if p.is_mut {
                let pre_av = &arg_vals[idx];
                let rebind = fn_rebinds_param(callee, idx, ctx, &mut HashSet::new());
                if may_mutate {
                    ctx.record_array_mutations(pre_av);
                }
                let key = param_sym_key(&p.name, idx);
                let post_val = if !rebind && !may_mutate {
                    pre_av.clone()
                } else {
                    let mut val = ctx.declare_sym(&format!("$call_{}_{cid}_{}", callee.name, key), &p.ty, false);
                    if rebind {
                        absorb_arg_array_origins(&mut val, &arg_vals);
                    } else {
                        preserve_array_origins(&mut val, pre_av);
                    }
                    val
                };
                if type_has_struct_invariant(&p.ty, ctx.structs, ctx.enums) {
                    let mut inv_assumes = Vec::new();
                    collect_value_invariants(&post_val, "true", ctx, &mut inv_assumes)?;
                    for (_, formula) in inv_assumes {
                        *path_cond = conjoin(path_cond, &formula);
                    }
                }
                post_sub_env.declare(key, post_val.clone());
                if let Some(Some((root, steps, arg_line))) = mut_targets.get(idx) {
                    write_resolved_lval(root, steps, *arg_line, post_val, env, ctx, path_cond, record_overflow, rebind)?;
                }
            }
        }
        ctx.defer_write_invariants = saved_defer;
        let call_ret = if callee.ret == Type::Void {
            SymVal::Int("0".into(), IntKind::I64)
        } else {
            let mut rv = ctx.declare_sym(&format!("$call_{}_{cid}", callee.name), &callee.ret, false);
            absorb_arg_array_origins(&mut rv, &arg_vals);
            if type_has_struct_invariant(&callee.ret, ctx.structs, ctx.enums) {
                let mut inv_assumes = Vec::new();
                collect_value_invariants(&rv, "true", ctx, &mut inv_assumes)?;
                for (_, formula) in inv_assumes {
                    *path_cond = conjoin(path_cond, &formula);
                }
            }
            rv
        };
        post_sub_env.declare("result".into(), call_ret.clone());
        if !callee.ensures.is_empty() || callee_has_struct_inv {
            ctx.assumed_contracts.insert(callee_name.to_string());
        }
        for ens in &callee.ensures {
            let mut single_post = post_sub_env.clone();
            let ev = eval_expr(ens, &mut single_post, Some(&pre_sub_env), ctx, &mut dummy_pc, true, false)?;
            let es = ev.as_scalar()?.to_string();
            *path_cond = conjoin(path_cond, &es);
        }
        ctx.set_watches(env);
        if record_overflow && !ctx.defer_write_invariants {
            for (root, steps, arg_line) in mut_targets.iter().flatten() {
                if steps.iter().any(|s| matches!(s, LvalStep::Field(_))) {
                    if let Some(updated) = env.get(root).cloned() {
                        check_lval_mutated_struct_invariants(&updated, steps, *arg_line, ctx, path_cond)?;
                    }
                }
            }
        }
        return Ok(call_ret);
    }

    if ctx.inline_calls.iter().any(|n| n == callee_name) || ctx.inline_calls.len() >= 32 {
        return Err(format!("cannot expand recursive or deeply nested call to `{callee_name}` in proof"));
    }
    ctx.inline_calls.push(callee_name.to_string());
    let saved_returns = std::mem::take(&mut ctx.returns);
    let saved_ret_ty = std::mem::replace(&mut ctx.current_ret_ty, callee.ret.clone());
    let saved_entry_snapshot = ctx.entry_snapshot.replace(Box::new(pre_sub_env.clone()));
    let saved_watches = ctx.current_watches.clone();
    let mut inline_pc = path_cond.clone();
    let mut sub_env = pre_sub_env;
    sub_env.push_frame();
    let mutation_mark = ctx.array_mutations.len();
    let body_res = eval_block(&callee.body, &mut sub_env, ctx, &mut inline_pc, record_overflow);
    ctx.entry_snapshot = saved_entry_snapshot;
    ctx.current_watches = saved_watches;
    let mut paths = std::mem::replace(&mut ctx.returns, saved_returns);
    ctx.current_ret_ty = saved_ret_ty;
    ctx.inline_calls.pop();
    let terminated = body_res?;
    for (value, target) in arg_vals.iter().zip(&mut_targets) {
        if target.is_none() && ctx.array_mutated_since(mutation_mark, value) {
            return Err("proof_unsupported: callee mutates collection passed by value".into());
        }
    }
    if !terminated {
        paths.push(ReturnPath {
            path_cond: inline_pc,
            ret_val: SymVal::Int("0".into(), IntKind::I64),
            post_env: sub_env,
        });
    }

    let Some(last) = paths.pop() else {
        return Err(format!("cannot prove every return path in `{callee_name}`"));
    };
    let mut rebinds: Vec<_> = callee
        .params
        .iter()
        .enumerate()
        .map(|(idx, p)| last.post_env.binding_changed(&param_sym_key(&p.name, idx), &Some((0, None))))
        .collect();
    let mut result = last.ret_val;
    let mut merged_post = last.post_env.frames[0].clone();
    for rp in paths.into_iter().rev() {
        result = SymVal::ite(&rp.path_cond, &rp.ret_val, &result)?;
        for (idx, p) in callee.params.iter().enumerate() {
            if p.is_mut {
                let key = param_sym_key(&p.name, idx);
                rebinds[idx] |= rp.post_env.binding_changed(&key, &Some((0, None)));
                if let (Some(a), Some(b)) = (rp.post_env.frames[0].get(&key), merged_post.get(&key)) {
                    merged_post.insert(key, SymVal::ite(&rp.path_cond, a, b)?);
                }
            }
        }
    }
    let saved_defer = ctx.defer_write_invariants;
    ctx.defer_write_invariants = true;
    for (idx, p) in callee.params.iter().enumerate() {
        if p.is_mut {
            let key = param_sym_key(&p.name, idx);
            if let (Some(val), Some(Some((root, steps, arg_line)))) = (merged_post.get(&key), mut_targets.get(idx)) {
                write_resolved_lval(root, steps, *arg_line, val.clone(), env, ctx, path_cond, record_overflow, rebinds[idx])?;
            }
        }
    }
    ctx.defer_write_invariants = saved_defer;
    ctx.set_watches(env);
    if record_overflow && !ctx.defer_write_invariants {
        for (root, steps, arg_line) in mut_targets.iter().flatten() {
            if steps.iter().any(|s| matches!(s, LvalStep::Field(_))) {
                if let Some(updated) = env.get(root).cloned() {
                    check_lval_mutated_struct_invariants(&updated, steps, *arg_line, ctx, path_cond)?;
                }
            }
        }
    }
    Ok(result)
}

fn param_sym_key(name: &str, idx: usize) -> String {
    if name == "_" {
        format!("$wild_{idx}")
    } else {
        name.to_string()
    }
}

fn eval_const_int(expr: &Expr) -> Option<i128> {
    match &expr.kind {
        ExprKind::Int(n) => Some(*n),
        ExprKind::Unary(UnOp::Neg, inner) => eval_const_int(inner).map(|n| -n),
        _ => None,
    }
}

fn proof_op_of_binop(op: BinOp) -> Option<ProofOp> {
    match op {
        BinOp::Add => Some(ProofOp::Add),
        BinOp::Sub => Some(ProofOp::Sub),
        BinOp::Mul => Some(ProofOp::Mul),
        BinOp::Div => Some(ProofOp::Div),
        BinOp::Mod => Some(ProofOp::Mod),
        _ => None,
    }
}

fn eval_binary(
    op: BinOp,
    lv: SymVal,
    rv: SymVal,
    expr: &Expr,
    ctx: &mut ProveCtx,
    path_cond: &str,
    in_spec: bool,
    record_overflow: bool,
    site_stmt_ptr: usize,
) -> Result<SymVal, String> {
    let kind = lv.int_kind();
    match op {
        BinOp::Eq => Ok(SymVal::Bool(lv.eq_expr(&rv, 0)?)),
        BinOp::Ne => Ok(SymVal::Bool(format!("(not {})", lv.eq_expr(&rv, 0)?))),
        BinOp::Add if matches!((&lv, &rv), (SymVal::Str { .. }, SymVal::Str { .. })) => {
            let (SymVal::Str { len: la, data: da, literal: lit_a }, SymVal::Str { len: lb, data: db, literal: lit_b }) = (&lv, &rv) else {
                unreachable!();
            };
            if record_overflow {
                ctx.push_obligation(
                    format!("string length overflow check at line {}: {}", expr.line, expr.fmt_clean()),
                    format!("(=> {path_cond} (<= (+ {la} {lb}) {}))", smt_int(i64::MAX as i128)),
                );
            }
            let literal = match (lit_a, lit_b) {
                (Some(a), Some(b)) => {
                    let mut out = a.clone();
                    out.extend_from_slice(b);
                    Some(out)
                }
                _ => None,
            };
            let q = format!("$cat_{}", ctx.next_id());
            let data = format!("(lambda (({q} Int)) (ite (< {q} {la}) (select {da} {q}) (select {db} (- {q} {la}))))");
            Ok(SymVal::Str {
                len: format!("(+ {la} {lb})"),
                data,
                literal,
            })
        }
        BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr => {
            let ls = lv.as_scalar()?;
            let rs = rv.as_scalar()?;
            if record_overflow && matches!(op, BinOp::Shl | BinOp::Shr) {
                ctx.push_obligation(
                    format!("shift range check at line {}: {}", expr.line, expr.fmt_clean()),
                    format!("(=> {path_cond} (and (>= {rs} 0) (< {rs} {})))", kind.bit_width()),
                );
            }
            let lbv = int_to_bv_smt(ls, kind);
            let rbv = int_to_bv_smt(rs, kind);
            let bv_op = match op {
                BinOp::BitAnd => "bvand",
                BinOp::BitOr => "bvor",
                BinOp::BitXor => "bvxor",
                BinOp::Shl => "bvshl",
                BinOp::Shr => if kind.is_signed() { "bvashr" } else { "bvlshr" },
                _ => unreachable!(),
            };
            let res_smt = bv_to_int_smt(&format!("({bv_op} {lbv} {rbv})"), kind);
            Ok(SymVal::Int(res_smt, kind))
        }
        _ => {
            let ls = lv.as_scalar()?;
            let rs = rv.as_scalar()?;
            let smt = match op {
                BinOp::Add => format!("(+ {ls} {rs})"),
                BinOp::Sub => format!("(- {ls} {rs})"),
                BinOp::Mul => format!("(* {ls} {rs})"),
                BinOp::Div | BinOp::Mod => {
                    let name = if op == BinOp::Div { "div" } else { "mod" };
                    if kind.bounds().0 < 0 {
                        format!("(let ((a {ls}) (b {rs})) (ite (< a 0) (- ({name} (- a) b)) ({name} a b)))")
                    } else {
                        format!("({name} {ls} {rs})")
                    }
                }
                BinOp::Lt => format!("(< {ls} {rs})"),
                BinOp::Le => format!("(<= {ls} {rs})"),
                BinOp::Gt => format!("(> {ls} {rs})"),
                BinOp::Ge => format!("(>= {ls} {rs})"),
                BinOp::And => format!("(and {ls} {rs})"),
                BinOp::Or => format!("(or {ls} {rs})"),
                BinOp::Implies => format!("(=> {ls} {rs})"),
                _ => unreachable!(),
            };
            let smt = if matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod)
                && smt.len() > 96
                && ctx.quantifier_depth == 0
                && !smt.contains('$')
            {
                let sym = ctx.unique_const("e".into());
                ctx.decls.push(format!("(declare-const {sym} Int)"));
                ctx.bounds.push(format!("(assert (= {sym} {smt}))"));
                sym
            } else {
                smt
            };
            if record_overflow && matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul) {
                let (lo, hi) = kind.bounds();
                let check = format!(
                    "(=> {path_cond} (and (>= {smt} {}) (<= {smt} {})))",
                    smt_int(lo),
                    smt_int(hi)
                );
                let site = if !in_spec {
                    proof_op_of_binop(op).and_then(|pop| {
                        ctx.make_site(site_stmt_ptr, expr.id, expr.line, pop, kind.bit_width() as u8, kind.is_signed())
                    })
                } else {
                    None
                };
                ctx.push_site_obligation(
                    format!("{} overflow check at line {}: {}", kind.label(), expr.line, expr.fmt_clean()),
                    check,
                    site,
                );
            }
            if record_overflow && matches!(op, BinOp::Div | BinOp::Mod) {
                let site = if !in_spec {
                    proof_op_of_binop(op).and_then(|pop| {
                        ctx.make_site(site_stmt_ptr, expr.id, expr.line, pop, kind.bit_width() as u8, kind.is_signed())
                    })
                } else {
                    None
                };
                let check = format!("(=> {path_cond} (not (= {rs} 0)))");
                ctx.push_site_obligation(
                    format!("division by zero check at line {}: {}", expr.line, expr.fmt_clean()),
                    check,
                    site.clone(),
                );
                let (lo, _) = kind.bounds();
                if lo < 0 {
                    ctx.push_site_obligation(
                        format!("{} overflow check at line {}: {}", kind.label(), expr.line, expr.fmt_clean()),
                        format!("(=> {path_cond} (not (and (= {ls} {}) (= {rs} (- 1)))))", smt_int(lo)),
                        site,
                    );
                }
            }
            match op {
                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
                    Ok(SymVal::Int(smt, kind))
                }
                _ => Ok(SymVal::Bool(smt)),
            }
        }
    }
}

fn eval_captured_exprs<'a>(
    exprs: impl IntoIterator<Item = &'a Expr>,
    env: &mut SymEnv,
    old_env: Option<&SymEnv>,
    ctx: &mut ProveCtx,
    path_cond: &mut String,
    in_spec: bool,
    record_overflow: bool,
    operation: &str,
) -> Result<Vec<SymVal>, String> {
    let mut captures = Vec::new();
    for expr in exprs {
        let value = eval_expr(expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
        captures.push((value, ctx.array_mutations.len()));
    }
    captures.into_iter().map(|(value, mark)| {
        ctx.check_captured_unmutated(mark, &value, operation)?;
        Ok(value)
    }).collect()
}

fn eval_expr(
    expr: &Expr,
    env: &mut SymEnv,
    old_env: Option<&SymEnv>,
    ctx: &mut ProveCtx,
    path_cond: &mut String,
    in_spec: bool,
    record_overflow: bool,
) -> Result<SymVal, String> {
    if ctx.type_info.expr_type(expr.id).is_float() {
        return Err(format!("{FLOAT_PROOF_ERROR} at line {}", expr.line));
    }
    match &expr.kind {
        ExprKind::Int(n) => {
            let kind = IntKind::from_type(ctx.type_info.expr_type(expr.id)).unwrap_or(IntKind::I64);
            Ok(SymVal::Int(smt_int(*n), kind))
        }
        ExprKind::Float(_) => Err(FLOAT_PROOF_ERROR.into()),
        ExprKind::Bool(b) => Ok(SymVal::Bool(if *b { "true".into() } else { "false".into() })),
        ExprKind::Str(s) => Ok(str_literal_val(s.as_bytes().to_vec())),
        ExprKind::RawStr(s, _) => Ok(str_literal_val(s.as_bytes().to_vec())),
        ExprKind::Interp(parts) => {
            if in_spec {
                return Err("string interpolation is not symbolically proved yet".into());
            }
            for part in parts {
                if let InterpPart::Expr(sub) = part {
                    let _ = eval_expr(sub, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
                }
            }
            Ok(ctx.declare_sym("interp", &Type::Str, false))
        }
        ExprKind::Var(name) => {
            if let Some(v) = env.get(name) {
                return Ok(v.clone());
            }
            if name == "None" {
                let ety = ctx.type_info.expr_type(expr.id).clone();
                return ctx.construct_enum(&ety, 0, Vec::new());
            }
            if let Some((ename, vi)) = find_unique_enum_variant(ctx.enums, name) {
                return ctx.construct_enum(&Type::Enum(ename.to_string()), vi, Vec::new());
            }
            Err(format!("unknown var {name} in proof"))
        }
        ExprKind::Field(base, field) => {
            if let ExprKind::Var(ename) = &base.kind {
                if ename == "Option" && field == "None" {
                    let ety = ctx.type_info.expr_type(expr.id).clone();
                    return ctx.construct_enum(&ety, 0, Vec::new());
                }
                if !env.contains_key(ename) {
                    if let Some(&ed) = ctx.enums.get(ename.as_str()) {
                        if let Some((vi, _)) = ed.variants.iter().enumerate().find(|(_, v)| v.name == *field) {
                            return ctx.construct_enum(&Type::Enum(ename.clone()), vi, Vec::new());
                        }
                    }
                }
            }
            let b = eval_expr(base, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
            b.field(field)
        }
        ExprKind::Index(base, idx) => {
            let mut b = eval_expr(base, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
            let binding = match &base.kind {
                ExprKind::Var(name) => Some((name, env.binding_stamp(name))),
                _ => None,
            };
            let mark = ctx.array_mutations.len();
            let iv = eval_expr(idx, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
            if let Some((name, _)) = binding.filter(|(name, stamp)| !env.binding_changed(name, stamp)) {
                if ctx.array_mutated_since(mark, &b) {
                    b = env.get(name).cloned().ok_or_else(|| format!("unknown var {name} in proof"))?;
                }
            } else {
                ctx.check_captured_unmutated(mark, &b, "index")?;
            }
            let is = iv.as_scalar()?.to_string();
            if !in_spec {
                ctx.set_watches(env);
            }
            let site = if !in_spec && record_overflow {
                ctx.make_site(0, expr.id, expr.line, ProofOp::SliceGet, 64, true)
            } else {
                None
            };
            read_index(b, &is, expr.line, &expr.fmt_clean(), ctx, path_cond, record_overflow, site)
        }
        ExprKind::ListLit(items, repeat) => {
            let list_ty = ctx.type_info.expr_type(expr.id).clone();
            match list_ty {
                Type::Array(inner, count) => {
                    let elem_ty = inner.as_ref().clone();
                    if count == 0 || count > 65536 {
                        return Err(format!("fixed array length {count} exceeds the proof bound"));
                    }
                    if let Some(rep_count) = *repeat {
                        if rep_count != count || items.len() != 1 {
                            return Err(format!("fixed array repeat literal at line {} cannot be modeled", expr.line));
                        }
                        let v = eval_expr(&items[0], env, old_env, ctx, path_cond, in_spec, record_overflow)?;
                        if v.to_type() != elem_ty {
                            return Err(format!("fixed array repeat element type mismatch at line {}", expr.line));
                        }
                        let data = SymArrayData::from_const(&v)?;
                        return Ok(SymVal::FixedArray { data, len: count, elem_ty });
                    }
                    if items.len() != count {
                        return Err(format!("fixed array literal has {} elements, expected {count}", items.len()));
                    }
                    let len_str = count.to_string();
                    let lid = ctx.next_id();
                    let mut data = ctx.declare_array_data(&format!("$arr_{lid}"), &len_str, &elem_ty)?;
                    let vals = eval_captured_exprs(items, env, old_env, ctx, path_cond, in_spec, record_overflow, "later array element")?;
                    for (i, value) in vals.iter().enumerate() {
                        data = data.store(&i.to_string(), value)?;
                    }
                    Ok(SymVal::FixedArray { data, len: count, elem_ty })
                }
                Type::List(inner) => {
                    if repeat.is_some() {
                        return Err(format!("repeat list literal at line {} cannot be modeled", expr.line));
                    }
                    let elem_ty = inner.as_ref().clone();
                    let len_str = items.len().to_string();
                    let lid = ctx.next_id();
                    let mut data = ctx.declare_array_data(&format!("$list_{lid}"), &len_str, &elem_ty)?;
                    let vals = eval_captured_exprs(items, env, old_env, ctx, path_cond, in_spec, record_overflow, "later list element")?;
                    for (i, value) in vals.iter().enumerate() {
                        data = data.store(&i.to_string(), value)?;
                    }
                    let mut origins = BTreeSet::new();
                    origins.insert(AliasOrigin::Fresh(lid));
                    Ok(SymVal::Array { data, len: len_str, elem_ty, origins })
                }
                _ => Err(format!("list literal at line {} cannot be modeled", expr.line)),
            }
        }
        ExprKind::TupleLit(items) => {
            let vals = eval_captured_exprs(items, env, old_env, ctx, path_cond, in_spec, record_overflow, "later tuple element")?;
            Ok(SymVal::Tuple(vals))
        }
        ExprKind::Old(inner) => {
            let fallback = ctx.entry_snapshot.clone();
            let Some(oe) = old_env.or(fallback.as_deref()) else {
                return Err(format!("`old(...)` at line {} is only valid inside `ensures`", expr.line));
            };
            let mut old_copy = oe.clone();
            eval_expr(inner, &mut old_copy, None, ctx, path_cond, true, record_overflow)
        }
        ExprKind::Quantifier { is_forall, var, start, end, inclusive, body } => {
            let sv = eval_expr(start, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
            let ev = eval_expr(end, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
            let ss = sv.as_scalar()?.to_string();
            let es = ev.as_scalar()?.to_string();
            let kind = sv.int_kind();
            let qid = ctx.next_id();
            let qvar = format!("$q_{var}_{qid}");
            let mut q_env = env.clone();
            q_env.push_frame();
            q_env.declare(var.clone(), SymVal::Int(qvar.clone(), kind));
            let q_old_base = old_env.or(ctx.entry_snapshot.as_deref());
            let q_old_owned = q_old_base.map(|oe| {
                let mut m = oe.clone();
                m.push_frame();
                m.declare(var.clone(), SymVal::Int(qvar.clone(), kind));
                m
            });
            let upper = if *inclusive {
                format!("(<= {qvar} {es})")
            } else {
                format!("(< {qvar} {es})")
            };
            let range = format!("(and (<= {ss} {qvar}) {upper})");
            let guard = conjoin(path_cond, &range);
            let mut q_pc = guard.clone();
            let mut body_mods = LoopModInfo::default();
            let mut body_shadowed = HashSet::new();
            body_shadowed.insert(var.clone());
            collect_modified_in_expr(body, ctx.funcs, ctx.type_info, &body_shadowed, &HashMap::new(), &mut body_mods);
            if !body_mods.whole.is_empty()
                || !body_mods.rebinds.is_empty()
                || !body_mods.mut_call_args.is_empty()
                || body_mods.writes_collection
            {
                return Err(format!("proof_unsupported: quantifier body mutates state at line {}", expr.line));
            }
            let mark = ctx.safety_mark();
            let arr_mark = ctx.array_mutations.len();
            let ret_mark = ctx.returns.len();
            ctx.quantifier_depth += 1;
            let bv_res = eval_expr(body, &mut q_env, q_old_owned.as_ref(), ctx, &mut q_pc, in_spec, record_overflow);
            ctx.quantifier_depth -= 1;
            let bv = bv_res?;
            if ctx.returns.len() > ret_mark {
                return Err(format!("proof_unsupported: early return inside quantifier at line {}", expr.line));
            }
            if ctx.array_mutations.len() > arr_mark {
                return Err(format!("proof_unsupported: quantifier body mutates state at line {}", expr.line));
            }
            let bs = bv.as_scalar()?;
            if ctx.safety_mark() > mark {
                let prev = format!("$qp_{qid}");
                let continues = if *is_forall { bs.to_string() } else { format!("(not {bs})") };
                let prefix = format!(
                    "(forall (({prev} Int)) (=> (and (<= {ss} {prev}) (< {prev} {qvar})) (let (({qvar} {prev})) {continues})))"
                );
                for (_, check) in &mut ctx.obligations[mark..] {
                    *check = format!("(forall (({qvar} Int)) (=> (and {guard} {prefix}) {check}))");
                }
            }
            let smt = if *is_forall {
                format!("(forall (({qvar} Int)) (=> {range} {bs}))")
            } else {
                format!("(exists (({qvar} Int)) (and {range} {bs}))")
            };
            Ok(SymVal::Bool(smt))
        }
        ExprKind::Unary(op, inner) => {
            if matches!(op, UnOp::Neg) {
                if let ExprKind::Int(n) = inner.kind {
                    let kind = IntKind::from_type(ctx.type_info.expr_type(expr.id)).unwrap_or(IntKind::I64);
                    return Ok(SymVal::Int(smt_int(-n), kind));
                }
            }
            let v = eval_expr(inner, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
            let s = v.as_scalar()?.to_string();
            match op {
                UnOp::Neg => {
                    let smt = format!("(- {s})");
                    let kind = v.int_kind();
                    if record_overflow {
                        let (lo, hi) = kind.bounds();
                        let check = format!(
                            "(=> {path_cond} (and (>= {smt} {}) (<= {smt} {})))",
                            smt_int(lo),
                            smt_int(hi)
                        );
                        ctx.push_obligation(
                            format!("{} overflow check at line {}: {}", kind.label(), expr.line, expr.fmt_clean()),
                            check,
                        );
                    }
                    Ok(SymVal::Int(smt, kind))
                }
                UnOp::Not => Ok(SymVal::Bool(format!("(not {s})"))),
            }
        }
        ExprKind::Binary(op, l, r) => {
            let lv = eval_expr(l, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
            let mark = ctx.array_mutations.len();
            let rv = if matches!(op, BinOp::And | BinOp::Or | BinOp::Implies) {
                let lhs = lv.as_scalar()?.to_string();
                let guard = if *op == BinOp::Or { format!("(not {lhs})") } else { lhs };
                let start = conjoin(path_cond, &guard);
                let mut rhs_pc = start.clone();
                let mut rhs_env = env.clone();
                let rhs = eval_expr(r, &mut rhs_env, old_env, ctx, &mut rhs_pc, in_spec, record_overflow)?;
                *env = SymEnv::ite(&guard, &rhs_env, env)?;
                if rhs_pc != start {
                    *path_cond = conjoin(path_cond, &format!("(=> {guard} {rhs_pc})"));
                }
                rhs
            } else {
                eval_expr(r, env, old_env, ctx, path_cond, in_spec, record_overflow)?
            };
            ctx.check_captured_unmutated(mark, &lv, "binary RHS")?;
            eval_binary(*op, lv, rv, expr, ctx, path_cond, in_spec, record_overflow, 0)
        }
        ExprKind::StructLit(name, _, fields) => {
            let vals = eval_captured_exprs(fields.iter().map(|(_, value)| value), env, old_env, ctx, path_cond, in_spec, record_overflow, "later struct field")?;
            let mut map: HashMap<String, SymVal> = fields.iter().map(|(field, _)| field.clone()).zip(vals).collect();
            if let Some(sd) = ctx.structs.get(name.as_str()) {
                for fd in &sd.fields {
                    if !map.contains_key(&fd.name) && sd.has_default_zero_field(&fd.name) {
                        map.insert(fd.name.clone(), SymVal::Int("0".to_string(), IntKind::I64));
                    }
                }
            }
            let val = SymVal::Struct(name.clone(), map);
            if record_overflow {
                let mut inv_obs = Vec::new();
                collect_value_invariants(&val, path_cond, ctx, &mut inv_obs)?;
                for (desc, formula) in inv_obs {
                    ctx.push_obligation(format!("construction at line {}: {desc}", expr.line), formula);
                }
            }
            Ok(val)
        }
        ExprKind::TypeRef(_, _) => Err("type reference cannot be evaluated in contract".into()),
        ExprKind::MethodCall(base, method, args) => {
            if matches!(&base.kind, ExprKind::Var(v) if v == "Mutex")
                || matches!(&base.kind, ExprKind::TypeRef(v, _) if v == "Mutex")
            {
                return Err("concurrency constructs are not symbolically proved".into());
            }
            if let Some(res) = ctx.type_info.method_targets.get(&expr.id).cloned() {
                if let Some(&callee) = ctx.funcs.get(res.func_name.as_str()) {
                    let mut all_args: Vec<&Expr> = Vec::with_capacity(args.len() + usize::from(res.has_self));
                    if res.has_self {
                        all_args.push(base);
                    }
                    for a in args {
                        all_args.push(&a.expr);
                    }
                    return eval_call_callee(
                        &res.func_name,
                        callee,
                        &all_args,
                        expr.line,
                        env,
                        old_env,
                        ctx,
                        path_cond,
                        in_spec,
                        record_overflow,
                    );
                }
            }
            if let ExprKind::Var(ename) = &base.kind {
                if ename == "arena" && method == "list" {
                    if in_spec {
                        return Err(format!("proof_unsupported: arena allocation in specification at line {}", expr.line));
                    }
                    if args.len() != 1 {
                        return Err("proof_unsupported: arena.list arity".into());
                    }
                    let cap_v = eval_expr(&args[0].expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
                    let cap = cap_v.as_scalar()?.to_string();
                    ctx.set_watches(env);
                    ctx.push_obligation(
                        format!("arena capacity check at line {}: {}", expr.line, expr.fmt_clean()),
                        format!("(=> {path_cond} (>= {cap} 0))"),
                    );
                    let elem_ty = match ctx.type_info.expr_type(expr.id).clone() {
                        Type::List(inner) => inner.as_ref().clone(),
                        _ => return Err(format!("arena.list at line {} has unsupported type", expr.line)),
                    };
                    let lid = ctx.next_id();
                    return ctx.declare_arena_list(&format!("$arena{lid}"), &elem_ty, cap);
                }
                if ename == "arena" && method == "slice" {
                    let ls_v = eval_expr(&args[0].expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
                    let ls = ls_v.as_scalar()?.to_string();
                    let init_v = eval_expr(&args[1].expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
                    if record_overflow {
                        ctx.push_obligation(
                            format!("slice length non-negative check at line {}: {}", expr.line, expr.fmt_clean()),
                            format!("(=> {path_cond} (>= {ls} 0))"),
                        );
                    }
                    let elem_ty = init_v.to_type();
                    if IntKind::from_type(&elem_ty).is_none() {
                        return Err(format!("arena slice element type {} is not supported in Z3 proofs", elem_ty.display()));
                    }
                    let data = SymArrayData::from_const(&init_v)?;
                    let mut origins = BTreeSet::new();
                    origins.insert(AliasOrigin::Fresh(ctx.next_id()));
                    return Ok(SymVal::Array { data, len: ls, elem_ty, origins });
                }
                if ename == "arena" && method == "alloc" {
                    return Err("proof_unsupported: arena allocation".into());
                }
                if ename == "Option" {
                    let ety = ctx.type_info.expr_type(expr.id).clone();
                    if method == "Some" {
                        let v = eval_expr(&args[0].expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
                        return ctx.construct_enum(&ety, 1, vec![v]);
                    }
                    if method == "None" {
                        return ctx.construct_enum(&ety, 0, Vec::new());
                    }
                }
                if ename == "Result" {
                    let ety = ctx.type_info.expr_type(expr.id).clone();
                    if method == "Ok" {
                        let chosen = if let Some(a0) = args.first() {
                            vec![eval_expr(&a0.expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?]
                        } else {
                            Vec::new()
                        };
                        return ctx.construct_enum(&ety, 0, chosen);
                    }
                    if method == "Err" {
                        let v = eval_expr(&args[0].expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
                        return ctx.construct_enum(&ety, 1, vec![v]);
                    }
                }
                if !env.contains_key(ename) {
                    if let Some(&ed) = ctx.enums.get(ename.as_str()) {
                        if let Some((vi, _)) = ed.variants.iter().enumerate().find(|(_, v)| v.name == *method) {
                            let vals = eval_captured_exprs(args.iter().map(|a| &a.expr), env, old_env, ctx, path_cond, in_spec, record_overflow, "later variant argument")?;
                            return ctx.construct_enum(&Type::Enum(ename.clone()), vi, vals);
                        }
                    }
                }
            }
            if method == "push" {
                if in_spec {
                    return Err(format!("proof_unsupported: mutation in specification at line {}", expr.line));
                }
                let (root, steps) = peel_lval(base, 0, env, old_env, ctx, path_cond, record_overflow)?;
                let b = read_resolved_lval(&root, &steps, env, ctx, path_cond, record_overflow)?;
                if let SymVal::Array { data, len, elem_ty, origins } = b {
                    let stamp = env.binding_stamp(&root);
                    let mark = ctx.array_mutations.len();
                    let captured = SymVal::Array { data: data.clone(), len: len.clone(), elem_ty: elem_ty.clone(), origins: origins.clone() };
                    let v = eval_expr(&args[0].expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
                    if env.binding_changed(&root, &stamp) {
                        return Err("proof_unsupported: push argument rebinds target collection".into());
                    }
                    ctx.check_captured_unmutated(mark, &captured, "push argument")?;
                    let exact_slot = ProveCtx::exact_arena_slot(&origins, &ctx.arena_slots);
                    if exact_slot.is_none() && ProveCtx::arena_id_of(&origins, &ctx.arena_slots).is_some() {
                        return Err(format!("proof_unsupported: push to ambiguously aliased arena list at line {}", expr.line));
                    }
                    let synced_slot = exact_slot.filter(|&id| can_sync_arena_slot(env, id, ctx));
                    if let Some(slot_id) = synced_slot {
                        if !steps.is_empty() {
                            let (target_frame, cur) = env
                                .get_with_frame(&root)
                                .map(|(fi, v)| (fi, v.clone()))
                                .ok_or_else(|| format!("unknown var {root} in proof"))?;
                            check_lval_aliasing(env, target_frame, &root, &cur, &steps, ctx)?;
                        }
                        ctx.record_array_mutations(&captured);
                        ctx.record_array_len_mutations(&captured);
                        ctx.set_watches(env);
                        if record_overflow {
                            ctx.push_obligation(
                                format!("slice length bound check at line {}: {}", expr.line, expr.fmt_clean()),
                                format!("(=> {path_cond} (< {len} {}))", smt_int(i64::MAX as i128)),
                            );
                        }
                        let cap = ctx.arena_slots.get(&slot_id).cloned().unwrap_or_else(|| "0".to_string());
                        ctx.push_obligation(
                            format!("arena capacity check at line {}: {}", expr.line, expr.fmt_clean()),
                            format!("(=> {path_cond} (< {len} {cap}))"),
                        );
                        let new_data = data.store(&len, &v)?;
                        let new_len = format!("(+ {len} 1)");
                        sync_arena_slot_in_env(env, slot_id, &new_data, &new_len);
                        if record_overflow && !ctx.defer_write_invariants && steps.iter().any(|s| matches!(s, LvalStep::Field(_))) {
                            if let Some(updated_root) = env.get(&root).cloned() {
                                check_lval_mutated_struct_invariants(&updated_root, &steps, base.line, ctx, path_cond)?;
                            }
                        }
                        return Ok(SymVal::Int("0".into(), IntKind::I64));
                    }
                    check_mut_arg_aliasing_resolved(&root, &steps, env, expr.line)?;
                    ctx.record_array_mutations(&captured);
                    ctx.record_array_len_mutations(&captured);
                    if record_overflow {
                        ctx.push_obligation(
                            format!("slice length bound check at line {}: {}", expr.line, expr.fmt_clean()),
                            format!("(=> {path_cond} (< {len} {}))", smt_int(i64::MAX as i128)),
                        );
                    }
                    if let Some(slot_id) = exact_slot {
                        ctx.set_watches(env);
                        let cap = ctx.arena_slots.get(&slot_id).cloned().unwrap_or_else(|| "0".to_string());
                        ctx.push_obligation(
                            format!("arena capacity check at line {}: {}", expr.line, expr.fmt_clean()),
                            format!("(=> {path_cond} (< {len} {cap}))"),
                        );
                    }
                    let new_data = data.store(&len, &v)?;
                    let new_len = format!("(+ {len} 1)");
                    let updated = SymVal::Array { data: new_data, len: new_len, elem_ty, origins };
                    write_resolved_lval(&root, &steps, base.line, updated, env, ctx, path_cond, record_overflow, false)?;
                    return Ok(SymVal::Int("0".into(), IntKind::I64));
                }
            }
            let b = eval_expr(base, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
            let mark = ctx.array_mutations.len();
            match (b, method.as_str()) {
                (SymVal::Array { len, .. }, "len") => Ok(SymVal::Int(len, IntKind::I64)),
                (SymVal::FixedArray { len, .. }, "len") => Ok(SymVal::Int(len.to_string(), IntKind::I64)),
                (SymVal::Str { len, .. }, "len") => Ok(SymVal::Int(len, IntKind::I64)),
                (SymVal::Array { len, .. }, "is_empty") => Ok(SymVal::Bool(format!("(= {len} 0)"))),
                (SymVal::FixedArray { len, .. }, "is_empty") => {
                    Ok(SymVal::Bool(if len == 0 { "true".into() } else { "false".into() }))
                }
                (SymVal::Str { len, .. }, "is_empty") => Ok(SymVal::Bool(format!("(= {len} 0)"))),
                (v @ SymVal::Str { .. }, "slice") => {
                    let lo_v = eval_expr(&args[0].expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
                    let hi_v = eval_expr(&args[1].expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
                    str_slice_value(v, &lo_v, &hi_v, ctx)
                }
                (SymVal::Enum { ty: Type::Option(_), tag, .. }, "is_some") => {
                    Ok(SymVal::Bool(format!("(= {tag} 1)")))
                }
                (SymVal::Enum { ty: Type::Option(_), tag, .. }, "is_none") => {
                    Ok(SymVal::Bool(format!("(= {tag} 0)")))
                }
                (SymVal::Enum { ty: Type::Result(_, _), tag, .. }, "is_ok") => {
                    Ok(SymVal::Bool(format!("(= {tag} 0)")))
                }
                (SymVal::Enum { ty: Type::Result(_, _), tag, .. }, "is_err") => {
                    Ok(SymVal::Bool(format!("(= {tag} 1)")))
                }
                (SymVal::Enum { ty, tag, payloads }, "unwrap_or") if matches!(ty, Type::Option(_) | Type::Result(_, _)) => {
                    let present = usize::from(matches!(ty, Type::Option(_)));
                    let has_value = format!("(= {tag} {present})");
                    let use_default = format!("(= {tag} {})", 1 - present);
                    let mut def_pc = conjoin(path_cond, &use_default);
                    let mut def_env = env.clone();
                    let def_v = eval_expr(&args[0].expr, &mut def_env, old_env, ctx, &mut def_pc, in_spec, record_overflow)?;
                    let value = &payloads[present][0];
                    ctx.check_captured_unmutated(mark, value, "unwrap_or default")?;
                    *env = SymEnv::ite(&use_default, &def_env, env)?;
                    SymVal::ite(&has_value, value, &def_v)
                }
                _ => Err(format!("unsupported method `{method}` in proof at line {}", expr.line)),
            }
        }
        ExprKind::Call(name, _, args) => {
            if name == "Some" {
                let ety = ctx.type_info.expr_type(expr.id).clone();
                let v = eval_expr(&args[0].expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
                return ctx.construct_enum(&ety, 1, vec![v]);
            }
            if name == "None" {
                let ety = ctx.type_info.expr_type(expr.id).clone();
                return ctx.construct_enum(&ety, 0, Vec::new());
            }
            if name == "Ok" {
                let ety = ctx.type_info.expr_type(expr.id).clone();
                let chosen = if let Some(a0) = args.first() {
                    vec![eval_expr(&a0.expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?]
                } else {
                    Vec::new()
                };
                return ctx.construct_enum(&ety, 0, chosen);
            }
            if name == "Err" {
                let ety = ctx.type_info.expr_type(expr.id).clone();
                let v = eval_expr(&args[0].expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
                return ctx.construct_enum(&ety, 1, vec![v]);
            }
            if name == "len" {
                let a = eval_expr(&args[0].expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
                match a {
                    SymVal::Array { len, .. } => return Ok(SymVal::Int(len, IntKind::I64)),
                    SymVal::FixedArray { len, .. } => return Ok(SymVal::Int(len.to_string(), IntKind::I64)),
                    SymVal::Str { len, .. } => return Ok(SymVal::Int(len, IntKind::I64)),
                    _ => {}
                }
                return Err(format!("unsupported `len` target in proof at line {}", expr.line));
            }
            if let Some(target_kind) = IntKind::from_name(name) {
                let a = eval_expr(&args[0].expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
                let source_kind = a.int_kind();
                let sa = a.as_scalar()?.to_string();
                if source_kind == target_kind {
                    return Ok(SymVal::Int(sa, target_kind));
                }
                return Ok(SymVal::Int(narrow_to_kind_smt(&sa, target_kind), target_kind));
            }
            if matches!(name.as_str(), "wrapping_add" | "wrapping_sub" | "wrapping_mul") {
                let a = eval_expr(&args[0].expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
                let b = eval_expr(&args[1].expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
                let (sa, sb) = (a.as_scalar()?, b.as_scalar()?);
                let kind = a.int_kind();
                let op = match name.as_str() {
                    "wrapping_add" => "+",
                    "wrapping_sub" => "-",
                    _ => "*",
                };
                return Ok(SymVal::Int(wrap_arith_smt(op, sa, sb, kind), kind));
            }
            if name == "min" {
                let a = eval_expr(&args[0].expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
                let b = eval_expr(&args[1].expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
                let (sa, sb) = (a.as_scalar()?, b.as_scalar()?);
                let expr_s = format!("(ite (<= {sa} {sb}) {sa} {sb})");
                return Ok(SymVal::Int(expr_s, a.int_kind()));
            }
            if name == "max" {
                let a = eval_expr(&args[0].expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
                let b = eval_expr(&args[1].expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
                let (sa, sb) = (a.as_scalar()?, b.as_scalar()?);
                let expr_s = format!("(ite (>= {sa} {sb}) {sa} {sb})");
                return Ok(SymVal::Int(expr_s, a.int_kind()));
            }
            if name == "clamp" {
                let x = eval_expr(&args[0].expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
                let lo = eval_expr(&args[1].expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
                let hi = eval_expr(&args[2].expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
                let (sx, slo, shi) = (x.as_scalar()?, lo.as_scalar()?, hi.as_scalar()?);
                let mx = format!("(ite (>= {sx} {slo}) {sx} {slo})");
                let expr_s = format!("(ite (<= {mx} {shi}) {mx} {shi})");
                return Ok(SymVal::Int(expr_s, x.int_kind()));
            }
            if name == "sin" || name == "cos" {
                return Err(FLOAT_PROOF_ERROR.into());
            }
            if name == "abs" {
                let a = eval_expr(&args[0].expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
                let sa = a.as_scalar()?;
                let expr_s = format!("(ite (< {sa} 0) (- {sa}) {sa})");
                let kind = a.int_kind();
                if record_overflow {
                    let (lo, _) = kind.bounds();
                    ctx.push_obligation(
                        format!("{} overflow check at line {}: {}", kind.label(), expr.line, expr.fmt_clean()),
                        format!("(=> {path_cond} (not (= {sa} {})))", smt_int(lo)),
                    );
                }
                return Ok(SymVal::Int(expr_s, kind));
            }
            if name == "consume" {
                for a in args {
                    eval_expr(&a.expr, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
                }
                return Ok(SymVal::Int("0".into(), IntKind::I64));
            }
            if name == "black_box" {
                return eval_expr(&args[0].expr, env, old_env, ctx, path_cond, in_spec, record_overflow);
            }
            if let Some(&callee) = ctx.funcs.get(name.as_str()) {
                let arg_refs: Vec<&Expr> = args.iter().map(|a| &a.expr).collect();
                return eval_call_callee(
                    name,
                    callee,
                    &arg_refs,
                    expr.line,
                    env,
                    old_env,
                    ctx,
                    path_cond,
                    in_spec,
                    record_overflow,
                );
            }
            if let Some((ename, vi)) = find_unique_enum_variant(ctx.enums, name) {
                let vals = eval_captured_exprs(args.iter().map(|a| &a.expr), env, old_env, ctx, path_cond, in_spec, record_overflow, "later variant argument")?;
                return ctx.construct_enum(&Type::Enum(ename.to_string()), vi, vals);
            }
            Err(format!("unsupported call `{name}` in proof"))
        }
        ExprKind::Slice(base, start, end) => {
            let mut b = eval_expr(base, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
            let binding = match &base.kind {
                ExprKind::Var(name) => Some((name, env.binding_stamp(name))),
                _ => None,
            };
            let mark = ctx.array_mutations.len();
            let lo_v = match start {
                Some(s) => eval_expr(s, env, old_env, ctx, path_cond, in_spec, record_overflow)?,
                None => SymVal::Int("0".into(), IntKind::I64),
            };
            let hi_opt = match end {
                Some(e) => Some(eval_expr(e, env, old_env, ctx, path_cond, in_spec, record_overflow)?),
                None => None,
            };
            if let Some((name, _)) = binding.filter(|(name, stamp)| !env.binding_changed(name, stamp)) {
                if ctx.array_mutated_since(mark, &b) {
                    b = env.get(name).cloned().ok_or_else(|| format!("unknown var {name} in proof"))?;
                }
            } else {
                ctx.check_captured_unmutated(mark, &b, "slice")?;
            }
            let hi_v = match hi_opt {
                Some(v) => v,
                None => match &b {
                    SymVal::Array { len, .. } => SymVal::Int(len.clone(), IntKind::I64),
                    SymVal::FixedArray { len, .. } => SymVal::Int(len.to_string(), IntKind::I64),
                    SymVal::Str { len, .. } => SymVal::Int(len.clone(), IntKind::I64),
                    _ => SymVal::Int("0".into(), IntKind::I64),
                },
            };
            if let SymVal::Str { .. } = b {
                return str_slice_value(b, &lo_v, &hi_v, ctx);
            }
            let lo = lo_v.as_scalar()?.to_string();
            let hi = hi_v.as_scalar()?.to_string();
            let (data, len, elem_ty) = match b {
                SymVal::Array { data, len, elem_ty, .. } => (data, len, elem_ty),
                SymVal::FixedArray { data, len, elem_ty } => (data, len.to_string(), elem_ty),
                _ => return Err(format!("slice range on unsupported value at line {}", expr.line)),
            };
            if record_overflow {
                ctx.push_obligation(
                    format!("slice bounds check at line {}: {}", expr.line, expr.fmt_clean()),
                    format!("(=> {path_cond} (and (>= {lo} 0) (<= {lo} {hi}) (<= {hi} {len})))"),
                );
            }
            let qid = ctx.next_id();
            let shifted = shifted_array_data_smt(&data, &lo, qid);
            let mut fresh_origins = BTreeSet::new();
            fresh_origins.insert(AliasOrigin::Fresh(qid));
            Ok(SymVal::Array {
                data: shifted,
                len: format!("(- {hi} {lo})"),
                elem_ty,
                origins: fresh_origins,
            })
        }
        ExprKind::MapLit(_) | ExprKind::Lambda(_, _) => {
            Err("slice range, map, or lambda expressions are not symbolically proved yet".into())
        }
        ExprKind::Lock { .. } => {
            Err("concurrency constructs are not symbolically proved".into())
        }
        ExprKind::Match(scrut, arms) => {
            let sv = eval_expr(scrut, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
            let mut remaining_pc = path_cond.clone();
            let mut live: Vec<(String, String, SymVal, SymEnv)> = Vec::new();
            for arm in arms {
                let (mcond, mut arm_env, arm_old) = match_pattern(&arm.pattern, &sv, env, old_env, ctx)?;
                let arm_guard = conjoin(&remaining_pc, &mcond);
                let mut arm_pc = arm_guard.clone();
                remaining_pc = conjoin(&remaining_pc, &format!("(not {mcond})"));
                let terminated = eval_block_scoped(
                    &arm.stmts,
                    &mut arm_env,
                    arm_old.as_ref(),
                    ctx,
                    &mut arm_pc,
                    in_spec,
                    record_overflow,
                )?;
                if !terminated {
                    let val = match &arm.value {
                        Some(ve) => eval_expr(ve, &mut arm_env, arm_old.as_ref(), ctx, &mut arm_pc, in_spec, record_overflow)?,
                        None => SymVal::Int("0".into(), IntKind::I64),
                    };
                    arm_env.pop_frame();
                    live.push((arm_guard, arm_pc, val, arm_env));
                }
            }
            let Some((_, mut merged_pc, mut result, mut merged_env)) = live.pop() else {
                return Ok(SymVal::Opaque(ctx.type_info.expr_type(expr.id).clone()));
            };
            for (guard, apc, aval, aenv) in live.into_iter().rev() {
                result = SymVal::ite(&guard, &aval, &result)?;
                merged_pc = format!("(or {apc} {merged_pc})");
                merged_env = SymEnv::ite(&guard, &aenv, &merged_env)?;
            }
            *env = merged_env;
            *path_cond = merged_pc;
            Ok(result)
        }
        ExprKind::If(cond, then_e, else_opt) => {
            let Some(else_e) = else_opt else {
                return Err("`if` expression requires an `else` branch".into());
            };
            let cv = eval_expr(cond, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
            let cs = cv.as_scalar()?.to_string();
            let init_then_pc = conjoin(path_cond, &cs);
            let init_else_pc = conjoin(path_cond, &format!("(not {cs})"));
            let mut then_pc = init_then_pc.clone();
            let mut else_pc = init_else_pc.clone();
            let mut t_env = env.clone();
            let mut e_env = env.clone();
            let tv = eval_expr(then_e, &mut t_env, old_env, ctx, &mut then_pc, in_spec, record_overflow)?;
            let ev = eval_expr(else_e, &mut e_env, old_env, ctx, &mut else_pc, in_spec, record_overflow)?;
            *env = SymEnv::ite(&cs, &t_env, &e_env)?;
            if then_pc != init_then_pc || else_pc != init_else_pc {
                *path_cond = format!("(or {then_pc} {else_pc})");
            }
            SymVal::ite(&cs, &tv, &ev)
        }
        ExprKind::Pipe(lhs, rhs) => {
            let (name, targs, args) = match &rhs.kind {
                ExprKind::Call(n, ta, a) => (n.clone(), ta.clone(), a.clone()),
                ExprKind::Var(n) => (n.clone(), Vec::new(), Vec::new()),
                _ => return Err("unsupported pipe target in proof".into()),
            };
            if ctx.type_info.pipe_as_method.contains(&expr.id) {
                let mexpr = Expr { id: expr.id, kind: ExprKind::MethodCall(lhs.clone(), name, args), line: expr.line };
                return eval_expr(&mexpr, env, old_env, ctx, path_cond, in_spec, record_overflow);
            }
            let mut full_args = Vec::with_capacity(args.len() + 1);
            full_args.push(CallArg { is_move: false, is_mut: false, expr: (**lhs).clone() });
            full_args.extend(args);
            let call_expr = Expr { id: expr.id, kind: ExprKind::Call(name, targs, full_args), line: expr.line };
            eval_expr(&call_expr, env, old_env, ctx, path_cond, in_spec, record_overflow)
        }
        ExprKind::Try(inner) => {
            let iv = eval_expr(inner, env, old_env, ctx, path_cond, in_spec, record_overflow)?;
            match iv {
                SymVal::Enum { ty: Type::Result(ok_ty, _), tag, payloads } => {
                    let is_ok = format!("(= {tag} 0)");
                    let is_err = format!("(= {tag} 1)");
                    let err_pc = conjoin(path_cond, &is_err);
                    let ret_ty = ctx.current_ret_ty.clone();
                    let err_ret = ctx.construct_enum(&ret_ty, 1, payloads[1].clone())?;
                    ctx.returns.push(ReturnPath {
                        path_cond: err_pc,
                        ret_val: err_ret,
                        post_env: env.clone(),
                    });
                    *path_cond = conjoin(path_cond, &is_ok);
                    if *ok_ty == Type::Void || payloads[0].is_empty() {
                        Ok(SymVal::Int("0".into(), IntKind::I64))
                    } else {
                        Ok(payloads[0][0].clone())
                    }
                }
                SymVal::Enum { ty: Type::Option(_), tag, payloads } => {
                    let is_some = format!("(= {tag} 1)");
                    let is_none = format!("(= {tag} 0)");
                    let none_pc = conjoin(path_cond, &is_none);
                    let ret_ty = ctx.current_ret_ty.clone();
                    let none_ret = ctx.construct_enum(&ret_ty, 0, Vec::new())?;
                    ctx.returns.push(ReturnPath {
                        path_cond: none_pc,
                        ret_val: none_ret,
                        post_env: env.clone(),
                    });
                    *path_cond = conjoin(path_cond, &is_some);
                    Ok(payloads[1][0].clone())
                }
                _ => Err(format!("`?` operator on unsupported value at line {}", expr.line)),
            }
        }
    }
}

fn match_pattern(
    pat: &Pattern,
    scrut: &SymVal,
    env: &SymEnv,
    old_env: Option<&SymEnv>,
    ctx: &ProveCtx,
) -> Result<(String, SymEnv, Option<SymEnv>), String> {
    let mut arm_env = env.clone();
    arm_env.push_frame();
    let mut arm_old = old_env.map(|oe| {
        let mut m = oe.clone();
        m.push_frame();
        m
    });
    match pat {
        Pattern::Wildcard => Ok(("true".into(), arm_env, arm_old)),
        Pattern::Int(n) => {
            let s = scrut.as_scalar()?;
            Ok((format!("(= {s} {})", smt_int(*n)), arm_env, arm_old))
        }
        Pattern::Bool(b) => {
            let s = scrut.as_scalar()?;
            let lit = if *b { "true" } else { "false" };
            Ok((format!("(= {s} {lit})"), arm_env, arm_old))
        }
        Pattern::Variant(_, vname, binds) => match scrut {
            SymVal::Enum { ty, tag, payloads } => {
                let schemas = ctx
                    .enum_variant_schemas(ty)
                    .ok_or_else(|| format!("unsupported match enum {}", ty.display()))?;
                let (vi, _) = schemas
                    .iter()
                    .enumerate()
                    .find(|(_, (n, _))| n == vname)
                    .ok_or_else(|| format!("unknown variant `{vname}` for {}", ty.display()))?;
                for (bi, bname) in binds.iter().enumerate() {
                    if bname != "_" {
                        if let Some(pval) = payloads[vi].get(bi) {
                            arm_env.declare(bname.clone(), pval.clone());
                            if let Some(ao) = arm_old.as_mut() {
                                ao.declare(bname.clone(), pval.clone());
                            }
                        }
                    }
                }
                Ok((format!("(= {tag} {vi})"), arm_env, arm_old))
            }
            _ => Err(format!("variant pattern `{vname}` on non-enum value")),
        },
    }
}

fn expr_mentions_var(expr: &Expr, target: &str) -> bool {
    match &expr.kind {
        ExprKind::Var(name) => name == target,
        ExprKind::Unary(_, e) | ExprKind::Field(e, _) | ExprKind::Try(e) | ExprKind::Old(e) => {
            expr_mentions_var(e, target)
        }
        ExprKind::Binary(_, l, r) | ExprKind::Pipe(l, r) | ExprKind::Index(l, r) => {
            expr_mentions_var(l, target) || expr_mentions_var(r, target)
        }
        ExprKind::If(c, t, e) => {
            expr_mentions_var(c, target)
                || expr_mentions_var(t, target)
                || e.as_ref().is_some_and(|x| expr_mentions_var(x, target))
        }
        ExprKind::Slice(b, lo, hi) => {
            expr_mentions_var(b, target)
                || lo.as_ref().is_some_and(|e| expr_mentions_var(e, target))
                || hi.as_ref().is_some_and(|e| expr_mentions_var(e, target))
        }
        ExprKind::Call(_, _, args) => args.iter().any(|a| expr_mentions_var(&a.expr, target)),
        ExprKind::MethodCall(b, _, args) => {
            expr_mentions_var(b, target) || args.iter().any(|a| expr_mentions_var(&a.expr, target))
        }
        ExprKind::StructLit(_, _, fields) => fields.iter().any(|(_, v)| expr_mentions_var(v, target)),
        ExprKind::ListLit(items, _) | ExprKind::TupleLit(items) => {
            items.iter().any(|e| expr_mentions_var(e, target))
        }
        ExprKind::MapLit(pairs) => pairs
            .iter()
            .any(|(k, v)| expr_mentions_var(k, target) || expr_mentions_var(v, target)),
        ExprKind::Interp(parts) => parts.iter().any(|p| match p {
            InterpPart::Expr(e) => expr_mentions_var(e, target),
            InterpPart::Text(_) => false,
        }),
        ExprKind::Quantifier { var, start, end, body, .. } => {
            expr_mentions_var(start, target)
                || expr_mentions_var(end, target)
                || (var != target && expr_mentions_var(body, target))
        }
        ExprKind::Lambda(params, body) => {
            !params.iter().any(|p| p == target) && expr_mentions_var(body, target)
        }
        ExprKind::Match(scrut, arms) => {
            expr_mentions_var(scrut, target)
                || arms.iter().any(|arm| {
                    let shadowed = matches!(
                        &arm.pattern,
                        Pattern::Variant(_, _, binds) if binds.iter().any(|b| b == target)
                    );
                    if shadowed {
                        false
                    } else {
                        stmts_mention_var(&arm.stmts, target)
                            || arm.value.as_ref().is_some_and(|v| expr_mentions_var(v, target))
                    }
                })
        }
        ExprKind::Lock { mutex, binding, stmts, value, .. } => {
            expr_mentions_var(mutex, target)
                || (binding != target
                    && (stmts_mention_var(stmts, target)
                        || value.as_ref().is_some_and(|v| expr_mentions_var(v, target))))
        }
        _ => false,
    }
}

fn stmts_mention_var(stmts: &[Stmt], target: &str) -> bool {
    for stmt in stmts {
        match &stmt.kind {
            StmtKind::Let(n, _, _, e) | StmtKind::ScopedLet(n, _, _, e) => {
                if expr_mentions_var(e, target) {
                    return true;
                }
                if n == target {
                    return false;
                }
            }
            StmtKind::LetTuple(binds, _, e) => {
                if expr_mentions_var(e, target) {
                    return true;
                }
                if binds.iter().any(|b| b.name == target) {
                    return false;
                }
            }
            StmtKind::Assign(n, e) => {
                if n == target || expr_mentions_var(e, target) {
                    return true;
                }
            }
            StmtKind::FieldAssign(b, _, v) => {
                if expr_mentions_var(b, target) || expr_mentions_var(v, target) {
                    return true;
                }
            }
            StmtKind::IndexAssign(b, i, v) => {
                if expr_mentions_var(b, target)
                    || expr_mentions_var(i, target)
                    || expr_mentions_var(v, target)
                {
                    return true;
                }
            }
            StmtKind::CompoundAssign(t, _, rhs) => {
                let hit = match t {
                    CompoundTarget::Var(n) => n == target,
                    CompoundTarget::Field(b, _) => expr_mentions_var(b, target),
                    CompoundTarget::Index(b, i) => {
                        expr_mentions_var(b, target) || expr_mentions_var(i, target)
                    }
                };
                if hit || expr_mentions_var(rhs, target) {
                    return true;
                }
            }
            StmtKind::Expr(e) | StmtKind::Assert(e) | StmtKind::Return(Some(e)) => {
                if expr_mentions_var(e, target) {
                    return true;
                }
            }
            StmtKind::If(c, t, e) => {
                if expr_mentions_var(c, target)
                    || stmts_mention_var(t, target)
                    || stmts_mention_var(e, target)
                {
                    return true;
                }
            }
            StmtKind::While(c, invs, b) => {
                if expr_mentions_var(c, target)
                    || invs.iter().any(|i| expr_mentions_var(i, target))
                    || stmts_mention_var(b, target)
                {
                    return true;
                }
            }
            StmtKind::ForRange(v, s, e, _, invs, b) => {
                if expr_mentions_var(s, target)
                    || expr_mentions_var(e, target)
                    || (v != target
                        && (invs.iter().any(|i| expr_mentions_var(i, target))
                            || stmts_mention_var(b, target)))
                {
                    return true;
                }
            }
            StmtKind::For(v, it, invs, b) => {
                if expr_mentions_var(it, target)
                    || (v != target
                        && (invs.iter().any(|i| expr_mentions_var(i, target))
                            || stmts_mention_var(b, target)))
                {
                    return true;
                }
            }
            StmtKind::Match(s, arms) => {
                if expr_mentions_var(s, target)
                    || arms.iter().any(|a| {
                        let shadowed = matches!(
                            &a.pattern,
                            Pattern::Variant(_, _, binds) if binds.iter().any(|b| b == target)
                        );
                        !shadowed && stmts_mention_var(&a.body, target)
                    })
                {
                    return true;
                }
            }
            StmtKind::Arena(b) | StmtKind::Block(b) | StmtKind::Scope(b) | StmtKind::Defer(b) => {
                if stmts_mention_var(b, target) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn expr_writes_var_inner(expr: &Expr, target: &str) -> bool {
    match &expr.kind {
        ExprKind::Unary(_, e) | ExprKind::Field(e, _) | ExprKind::Try(e) | ExprKind::Old(e) => {
            expr_writes_var_inner(e, target)
        }
        ExprKind::Binary(_, l, r) | ExprKind::Pipe(l, r) | ExprKind::Index(l, r) => {
            expr_writes_var_inner(l, target) || expr_writes_var_inner(r, target)
        }
        ExprKind::If(c, t, e) => {
            expr_writes_var_inner(c, target)
                || expr_writes_var_inner(t, target)
                || e.as_ref().is_some_and(|x| expr_writes_var_inner(x, target))
        }
        ExprKind::Slice(b, lo, hi) => {
            expr_writes_var_inner(b, target)
                || lo.as_ref().is_some_and(|e| expr_writes_var_inner(e, target))
                || hi.as_ref().is_some_and(|e| expr_writes_var_inner(e, target))
        }
        ExprKind::Call(_, _, args) => args.iter().any(|a| expr_writes_var_inner(&a.expr, target)),
        ExprKind::MethodCall(b, _, args) => {
            expr_writes_var_inner(b, target)
                || args.iter().any(|a| expr_writes_var_inner(&a.expr, target))
        }
        ExprKind::StructLit(_, _, fields) => fields.iter().any(|(_, v)| expr_writes_var_inner(v, target)),
        ExprKind::ListLit(items, _) | ExprKind::TupleLit(items) => {
            items.iter().any(|e| expr_writes_var_inner(e, target))
        }
        ExprKind::MapLit(pairs) => pairs
            .iter()
            .any(|(k, v)| expr_writes_var_inner(k, target) || expr_writes_var_inner(v, target)),
        ExprKind::Interp(parts) => parts.iter().any(|p| match p {
            InterpPart::Expr(e) => expr_writes_var_inner(e, target),
            InterpPart::Text(_) => false,
        }),
        ExprKind::Match(scrut, arms) => {
            expr_writes_var_inner(scrut, target)
                || arms.iter().any(|arm| {
                    let shadowed = matches!(
                        &arm.pattern,
                        Pattern::Variant(_, _, binds) if binds.iter().any(|b| b == target)
                    );
                    if shadowed {
                        false
                    } else {
                        stmts_write_var(&arm.stmts, target)
                            || arm.value.as_ref().is_some_and(|v| expr_writes_var_inner(v, target))
                    }
                })
        }
        ExprKind::Lock { mutex, binding, stmts, value, .. } => {
            expr_writes_var_inner(mutex, target)
                || (binding != target
                    && (stmts_write_var(stmts, target)
                        || value.as_ref().is_some_and(|v| expr_writes_var_inner(v, target))))
        }
        _ => false,
    }
}

fn stmts_write_var(stmts: &[Stmt], target: &str) -> bool {
    for stmt in stmts {
        match &stmt.kind {
            StmtKind::Let(n, _, _, e) | StmtKind::ScopedLet(n, _, _, e) => {
                if expr_writes_var_inner(e, target) {
                    return true;
                }
                if n == target {
                    return false;
                }
            }
            StmtKind::LetTuple(binds, _, e) => {
                if expr_writes_var_inner(e, target) {
                    return true;
                }
                if binds.iter().any(|b| b.name == target) {
                    return false;
                }
            }
            StmtKind::Assign(n, e) => {
                if n == target || expr_writes_var_inner(e, target) {
                    return true;
                }
            }
            StmtKind::CompoundAssign(CompoundTarget::Var(n), _, rhs) => {
                if n == target || expr_writes_var_inner(rhs, target) {
                    return true;
                }
            }
            StmtKind::CompoundAssign(_, _, rhs) => {
                if expr_writes_var_inner(rhs, target) {
                    return true;
                }
            }
            StmtKind::FieldAssign(b, _, v) => {
                if root_var_of_expr(b).as_deref() == Some(target)
                    || expr_writes_var_inner(b, target)
                    || expr_writes_var_inner(v, target)
                {
                    return true;
                }
            }
            StmtKind::IndexAssign(b, i, v) => {
                if root_var_of_expr(b).as_deref() == Some(target)
                    || expr_writes_var_inner(b, target)
                    || expr_writes_var_inner(i, target)
                    || expr_writes_var_inner(v, target)
                {
                    return true;
                }
            }
            StmtKind::Expr(e) | StmtKind::Assert(e) | StmtKind::Return(Some(e)) => {
                if expr_writes_var_inner(e, target) {
                    return true;
                }
            }
            StmtKind::If(c, t, e) => {
                if expr_writes_var_inner(c, target)
                    || stmts_write_var(t, target)
                    || stmts_write_var(e, target)
                {
                    return true;
                }
            }
            StmtKind::While(c, _, b) => {
                if expr_writes_var_inner(c, target) || stmts_write_var(b, target) {
                    return true;
                }
            }
            StmtKind::ForRange(v, s, e, _, _, b) => {
                if expr_writes_var_inner(s, target)
                    || expr_writes_var_inner(e, target)
                    || (v != target && stmts_write_var(b, target))
                {
                    return true;
                }
            }
            StmtKind::For(v, it, _, b) => {
                if expr_writes_var_inner(it, target) || (v != target && stmts_write_var(b, target)) {
                    return true;
                }
            }
            StmtKind::WhileLet { pat, expr, body } => {
                let shadowed = matches!(pat, Pattern::Variant(_, _, binds) if binds.iter().any(|b| b == target));
                if expr_writes_var_inner(expr, target) || (!shadowed && stmts_write_var(body, target)) {
                    return true;
                }
            }
            StmtKind::Match(s, arms) => {
                if expr_writes_var_inner(s, target)
                    || arms.iter().any(|a| {
                        let shadowed = matches!(
                            &a.pattern,
                            Pattern::Variant(_, _, binds) if binds.iter().any(|b| b == target)
                        );
                        !shadowed && stmts_write_var(&a.body, target)
                    })
                {
                    return true;
                }
            }
            StmtKind::Arena(b) | StmtKind::Block(b) | StmtKind::Scope(b) | StmtKind::Defer(b) => {
                if stmts_write_var(b, target) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn is_var_plus_one(expr: &Expr, name: &str) -> bool {
    let ExprKind::Binary(BinOp::Add, l, r) = &expr.kind else {
        return false;
    };
    (matches!(&l.kind, ExprKind::Var(v) if v == name) && eval_const_int(r) == Some(1))
        || (matches!(&r.kind, ExprKind::Var(v) if v == name) && eval_const_int(l) == Some(1))
}

fn step_delta_of_var(stmts: &[Stmt], name: &str) -> Option<(i64, bool)> {
    let mut delta = 0i64;
    for stmt in stmts {
        match &stmt.kind {
            StmtKind::Let(n, _, _, e) => {
                if expr_writes_var_inner(e, name) {
                    return None;
                }
                if n == name {
                    break;
                }
            }
            StmtKind::LetTuple(binds, _, e) => {
                if expr_writes_var_inner(e, name) {
                    return None;
                }
                if binds.iter().any(|b| b.name == name) {
                    break;
                }
            }
            StmtKind::Assign(n, rhs) => {
                if expr_writes_var_inner(rhs, name) {
                    return None;
                }
                if n == name {
                    if is_var_plus_one(rhs, name) {
                        delta = delta.checked_add(1)?;
                    } else {
                        return None;
                    }
                }
            }
            StmtKind::CompoundAssign(target, op, rhs) => {
                if expr_writes_var_inner(rhs, name) {
                    return None;
                }
                match target {
                    CompoundTarget::Var(n) if n == name => {
                        if *op == BinOp::Add && eval_const_int(rhs) == Some(1) {
                            delta = delta.checked_add(1)?;
                        } else {
                            return None;
                        }
                    }
                    CompoundTarget::Field(b, _) => {
                        if root_var_of_expr(b).as_deref() == Some(name) || expr_writes_var_inner(b, name) {
                            return None;
                        }
                    }
                    CompoundTarget::Index(b, i) => {
                        if root_var_of_expr(b).as_deref() == Some(name)
                            || expr_writes_var_inner(b, name)
                            || expr_writes_var_inner(i, name)
                        {
                            return None;
                        }
                    }
                    _ => {}
                }
            }
            StmtKind::FieldAssign(b, _, v) => {
                if root_var_of_expr(b).as_deref() == Some(name)
                    || expr_writes_var_inner(b, name)
                    || expr_writes_var_inner(v, name)
                {
                    return None;
                }
            }
            StmtKind::IndexAssign(b, i, v) => {
                if root_var_of_expr(b).as_deref() == Some(name)
                    || expr_writes_var_inner(b, name)
                    || expr_writes_var_inner(i, name)
                    || expr_writes_var_inner(v, name)
                {
                    return None;
                }
            }
            StmtKind::Assert(e) | StmtKind::Expr(e) => {
                if expr_writes_var_inner(e, name) {
                    return None;
                }
            }
            StmtKind::Return(opt) => {
                if opt.as_ref().is_some_and(|e| expr_writes_var_inner(e, name)) {
                    return None;
                }
                return Some((delta, true));
            }
            StmtKind::If(c, then_b, else_b) => {
                if expr_writes_var_inner(c, name) {
                    return None;
                }
                let (dt, tt) = step_delta_of_var(then_b, name)?;
                let (de, te) = step_delta_of_var(else_b, name)?;
                if tt && te {
                    return Some((delta, true));
                } else if tt {
                    delta = delta.checked_add(de)?;
                } else if te {
                    delta = delta.checked_add(dt)?;
                } else if dt == de {
                    delta = delta.checked_add(dt)?;
                } else {
                    return None;
                }
            }
            StmtKind::Match(s, arms) => {
                if expr_writes_var_inner(s, name) {
                    return None;
                }
                let mut branch_delta: Option<i64> = None;
                for arm in arms {
                    let shadowed = matches!(
                        &arm.pattern,
                        Pattern::Variant(_, _, binds) if binds.iter().any(|b| b == name)
                    );
                    let (da, ta) = if shadowed {
                        (0, false)
                    } else {
                        step_delta_of_var(&arm.body, name)?
                    };
                    if !ta {
                        if let Some(prev) = branch_delta {
                            if prev != da {
                                return None;
                            }
                        } else {
                            branch_delta = Some(da);
                        }
                    }
                }
                if let Some(d) = branch_delta {
                    delta = delta.checked_add(d)?;
                } else {
                    return Some((delta, true));
                }
            }
            StmtKind::Arena(b) | StmtKind::Block(b) => {
                let (db, tb) = step_delta_of_var(b, name)?;
                delta = delta.checked_add(db)?;
                if tb {
                    return Some((delta, true));
                }
            }
            StmtKind::While(c, _, b) => {
                if expr_writes_var_inner(c, name) || stmts_write_var(b, name) {
                    return None;
                }
            }
            StmtKind::ForRange(v, s, e, _, _, b) => {
                if expr_writes_var_inner(s, name)
                    || expr_writes_var_inner(e, name)
                    || (v != name && stmts_write_var(b, name))
                {
                    return None;
                }
            }
            StmtKind::For(v, it, _, b) => {
                if expr_writes_var_inner(it, name) || (v != name && stmts_write_var(b, name)) {
                    return None;
                }
            }
            _ => return None,
        }
    }
    Some((delta, false))
}

fn for_loop_mutates_iter(
    iter: &Expr,
    iter_val: &SymVal,
    mods: &LoopModInfo,
    env: &SymEnv,
) -> bool {
    if let Some(root) = root_var_of_expr(iter) {
        if mods.rebinds.contains(&root)
            || mods.whole.contains(&root)
            || mods.indices_only.contains(&root)
            || mods.fields.contains_key(&root)
            || mods.field_indices_only.contains_key(&root)
        {
            return true;
        }
    }
    if let SymVal::Array { elem_ty, origins, .. } = iter_val {
        if mods.writes_collection {
            let mut touched: BTreeSet<&str> = BTreeSet::new();
            for s in &mods.whole {
                touched.insert(s.as_str());
            }
            for s in &mods.indices_only {
                touched.insert(s.as_str());
            }
            for s in &mods.rebinds {
                touched.insert(s.as_str());
            }
            for s in mods.fields.keys() {
                touched.insert(s.as_str());
            }
            for s in mods.field_indices_only.keys() {
                touched.insert(s.as_str());
            }
            for (a, _, _) in &mods.mut_call_args {
                touched.insert(a.as_str());
            }
            for name in touched {
                if let Some(val) = env.get(name) {
                    let mut slots = Vec::new();
                    collect_array_slots(val, &mut Vec::new(), &mut slots);
                    if slots
                        .iter()
                        .any(|(_, sty, sorigins)| origins_may_alias(origins, elem_ty, sorigins, sty))
                    {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn eval_block(
    stmts: &[Stmt],
    env: &mut SymEnv,
    ctx: &mut ProveCtx,
    path_cond: &mut String,
    record_overflow: bool,
) -> Result<bool, String> {
    eval_block_scoped(stmts, env, None, ctx, path_cond, false, record_overflow)
}

fn eval_block_scoped(
    stmts: &[Stmt],
    env: &mut SymEnv,
    old_env: Option<&SymEnv>,
    ctx: &mut ProveCtx,
    path_cond: &mut String,
    in_spec: bool,
    record_overflow: bool,
) -> Result<bool, String> {
    for stmt in stmts {
        if !in_spec {
            ctx.set_watches(env);
        }
        if in_spec {
            match &stmt.kind {
                StmtKind::Let(name, is_mut, _, expr) => {
                    if *is_mut {
                        return Err(format!("proof_unsupported: mutable local in specification at line {}", stmt.line));
                    }
                    let v = eval_expr(expr, env, old_env, ctx, path_cond, true, record_overflow)?;
                    if name != "_" {
                        env.declare(name.clone(), v);
                    }
                }
                StmtKind::LetTuple(binds, _, expr) => {
                    if binds.iter().any(|b| b.is_mut) {
                        return Err(format!("proof_unsupported: mutable local in specification at line {}", stmt.line));
                    }
                    let v = eval_expr(expr, env, old_env, ctx, path_cond, true, record_overflow)?;
                    match v {
                        SymVal::Tuple(elems) if elems.len() == binds.len() => {
                            for (b, ev) in binds.iter().zip(elems) {
                                if b.name != "_" {
                                    env.declare(b.name.clone(), ev);
                                }
                            }
                        }
                        _ => return Err(format!("tuple destructuring mismatch at line {}", stmt.line)),
                    }
                }
                StmtKind::Expr(e) => {
                    let _ = eval_expr(e, env, old_env, ctx, path_cond, true, record_overflow)?;
                }
                StmtKind::If(cond, then_b, else_b) => {
                    let cv = eval_expr(cond, env, old_env, ctx, path_cond, true, record_overflow)?;
                    let cs = cv.as_scalar()?.to_string();
                    let init_then_pc = conjoin(path_cond, &cs);
                    let init_else_pc = conjoin(path_cond, &format!("(not {cs})"));
                    let mut then_pc = init_then_pc.clone();
                    let mut else_pc = init_else_pc.clone();
                    let mut t_env = env.clone();
                    t_env.push_frame();
                    let mut e_env = env.clone();
                    e_env.push_frame();
                    let t_term = eval_block_scoped(then_b, &mut t_env, old_env, ctx, &mut then_pc, true, record_overflow)?;
                    t_env.pop_frame();
                    let e_term = eval_block_scoped(else_b, &mut e_env, old_env, ctx, &mut else_pc, true, record_overflow)?;
                    e_env.pop_frame();
                    if t_term || e_term {
                        return Err(format!("proof_unsupported: control flow in specification at line {}", stmt.line));
                    }
                    *env = SymEnv::ite(&cs, &t_env, &e_env)?;
                    if then_pc != init_then_pc || else_pc != init_else_pc {
                        *path_cond = format!("(or {then_pc} {else_pc})");
                    }
                }
                StmtKind::Match(scrut, arms) => {
                    let sv = eval_expr(scrut, env, old_env, ctx, path_cond, true, record_overflow)?;
                    let mut remaining_pc = path_cond.clone();
                    let mut live: Vec<(String, String, SymEnv)> = Vec::new();
                    for arm in arms {
                        let (mcond, mut arm_env, arm_old) = match_pattern(&arm.pattern, &sv, env, old_env, ctx)?;
                        let arm_guard = conjoin(&remaining_pc, &mcond);
                        let mut arm_pc = arm_guard.clone();
                        remaining_pc = conjoin(&remaining_pc, &format!("(not {mcond})"));
                        let terminated = eval_block_scoped(&arm.body, &mut arm_env, arm_old.as_ref(), ctx, &mut arm_pc, true, record_overflow)?;
                        arm_env.pop_frame();
                        if terminated {
                            return Err(format!("proof_unsupported: control flow in specification at line {}", stmt.line));
                        }
                        live.push((arm_guard, arm_pc, arm_env));
                    }
                    if let Some((_, mut merged_pc, mut merged_env)) = live.pop() {
                        for (guard, apc, aenv) in live.into_iter().rev() {
                            merged_pc = format!("(or {apc} {merged_pc})");
                            merged_env = SymEnv::ite(&guard, &aenv, &merged_env)?;
                        }
                        *env = merged_env;
                        *path_cond = merged_pc;
                    }
                }
                StmtKind::Block(inner) => {
                    env.push_frame();
                    let term = eval_block_scoped(inner, env, old_env, ctx, path_cond, true, record_overflow)?;
                    env.pop_frame();
                    if term {
                        return Err(format!("proof_unsupported: control flow in specification at line {}", stmt.line));
                    }
                }
                _ => {
                    return Err(format!("proof_unsupported: impure or control-flow statement in specification at line {}", stmt.line));
                }
            }
            continue;
        }
        match &stmt.kind {
            StmtKind::ScopedLet(..) | StmtKind::Handle(..) | StmtKind::Block(_) => return Err("scoped cleanup and handler blocks are unsupported in proofs".into()),
            StmtKind::Let(name, _, _, expr) => {
                let v = eval_expr(expr, env, None, ctx, path_cond, false, record_overflow)?;
                if name != "_" {
                    env.declare(name.clone(), v);
                }
            }
            StmtKind::Assign(name, expr) => {
                let v = eval_expr(expr, env, None, ctx, path_cond, false, record_overflow)?;
                env.assign(name, v)?;
            }
            StmtKind::LetTuple(binds, _, expr) => {
                let v = eval_expr(expr, env, None, ctx, path_cond, false, record_overflow)?;
                match v {
                    SymVal::Tuple(elems) if elems.len() == binds.len() => {
                        for (b, ev) in binds.iter().zip(elems) {
                            if b.name != "_" {
                                env.declare(b.name.clone(), ev);
                            }
                        }
                    }
                    _ => return Err(format!("tuple destructuring mismatch at line {}", stmt.line)),
                }
            }
            StmtKind::FieldAssign(base, field, val) => {
                let (root, mut steps) = peel_lval(base, 0, env, None, ctx, path_cond, record_overflow)?;
                steps.push(LvalStep::Field(field.clone()));
                let v = eval_assignment_rhs(&root, &steps, val, env, ctx, path_cond, record_overflow)?;
                write_resolved_lval(&root, &steps, stmt.line, v, env, ctx, path_cond, record_overflow, true)?;
            }
            StmtKind::IndexAssign(base, idx, val) => {
                let target = Expr {
                    id: stmt.line,
                    kind: ExprKind::Index(Box::new(base.clone()), Box::new(idx.clone())),
                    line: stmt.line,
                };
                let (root, steps) = peel_lval(&target, std::ptr::from_ref(stmt) as usize, env, None, ctx, path_cond, record_overflow)?;
                let v = eval_assignment_rhs(&root, &steps, val, env, ctx, path_cond, record_overflow)?;
                write_resolved_lval(&root, &steps, stmt.line, v, env, ctx, path_cond, record_overflow, true)?;
            }
            StmtKind::CompoundAssign(target, op, rhs) => {
                let stmt_ptr = std::ptr::from_ref(stmt) as usize;
                let lhs_expr = match target {
                    CompoundTarget::Var(name) => Expr { id: 0, kind: ExprKind::Var(name.clone()), line: stmt.line },
                    CompoundTarget::Field(base, field) => Expr {
                        id: 0,
                        kind: ExprKind::Field(Box::new(base.clone()), field.clone()),
                        line: stmt.line,
                    },
                    CompoundTarget::Index(base, idx) => Expr {
                        id: idx.id,
                        kind: ExprKind::Index(Box::new(base.clone()), Box::new(idx.clone())),
                        line: stmt.line,
                    },
                };
                let (root, steps) = peel_lval(&lhs_expr, stmt_ptr, env, None, ctx, path_cond, record_overflow)?;
                let lv = read_resolved_lval(&root, &steps, env, ctx, path_cond, record_overflow)?;
                let mark = ctx.array_mutations.len();
                let rv = eval_assignment_rhs(&root, &steps, rhs, env, ctx, path_cond, record_overflow)?;
                ctx.check_captured_unmutated(mark, &lv, "compound assignment RHS")?;
                let bin = Expr {
                    id: 0,
                    kind: ExprKind::Binary(*op, Box::new(lhs_expr), Box::new(rhs.clone())),
                    line: stmt.line,
                };
                let v = eval_binary(*op, lv, rv, &bin, ctx, path_cond, false, record_overflow, stmt_ptr)?;
                write_resolved_lval(&root, &steps, stmt.line, v, env, ctx, path_cond, record_overflow, true)?;
            }
            StmtKind::Break | StmtKind::Continue => {
                return Err(format!("break and continue at line {} are not symbolically proved yet", stmt.line));
            }
            StmtKind::Assert(expr) => {
                let v = eval_expr(expr, env, None, ctx, path_cond, false, record_overflow)?;
                let s = v.as_scalar()?.to_string();
                ctx.set_watches(env);
                ctx.push_obligation(
                    format!("assert at line {}: {}", stmt.line, expr.fmt_clean()),
                    format!("(=> {path_cond} {s})"),
                );
                *path_cond = conjoin(path_cond, &s);
            }
            StmtKind::Return(opt) => {
                let rv = match opt {
                    Some(e) => eval_expr(e, env, None, ctx, path_cond, false, record_overflow)?,
                    None => SymVal::Int("0".into(), IntKind::I64),
                };
                ctx.returns.push(ReturnPath {
                    path_cond: path_cond.clone(),
                    ret_val: rv,
                    post_env: env.clone(),
                });
                return Ok(true);
            }
            StmtKind::If(cond, then_b, else_b) => {
                let cv = eval_expr(cond, env, None, ctx, path_cond, false, record_overflow)?;
                let cs = cv.as_scalar()?.to_string();
                let init_then_pc = conjoin(path_cond, &cs);
                let init_else_pc = conjoin(path_cond, &format!("(not {cs})"));
                let mut then_pc = init_then_pc.clone();
                let mut else_pc = init_else_pc.clone();
                let mut t_env = env.clone();
                t_env.push_frame();
                let mut e_env = env.clone();
                e_env.push_frame();
                let t_term = eval_block(then_b, &mut t_env, ctx, &mut then_pc, record_overflow)?;
                t_env.pop_frame();
                let e_term = eval_block(else_b, &mut e_env, ctx, &mut else_pc, record_overflow)?;
                e_env.pop_frame();
                if t_term && e_term {
                    return Ok(true);
                }
                if t_term && !e_term {
                    *env = e_env;
                    *path_cond = else_pc;
                } else if !t_term && e_term {
                    *env = t_env;
                    *path_cond = then_pc;
                } else {
                    *env = SymEnv::ite(&cs, &t_env, &e_env)?;
                    if then_pc != init_then_pc || else_pc != init_else_pc {
                        *path_cond = format!("(or {then_pc} {else_pc})");
                    }
                }
            }
            StmtKind::While(cond, invariants, body) => {
                if ctx.quantifier_depth > 0 {
                    return Err(format!("proof_unsupported: loop inside quantified call at line {}", stmt.line));
                }
                if invariants.is_empty() {
                    return Err(format!("while loop at line {} requires at least one `invariant` clause to be proved", stmt.line));
                }
                let entry_old = ctx.entry_snapshot.clone();
                let mut dummy_pc = "true".to_string();
                for inv in invariants {
                    let mut inv_env = env.clone();
                    let inv_mark = ctx.safety_mark();
                    let iv = eval_expr(inv, &mut inv_env, entry_old.as_deref(), ctx, &mut dummy_pc, true, true)?;
                    let inv_safety = ctx.capture_safety(inv_mark);
                    record_trap_checks(
                        ctx,
                        format!("loop invariant base case trap check at line {}: {}", inv.line, inv.fmt_clean()),
                        path_cond,
                        inv_safety,
                    );
                    let is = iv.as_scalar()?.to_string();
                    ctx.push_obligation(
                        format!("loop invariant base case at line {}: {}", inv.line, inv.fmt_clean()),
                        format!("(=> {path_cond} {is})"),
                    );
                }

                let mut mods = LoopModInfo::default();
                collect_modified_vars(body, ctx.funcs, ctx.type_info, &HashSet::new(), &mut mods);
                collect_modified_in_expr(cond, ctx.funcs, ctx.type_info, &HashSet::new(), &HashMap::new(), &mut mods);
                let mut mod_names: BTreeSet<String> = BTreeSet::new();
                mod_names.extend(mods.whole.iter().cloned());
                mod_names.extend(mods.indices_only.iter().cloned());
                mod_names.extend(mods.fields.keys().cloned());
                mod_names.extend(mods.field_indices_only.keys().cloned());
                let modified: Vec<String> = mod_names.into_iter().filter(|k| env.contains_key(k)).collect();
                let loop_id = ctx.next_id();

                let mut step_env = env.clone();
                let step_synced = havoc_loop_env(&format!("$loop_{loop_id}"), &modified, &mods, env, &mut step_env, ctx)?;
                let mut step_pc = path_cond.clone();
                for inv in invariants {
                    let mut inv_env = step_env.clone();
                    let iv = eval_expr(inv, &mut inv_env, entry_old.as_deref(), ctx, &mut dummy_pc, true, false)?;
                    let is = iv.as_scalar()?.to_string();
                    step_pc = conjoin(&step_pc, &is);
                }
                ctx.set_watches(&step_env);
                let arr_mark = ctx.array_mutations.len();
                let len_mark = ctx.array_len_mutations.len();
                let cond_step_val = eval_expr(cond, &mut step_env, None, ctx, &mut step_pc, false, record_overflow)?;
                let cond_step_smt = cond_step_val.as_scalar()?.to_string();
                step_pc = conjoin(&step_pc, &cond_step_smt);

                let saved_returns = std::mem::take(&mut ctx.returns);
                step_env.push_frame();
                let step_term = eval_block(body, &mut step_env, ctx, &mut step_pc, record_overflow)?;
                step_env.pop_frame();
                let loop_returns = std::mem::replace(&mut ctx.returns, saved_returns);
                ctx.returns.extend(loop_returns);
                check_loop_mutations_covered(arr_mark, len_mark, env, &modified, &mods, &step_synced, ctx, stmt.line)?;

                if !step_term {
                    ctx.set_watches(&step_env);
                    for inv in invariants {
                        let mut inv_env = step_env.clone();
                        let inv_mark = ctx.safety_mark();
                        let iv = eval_expr(inv, &mut inv_env, entry_old.as_deref(), ctx, &mut dummy_pc, true, true)?;
                        let inv_safety = ctx.capture_safety(inv_mark);
                        record_trap_checks(
                            ctx,
                            format!("loop invariant inductive step trap check at line {}: {}", inv.line, inv.fmt_clean()),
                            &step_pc,
                            inv_safety,
                        );
                        let is = iv.as_scalar()?.to_string();
                        ctx.push_obligation(
                            format!("loop invariant inductive step at line {}: {}", inv.line, inv.fmt_clean()),
                            format!("(=> {step_pc} {is})"),
                        );
                    }
                }

                let pre_env = env.clone();
                havoc_loop_env(&format!("$exit_{loop_id}"), &modified, &mods, &pre_env, env, ctx)?;
                for inv in invariants {
                    let mut inv_env = env.clone();
                    let iv = eval_expr(inv, &mut inv_env, entry_old.as_deref(), ctx, &mut dummy_pc, true, false)?;
                    let is = iv.as_scalar()?.to_string();
                    *path_cond = conjoin(path_cond, &is);
                }
                ctx.set_watches(env);
                let cond_exit_val = eval_expr(cond, env, None, ctx, path_cond, false, record_overflow)?;
                let cond_exit_smt = cond_exit_val.as_scalar()?.to_string();
                *path_cond = conjoin(path_cond, &format!("(not {cond_exit_smt})"));
            }
            StmtKind::ForRange(var, start, end, inclusive, invariants, body) => {
                let sv = eval_expr(start, env, None, ctx, path_cond, false, record_overflow)?;
                let ev = eval_expr(end, env, None, ctx, path_cond, false, record_overflow)?;
                let elem_kind = sv.int_kind();
                let lo_s = sv.as_scalar()?.to_string();
                let hi_s = ev.as_scalar()?.to_string();

                if invariants.is_empty() {
                    if let (Some(lo_c), Some(hi_c)) = (eval_const_int(start), eval_const_int(end)) {
                        let count = if *inclusive {
                            if hi_c >= lo_c { hi_c - lo_c + 1 } else { 0 }
                        } else if hi_c > lo_c {
                            hi_c - lo_c
                        } else {
                            0
                        };
                        if count <= 16 {
                            for offset in 0..count {
                                let k = lo_c + offset;
                                env.push_frame();
                                env.declare(var.clone(), SymVal::Int(smt_int(k), elem_kind));
                                let term = eval_block(body, env, ctx, path_cond, record_overflow)?;
                                env.pop_frame();
                                if term {
                                    return Ok(true);
                                }
                            }
                            continue;
                        }
                    }
                    return Err(format!(
                        "for loop at line {} requires at least one `invariant` clause (or constant range <= 16)",
                        stmt.line
                    ));
                }

                if ctx.quantifier_depth > 0 {
                    return Err(format!("proof_unsupported: loop inside quantified call at line {}", stmt.line));
                }

                let entry_old = ctx.entry_snapshot.clone();
                let end_bound = if *inclusive {
                    format!("(+ {hi_s} 1)")
                } else {
                    hi_s.clone()
                };
                let non_empty = format!("(< {lo_s} {end_bound})");
                let mut dummy_pc = "true".to_string();

                let mut base_env = env.clone();
                base_env.push_frame();
                base_env.declare(var.clone(), SymVal::Int(lo_s.clone(), elem_kind));
                ctx.set_watches(&base_env);
                let base_pc = conjoin(path_cond, &non_empty);
                for inv in invariants {
                    let mut inv_env = base_env.clone();
                    let inv_mark = ctx.safety_mark();
                    let iv = eval_expr(inv, &mut inv_env, entry_old.as_deref(), ctx, &mut dummy_pc, true, true)?;
                    let inv_safety = ctx.capture_safety(inv_mark);
                    record_trap_checks(
                        ctx,
                        format!("for-loop invariant base case trap check at line {}: {}", inv.line, inv.fmt_clean()),
                        &base_pc,
                        inv_safety,
                    );
                    let is = iv.as_scalar()?.to_string();
                    ctx.push_obligation(
                        format!("for-loop invariant base case at line {}: {}", inv.line, inv.fmt_clean()),
                        format!("(=> {base_pc} {is})"),
                    );
                }

                let mut mods = LoopModInfo::default();
                let mut loop_shadowed = HashSet::new();
                loop_shadowed.insert(var.clone());
                collect_modified_vars(body, ctx.funcs, ctx.type_info, &loop_shadowed, &mut mods);
                let mut mod_names: BTreeSet<String> = BTreeSet::new();
                mod_names.extend(mods.whole.iter().cloned());
                mod_names.extend(mods.indices_only.iter().cloned());
                mod_names.extend(mods.fields.keys().cloned());
                mod_names.extend(mods.field_indices_only.keys().cloned());
                let modified: Vec<String> = mod_names
                    .into_iter()
                    .filter(|k| k != var && env.contains_key(k))
                    .collect();
                let loop_id = ctx.next_id();

                let mut step_env = env.clone();
                let step_synced = havoc_loop_env(&format!("$for_{loop_id}"), &modified, &mods, env, &mut step_env, ctx)?;
                let step_var = ctx.declare_sym(&format!("$for${loop_id}$b${var}"), &elem_kind.to_type(), true);
                let step_var_s = step_var.as_scalar()?.to_string();
                step_env.push_frame();
                step_env.declare(var.clone(), step_var);

                let mut step_pc = conjoin(path_cond, &format!("(and (<= {lo_s} {step_var_s}) (< {step_var_s} {end_bound}))"));
                for inv in invariants {
                    let mut inv_env = step_env.clone();
                    let iv = eval_expr(inv, &mut inv_env, entry_old.as_deref(), ctx, &mut dummy_pc, true, false)?;
                    let is = iv.as_scalar()?.to_string();
                    step_pc = conjoin(&step_pc, &is);
                }

                let arr_mark = ctx.array_mutations.len();
                let len_mark = ctx.array_len_mutations.len();
                let saved_returns = std::mem::take(&mut ctx.returns);
                step_env.push_frame();
                let step_term = eval_block(body, &mut step_env, ctx, &mut step_pc, record_overflow)?;
                step_env.pop_frame();
                let loop_returns = std::mem::replace(&mut ctx.returns, saved_returns);
                ctx.returns.extend(loop_returns);
                check_loop_mutations_covered(arr_mark, len_mark, env, &modified, &mods, &step_synced, ctx, stmt.line)?;

                if !step_term {
                    ctx.set_watches(&step_env);
                    step_env.declare(var.clone(), SymVal::Int(format!("(+ {step_var_s} 1)"), elem_kind));
                    for inv in invariants {
                        let mut inv_env = step_env.clone();
                        let inv_mark = ctx.safety_mark();
                        let iv = eval_expr(inv, &mut inv_env, entry_old.as_deref(), ctx, &mut dummy_pc, true, true)?;
                        let inv_safety = ctx.capture_safety(inv_mark);
                        record_trap_checks(
                            ctx,
                            format!("for-loop invariant inductive step trap check at line {}: {}", inv.line, inv.fmt_clean()),
                            &step_pc,
                            inv_safety,
                        );
                        let is = iv.as_scalar()?.to_string();
                        ctx.push_obligation(
                            format!("for-loop invariant inductive step at line {}: {}", inv.line, inv.fmt_clean()),
                            format!("(=> {step_pc} {is})"),
                        );
                    }
                }

                let pre_env = env.clone();
                let mut exit_inv_env = pre_env.clone();
                let synced = havoc_loop_env(&format!("$forexit_{loop_id}"), &modified, &mods, &pre_env, &mut exit_inv_env, ctx)?;
                merge_loop_exit_env(env, &pre_env, &exit_inv_env, &non_empty, &modified, &synced)?;
                exit_inv_env.push_frame();
                exit_inv_env.declare(var.clone(), SymVal::Int(end_bound, elem_kind));
                for inv in invariants {
                    let mut inv_env = exit_inv_env.clone();
                    let iv = eval_expr(inv, &mut inv_env, entry_old.as_deref(), ctx, &mut dummy_pc, true, false)?;
                    let is = iv.as_scalar()?.to_string();
                    *path_cond = conjoin(path_cond, &format!("(=> {non_empty} {is})"));
                }
            }
            StmtKind::For(var, iter, invariants, body) => {
                if ctx.quantifier_depth > 0 {
                    return Err(format!("proof_unsupported: loop inside quantified call at line {}", stmt.line));
                }
                let iter_val = eval_expr(iter, env, None, ctx, path_cond, false, record_overflow)?;
                let (iter_data, iter_len) = match &iter_val {
                    SymVal::Array { data, len, .. } => (data.clone(), len.clone()),
                    SymVal::FixedArray { data, len, .. } => (data.clone(), len.to_string()),
                    _ => {
                        return Err(format!(
                            "for-in collection loop at line {} over unsupported iterable is not symbolically proved yet",
                            stmt.line
                        ));
                    }
                };

                let mut mods = LoopModInfo::default();
                let mut loop_shadowed = HashSet::new();
                loop_shadowed.insert(var.clone());
                collect_modified_vars(body, ctx.funcs, ctx.type_info, &loop_shadowed, &mut mods);
                if for_loop_mutates_iter(iter, &iter_val, &mods, env) {
                    return Err(format!(
                        "for-in loop at line {} mutates iterated collection",
                        stmt.line
                    ));
                }

                let mut mod_names: BTreeSet<String> = BTreeSet::new();
                mod_names.extend(mods.whole.iter().cloned());
                mod_names.extend(mods.indices_only.iter().cloned());
                mod_names.extend(mods.fields.keys().cloned());
                mod_names.extend(mods.field_indices_only.keys().cloned());
                let modified: Vec<String> = mod_names
                    .into_iter()
                    .filter(|k| k != var && env.contains_key(k))
                    .collect();

                let mut counters: Vec<String> = Vec::new();
                for v in &modified {
                    if mods.mut_call_args.iter().any(|(arg, _, _)| arg == v) {
                        continue;
                    }
                    if let Some(SymVal::Int(init_s, _)) = env.get(v) {
                        if init_s == "0" && step_delta_of_var(body, v) == Some((1, false)) {
                            counters.push(v.clone());
                        }
                    }
                }

                let entry_old = ctx.entry_snapshot.clone();
                let non_empty = format!("(< 0 {iter_len})");
                let mut dummy_pc = "true".to_string();

                let mut base_env = env.clone();
                base_env.push_frame();
                if var != "_" {
                    base_env.declare(var.clone(), iter_data.select("0"));
                }
                for inv in invariants {
                    let uses_item = var != "_" && expr_mentions_var(inv, var);
                    let base_guard = if uses_item {
                        ctx.set_watches(&base_env);
                        conjoin(path_cond, &non_empty)
                    } else {
                        ctx.set_watches(env);
                        path_cond.clone()
                    };
                    let mut inv_env = if uses_item { base_env.clone() } else { env.clone() };
                    let inv_mark = ctx.safety_mark();
                    let iv = eval_expr(inv, &mut inv_env, entry_old.as_deref(), ctx, &mut dummy_pc, true, true)?;
                    let inv_safety = ctx.capture_safety(inv_mark);
                    record_trap_checks(
                        ctx,
                        format!("for-loop invariant base case trap check at line {}: {}", inv.line, inv.fmt_clean()),
                        &base_guard,
                        inv_safety,
                    );
                    let is = iv.as_scalar()?.to_string();
                    ctx.push_obligation(
                        format!("for-loop invariant base case at line {}: {}", inv.line, inv.fmt_clean()),
                        format!("(=> {base_guard} {is})"),
                    );
                }

                let loop_id = ctx.next_id();
                let mut step_env = env.clone();
                let step_synced = havoc_loop_env(&format!("$foreach_{loop_id}"), &modified, &mods, env, &mut step_env, ctx)?;
                let step_idx = ctx.declare_sym(&format!("$foreach${loop_id}$idx"), &Type::I64, false);
                let step_idx_s = step_idx.as_scalar()?.to_string();
                step_env.push_frame();
                if var != "_" {
                    step_env.declare(var.clone(), iter_data.select(&step_idx_s));
                }

                let mut step_pc = conjoin(path_cond, &format!("(and (<= 0 {step_idx_s}) (< {step_idx_s} {iter_len}))"));
                for cname in &counters {
                    let c_step_s = step_env.get(cname).unwrap().as_scalar()?.to_string();
                    step_pc = conjoin(&step_pc, &format!("(= {c_step_s} {step_idx_s})"));
                }
                for inv in invariants {
                    let mut inv_env = step_env.clone();
                    let iv = eval_expr(inv, &mut inv_env, entry_old.as_deref(), ctx, &mut dummy_pc, true, false)?;
                    let is = iv.as_scalar()?.to_string();
                    step_pc = conjoin(&step_pc, &is);
                }

                let arr_mark = ctx.array_mutations.len();
                let len_mark = ctx.array_len_mutations.len();
                let saved_returns = std::mem::take(&mut ctx.returns);
                step_env.push_frame();
                let step_term = eval_block(body, &mut step_env, ctx, &mut step_pc, record_overflow)?;
                step_env.pop_frame();
                let loop_returns = std::mem::replace(&mut ctx.returns, saved_returns);
                ctx.returns.extend(loop_returns);
                if ctx.array_mutated_since(arr_mark, &iter_val) {
                    return Err(format!(
                        "for-in loop at line {} mutates iterated collection",
                        stmt.line
                    ));
                }
                check_loop_mutations_covered(arr_mark, len_mark, env, &modified, &mods, &step_synced, ctx, stmt.line)?;

                if !step_term {
                    ctx.set_watches(&step_env);
                    let next_idx = format!("(+ {step_idx_s} 1)");
                    for cname in &counters {
                        let c_after = step_env.get(cname).unwrap().as_scalar()?.to_string();
                        ctx.push_obligation(
                            format!("for-loop counter inductive step at line {}: {cname}", stmt.line),
                            format!("(=> {step_pc} (= {c_after} {next_idx}))"),
                        );
                    }
                    let cont_pc = conjoin(&step_pc, &format!("(< {next_idx} {iter_len})"));
                    let mut next_item_env = step_env.clone();
                    if var != "_" {
                        next_item_env.declare(var.clone(), iter_data.select(&next_idx));
                    }
                    for inv in invariants {
                        let uses_item = var != "_" && expr_mentions_var(inv, var);
                        let inv_guard = if uses_item { &cont_pc } else { &step_pc };
                        let mut inv_env = if uses_item { next_item_env.clone() } else { step_env.clone() };
                        ctx.set_watches(&inv_env);
                        let inv_mark = ctx.safety_mark();
                        let iv = eval_expr(inv, &mut inv_env, entry_old.as_deref(), ctx, &mut dummy_pc, true, true)?;
                        let inv_safety = ctx.capture_safety(inv_mark);
                        record_trap_checks(
                            ctx,
                            format!("for-loop invariant inductive step trap check at line {}: {}", inv.line, inv.fmt_clean()),
                            inv_guard,
                            inv_safety,
                        );
                        let is = iv.as_scalar()?.to_string();
                        ctx.push_obligation(
                            format!("for-loop invariant inductive step at line {}: {}", inv.line, inv.fmt_clean()),
                            format!("(=> {inv_guard} {is})"),
                        );
                    }
                }

                if step_term {
                    *path_cond = conjoin(path_cond, &format!("(not {non_empty})"));
                } else {
                    let pre_env = env.clone();
                    let mut exit_inv_env = pre_env.clone();
                    let synced = havoc_loop_env(
                        &format!("$foreachexit_{loop_id}"),
                        &modified,
                        &mods,
                        &pre_env,
                        &mut exit_inv_env,
                        ctx,
                    )?;
                    merge_loop_exit_env(env, &pre_env, &exit_inv_env, &non_empty, &modified, &synced)?;
                    for cname in &counters {
                        let c_exit_s = exit_inv_env.get(cname).unwrap().as_scalar()?.to_string();
                        *path_cond = conjoin(path_cond, &format!("(=> {non_empty} (= {c_exit_s} {iter_len}))"));
                    }
                    for inv in invariants {
                        if var != "_" && expr_mentions_var(inv, var) {
                            continue;
                        }
                        let mut inv_env = exit_inv_env.clone();
                        let iv = eval_expr(inv, &mut inv_env, entry_old.as_deref(), ctx, &mut dummy_pc, true, false)?;
                        let is = iv.as_scalar()?.to_string();
                        *path_cond = conjoin(path_cond, &format!("(=> {non_empty} {is})"));
                    }
                }
            }
            StmtKind::Match(scrut, arms) => {
                let sv = eval_expr(scrut, env, None, ctx, path_cond, false, record_overflow)?;
                let mut remaining_pc = path_cond.clone();
                let mut live: Vec<(String, String, SymEnv)> = Vec::new();
                for arm in arms {
                    let (mcond, mut arm_env, _) = match_pattern(&arm.pattern, &sv, env, None, ctx)?;
                    let arm_guard = conjoin(&remaining_pc, &mcond);
                    let mut arm_pc = arm_guard.clone();
                    remaining_pc = conjoin(&remaining_pc, &format!("(not {mcond})"));
                    let terminated = eval_block(&arm.body, &mut arm_env, ctx, &mut arm_pc, record_overflow)?;
                    arm_env.pop_frame();
                    if !terminated {
                        live.push((arm_guard, arm_pc, arm_env));
                    }
                }
                if live.is_empty() {
                    return Ok(true);
                }
                let (_, mut merged_pc, mut merged_env) = live.pop().unwrap();
                for (guard, apc, aenv) in live.into_iter().rev() {
                    merged_pc = format!("(or {apc} {merged_pc})");
                    merged_env = SymEnv::ite(&guard, &aenv, &merged_env)?;
                }
                *env = merged_env;
                *path_cond = merged_pc;
            }
            StmtKind::Arena(body) => {
                env.push_frame();
                let term = eval_block(body, env, ctx, path_cond, record_overflow)?;
                env.pop_frame();
                if term {
                    return Ok(true);
                }
            }
            StmtKind::Scope(_) | StmtKind::Spawn(_, _) | StmtKind::Lock { .. } => {
                return Err("concurrency constructs are not symbolically proved".into());
            }
            StmtKind::Defer(_) => return Err("defer is not symbolically proved yet".into()),
            StmtKind::WhileLet { .. } => return Err("while let loops are not symbolically proved yet".into()),
            StmtKind::Expr(e) => {
                let _ = eval_expr(e, env, None, ctx, path_cond, false, record_overflow)?;
            }
        }
    }
    Ok(false)
}

fn resolve_z3() -> PathBuf {
    if let Some(env_z3) = std::env::var_os("MAGIC_Z3") {
        if !env_z3.is_empty() {
            return PathBuf::from(env_z3);
        }
    }
    let names: &[&str] = if cfg!(windows) { &["z3.exe", "z3"] } else { &["z3"] };
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for name in names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return candidate;
                }
            }
            if let Some(parent) = dir.parent() {
                let lib_dir = parent.join("lib").join("magic");
                for name in names {
                    let candidate = lib_dir.join(name);
                    if candidate.is_file() {
                        return candidate;
                    }
                }
            }
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        if !home.is_empty() {
            let home_bin = PathBuf::from(home).join(".magic").join("bin");
            for name in names {
                let candidate = home_bin.join(name);
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
    }
    PathBuf::from("z3")
}

fn z3_timeout_ms() -> u64 {
    std::env::var("MAGIC_Z3_TIMEOUT_MS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(5000)
}

struct Z3Session {
    child: Child,
    stdin: Option<BufWriter<ChildStdin>>,
    rx: Receiver<Result<String, String>>,
    timeout_ms: u64,
    query_seq: u64,
    logic: &'static str,
    broken: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProveLogic {
    Lia,
    All,
}

impl ProveLogic {
    fn label(self) -> &'static str {
        match self {
            ProveLogic::Lia => "QF_LIA",
            ProveLogic::All => "ALL",
        }
    }
}

fn logic_is_lia(text: &str) -> bool {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i < len {
        let b = bytes[i];
        if matches!(b, b'"' | b'|' | b'.') {
            return false;
        }
        if b.is_ascii_whitespace() || b == b'(' || b == b')' {
            i += 1;
            continue;
        }
        let start = i;
        while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'(' && bytes[i] != b')' {
            if matches!(bytes[i], b'"' | b'|' | b'.') {
                return false;
            }
            i += 1;
        }
        let tok = &text[start..i];
        if matches!(
            tok,
            "forall"
                | "exists"
                | "select"
                | "store"
                | "BitVec"
                | "Array"
                | "String"
                | "Real"
                | "IntInt"
                | "to_int"
                | "to_real"
                | "abs"
                | "div"
                | "mod"
                | "concat"
                | "ite"
                | "lambda"
        ) || tok.starts_with("bv")
            || tok.contains("IntInt")
        {
            return false;
        }
    }
    true
}

fn collect_smt_symbols<'a>(s: &'a str, out: &mut HashSet<&'a str>) {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() || b == b'(' || b == b')' {
            i += 1;
            continue;
        }
        if b == b'"' {
            i += 1;
            while i < len {
                if bytes[i] == b'"' {
                    if i + 1 < len && bytes[i + 1] == b'"' {
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            continue;
        }
        if b == b'|' {
            let start = i;
            i += 1;
            while i < len && bytes[i] != b'|' {
                i += 1;
            }
            if i < len {
                i += 1;
            }
            out.insert(&s[start..i]);
            continue;
        }
        let start = i;
        while i < len
            && !bytes[i].is_ascii_whitespace()
            && !matches!(bytes[i], b'(' | b')' | b'"' | b'|')
        {
            i += 1;
        }
        out.insert(&s[start..i]);
    }
}

fn decl_symbol(line: &str) -> Option<&str> {
    let inner = line.trim().strip_prefix("(declare-const ")?.strip_suffix(')')?.trim();
    let (name, _) = parse_sexp_token(inner, 0).ok()?;
    (!name.is_empty() && !name.starts_with('(')).then_some(name)
}

fn int_decl_symbol(line: &str) -> Option<&str> {
    let inner = line.trim().strip_prefix("(declare-const ")?.strip_suffix(')')?.trim();
    let (name, pos) = parse_sexp_token(inner, 0).ok()?;
    let sort = inner[pos..].trim();
    (sort == "Int" && !name.is_empty() && !name.starts_with('(')).then_some(name)
}

fn prune_unused_decls(ctx: &mut ProveCtx, req_asserts: &[String]) {
    if ctx.decls.is_empty() {
        return;
    }
    let mut used: HashSet<&str> = HashSet::with_capacity(ctx.decls.len() * 2);
    for part in ctx.bounds.iter().chain(req_asserts.iter()) {
        collect_smt_symbols(part, &mut used);
    }
    for (_, formula) in &ctx.obligations {
        collect_smt_symbols(formula, &mut used);
    }
    for watch in ctx.watched.iter().chain(ctx.current_watches.iter()) {
        collect_smt_symbols(&watch.expr, &mut used);
    }
    for watches in ctx.obligation_watches.values() {
        for watch in watches {
            collect_smt_symbols(&watch.expr, &mut used);
        }
    }
    ctx.decls.retain(|line| decl_symbol(line).is_none_or(|sym| used.contains(sym)));
}

fn classify_logic(ctx: &ProveCtx, req_asserts: &[String]) -> ProveLogic {
    if ctx.quantifier_depth > 0 {
        return ProveLogic::All;
    }
    let check_text = |t: &str| !logic_is_lia(t) || nonlinear_mul(t);
    for t in ctx.decls.iter().chain(ctx.bounds.iter()).chain(req_asserts.iter()) {
        if check_text(t) {
            return ProveLogic::All;
        }
    }
    for (_, f) in &ctx.obligations {
        if check_text(f) {
            return ProveLogic::All;
        }
    }
    for w in ctx.watched.iter().chain(ctx.current_watches.iter()) {
        if check_text(&w.expr) {
            return ProveLogic::All;
        }
    }
    for ws in ctx.obligation_watches.values() {
        for w in ws {
            if check_text(&w.expr) {
                return ProveLogic::All;
            }
        }
    }
    ProveLogic::Lia
}

fn nonlinear_mul(t: &str) -> bool {
    let bytes = t.as_bytes();
    if !bytes.contains(&b'*') {
        return false;
    }
    let len = bytes.len();
    let mut i = 0;
    while i < len {
        if bytes[i] != b'(' {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < len && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if j < len && bytes[j] == b'*' && (j + 1 >= len || bytes[j + 1].is_ascii_whitespace() || bytes[j + 1] == b'(') {
            let mut rest = t[j + 1..].trim_start();
            let mut nonconst = 0usize;
            while !rest.is_empty() && !rest.starts_with(')') {
                let Ok((tok, next)) = parse_sexp_token(rest, 0) else {
                    break;
                };
                if !is_const_int(tok) {
                    nonconst += 1;
                    if nonconst >= 2 {
                        return true;
                    }
                }
                rest = rest[next..].trim_start();
            }
            i = j + 1;
        } else {
            i += 1;
        }
    }
    false
}

fn is_const_int(t: &str) -> bool {
    parse_smt_int(t).is_some()
}

fn sexp_end(t: &str) -> Option<usize> {
    parse_sexp_token(t, 0).ok().map(|(_, n)| n)
}

fn parse_smt_int(t: &str) -> Option<i128> {
    let t = t.trim();
    if let Ok(n) = t.parse::<i128>() {
        return Some(n);
    }
    if let Some(d) = t.strip_prefix("(- ") {
        let inner = d.strip_suffix(')')?.trim();
        let n = inner.parse::<i128>().ok()?;
        return n.checked_neg();
    }
    None
}

fn split_sexp_args(inner: &str) -> Option<Vec<&str>> {
    let mut args = Vec::new();
    let mut rest = inner.trim_start();
    while !rest.is_empty() {
        let (tok, next) = parse_sexp_token(rest, 0).ok()?;
        args.push(tok);
        rest = rest[next..].trim_start();
    }
    Some(args)
}

fn parse_sexp_call(t: &str) -> Option<(&str, &str)> {
    let t = t.trim();
    if !t.starts_with('(') || !t.ends_with(')') {
        return None;
    }
    if sexp_end(t)? != t.len() {
        return None;
    }
    let inner = t[1..t.len() - 1].trim();
    let (op, pos) = parse_sexp_token(inner, 0).ok()?;
    Some((op, inner[pos..].trim_start()))
}

fn eval_ground_int(t: &str) -> Option<i128> {
    let t = t.trim();
    if let Some(n) = parse_smt_int(t) {
        return Some(n);
    }
    let (op, rest) = parse_sexp_call(t)?;
    let args = split_sexp_args(rest)?;
    match op {
        "+" => {
            let mut acc = 0i128;
            for a in args {
                acc = acc.checked_add(eval_ground_int(a)?)?;
            }
            Some(acc)
        }
        "-" => {
            if args.is_empty() {
                return None;
            }
            let first = eval_ground_int(args[0])?;
            if args.len() == 1 {
                return first.checked_neg();
            }
            let mut acc = first;
            for a in &args[1..] {
                acc = acc.checked_sub(eval_ground_int(a)?)?;
            }
            Some(acc)
        }
        "*" => {
            let mut acc = 1i128;
            for a in args {
                acc = acc.checked_mul(eval_ground_int(a)?)?;
            }
            Some(acc)
        }
        _ => None,
    }
}

#[derive(Clone, PartialEq, Eq)]
struct AffExpr {
    constant: i128,
    terms: Vec<(usize, i128)>,
}

impl AffExpr {
    fn from_const(c: i128) -> Self {
        Self { constant: c, terms: Vec::new() }
    }

    fn from_var(v: usize) -> Self {
        Self { constant: 0, terms: vec![(v, 1)] }
    }

    fn add_scaled(&mut self, other: &Self, sign: i128) -> Option<()> {
        let dc = other.constant.checked_mul(sign)?;
        self.constant = self.constant.checked_add(dc)?;
        for &(v, c) in &other.terms {
            let sc = c.checked_mul(sign)?;
            if sc == 0 {
                continue;
            }
            match self.terms.binary_search_by_key(&v, |&(id, _)| id) {
                Ok(pos) => {
                    let nv = self.terms[pos].1.checked_add(sc)?;
                    if nv == 0 {
                        self.terms.remove(pos);
                    } else {
                        self.terms[pos].1 = nv;
                    }
                }
                Err(pos) => {
                    self.terms.insert(pos, (v, sc));
                }
            }
        }
        Some(())
    }

    fn neg(&self) -> Option<Self> {
        let constant = self.constant.checked_neg()?;
        let mut terms = Vec::with_capacity(self.terms.len());
        for &(v, c) in &self.terms {
            terms.push((v, c.checked_neg()?));
        }
        Some(Self { constant, terms })
    }

    fn add_const(&self, delta: i128) -> Option<Self> {
        Some(Self {
            constant: self.constant.checked_add(delta)?,
            terms: self.terms.clone(),
        })
    }
}

fn parse_aff(t: &str, var_map: &HashMap<&str, usize>) -> Option<AffExpr> {
    let t = t.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(n) = parse_smt_int(t) {
        return Some(AffExpr::from_const(n));
    }
    if let Some(&id) = var_map.get(t) {
        return Some(AffExpr::from_var(id));
    }
    let (op, rest) = parse_sexp_call(t)?;
    match op {
        "+" => {
            let args = split_sexp_args(rest)?;
            let mut acc = AffExpr::from_const(0);
            for a in args {
                let sub = parse_aff(a, var_map)?;
                acc.add_scaled(&sub, 1)?;
            }
            Some(acc)
        }
        "-" => {
            let args = split_sexp_args(rest)?;
            if args.is_empty() {
                return None;
            }
            let first = parse_aff(args[0], var_map)?;
            if args.len() == 1 {
                return first.neg();
            }
            let mut acc = first;
            for a in &args[1..] {
                let sub = parse_aff(a, var_map)?;
                acc.add_scaled(&sub, -1)?;
            }
            Some(acc)
        }
        "ite" => {
            let args = split_sexp_args(rest)?;
            if args.len() == 3 {
                let a = parse_aff(args[1], var_map)?;
                let b = parse_aff(args[2], var_map)?;
                if a == b {
                    return Some(a);
                }
            }
            None
        }
        _ => None,
    }
}

#[derive(Clone)]
struct DiffGraph {
    n: usize,
    dist: Vec<Option<i128>>,
    unsat: bool,
}

impl DiffGraph {
    fn new(n: usize) -> Self {
        let mut dist = vec![None; n * n];
        for i in 0..n {
            dist[i * n + i] = Some(0);
        }
        Self { n, dist, unsat: false }
    }

    fn hi(&self, v: usize) -> Option<i128> {
        self.dist[v * self.n]
    }

    fn lo(&self, v: usize) -> Option<i128> {
        self.dist[v].and_then(i128::checked_neg)
    }

    fn add_edge(&mut self, u: usize, v: usize, c: i128) {
        if self.unsat {
            return;
        }
        let n = self.n;
        if let Some(cur) = self.dist[u * n + v] {
            if cur <= c {
                return;
            }
        }
        if u == v {
            if c < 0 {
                self.unsat = true;
            }
            return;
        }
        if let Some(back) = self.dist[v * n + u] {
            if let Some(cycle) = back.checked_add(c) {
                if cycle < 0 {
                    self.unsat = true;
                    return;
                }
            }
        }
        self.dist[u * n + v] = Some(c);
        for a in 0..n {
            let Some(dau) = self.dist[a * n + u] else { continue };
            let Some(dauc) = dau.checked_add(c) else { continue };
            for b in 0..n {
                let Some(dvb) = self.dist[v * n + b] else { continue };
                let Some(cand) = dauc.checked_add(dvb) else { continue };
                let slot = &mut self.dist[a * n + b];
                if slot.is_none_or(|cur| cand < cur) {
                    *slot = Some(cand);
                    if a == b && cand < 0 {
                        self.unsat = true;
                        return;
                    }
                }
            }
        }
    }

    fn add_aff_le_zero(&mut self, aff: &AffExpr) {
        if self.unsat {
            return;
        }
        match aff.terms.as_slice() {
            [] => {
                if aff.constant > 0 {
                    self.unsat = true;
                }
            }
            [(v, coeff)] => {
                let Some(neg_c) = aff.constant.checked_neg() else { return };
                if *coeff > 0 {
                    let bound = neg_c.div_euclid(*coeff);
                    self.add_edge(*v, 0, bound);
                } else if *coeff < 0 {
                    let Some(m) = coeff.checked_neg() else { return };
                    let bound = neg_c.div_euclid(m);
                    self.add_edge(0, *v, bound);
                }
            }
            [(u, 1), (v, -1)] => {
                if let Some(neg_c) = aff.constant.checked_neg() {
                    self.add_edge(*u, *v, neg_c);
                }
            }
            [(u, -1), (v, 1)] => {
                if let Some(neg_c) = aff.constant.checked_neg() {
                    self.add_edge(*v, *u, neg_c);
                }
            }
            _ => {}
        }
    }

    fn assume_assert(&mut self, line: &str, var_map: &HashMap<&str, usize>) {
        let t = line.trim();
        let Some(rest) = t.strip_prefix("(assert ") else { return };
        let Some(body) = rest.strip_suffix(')') else { return };
        let body = body.trim();
        if sexp_end(body) != Some(body.len()) {
            return;
        }
        self.assume(body, true, var_map);
    }

    fn assume(&mut self, formula: &str, pos: bool, var_map: &HashMap<&str, usize>) {
        if self.unsat {
            return;
        }
        let t = formula.trim();
        if t == "true" {
            if !pos {
                self.unsat = true;
            }
            return;
        }
        if t == "false" {
            if pos {
                self.unsat = true;
            }
            return;
        }
        let Some((op, rest)) = parse_sexp_call(t) else { return };
        let Some(args) = split_sexp_args(rest) else { return };
        match op {
            "not" if args.len() == 1 => {
                self.assume(args[0], !pos, var_map);
            }
            "and" if pos => {
                for a in args {
                    self.assume(a, true, var_map);
                }
            }
            "or" if !pos => {
                for a in args {
                    self.assume(a, false, var_map);
                }
            }
            "<=" | "<" | ">=" | ">" | "=" if args.len() == 2 => {
                if !pos && op == "=" {
                    return;
                }
                let eff = if pos {
                    op
                } else {
                    match op {
                        "<=" => ">",
                        "<" => ">=",
                        ">=" => "<",
                        ">" => "<=",
                        _ => return,
                    }
                };
                let Some(mut diff) = parse_aff(args[0], var_map) else { return };
                let Some(rhs) = parse_aff(args[1], var_map) else { return };
                if diff.add_scaled(&rhs, -1).is_none() {
                    return;
                }
                match eff {
                    "<=" => self.add_aff_le_zero(&diff),
                    "<" => {
                        if let Some(d1) = diff.add_const(1) {
                            self.add_aff_le_zero(&d1);
                        }
                    }
                    ">=" => {
                        if let Some(neg) = diff.neg() {
                            self.add_aff_le_zero(&neg);
                        }
                    }
                    ">" => {
                        if let Some(neg) = diff.neg().and_then(|d| d.add_const(1)) {
                            self.add_aff_le_zero(&neg);
                        }
                    }
                    "=" => {
                        self.add_aff_le_zero(&diff);
                        if let Some(neg) = diff.neg() {
                            self.add_aff_le_zero(&neg);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn proves_le_zero(&self, aff: &AffExpr) -> bool {
        if self.unsat {
            return true;
        }
        if aff.terms.is_empty() {
            return aff.constant <= 0;
        }
        if let [(u, 1), (v, -1)] = aff.terms.as_slice() {
            if let (Some(d), Some(neg_c)) = (self.dist[*u * self.n + *v], aff.constant.checked_neg()) {
                if d <= neg_c {
                    return true;
                }
            }
        } else if let [(u, -1), (v, 1)] = aff.terms.as_slice() {
            if let (Some(d), Some(neg_c)) = (self.dist[*v * self.n + *u], aff.constant.checked_neg()) {
                if d <= neg_c {
                    return true;
                }
            }
        }
        let mut ub = aff.constant;
        for &(v, coeff) in &aff.terms {
            let bound = if coeff > 0 { self.hi(v) } else { self.lo(v) };
            let Some(b) = bound else { return false };
            let Some(prod) = coeff.checked_mul(b) else { return false };
            let Some(next) = ub.checked_add(prod) else { return false };
            ub = next;
        }
        ub <= 0
    }
}

fn proves_cmp(
    op: &str,
    lhs: &str,
    rhs: &str,
    graph: &DiffGraph,
    var_map: &HashMap<&str, usize>,
    use_relational: bool,
    depth: u8,
) -> bool {
    if graph.unsat {
        return true;
    }
    let lt = lhs.trim();
    let rt = rhs.trim();
    if op == "=" && !lt.is_empty() && lt == rt {
        return true;
    }
    if depth > 0 {
        if let Some(("ite", rest)) = parse_sexp_call(lt) {
            if let Some(args) = split_sexp_args(rest) {
                if args.len() == 3 {
                    let mut gt = graph.clone();
                    let mut ge = graph.clone();
                    if use_relational {
                        gt.assume(args[0], true, var_map);
                        ge.assume(args[0], false, var_map);
                    }
                    return proves_cmp(op, args[1], rt, &gt, var_map, use_relational, depth - 1)
                        && proves_cmp(op, args[2], rt, &ge, var_map, use_relational, depth - 1);
                }
            }
        }
        if let Some(("ite", rest)) = parse_sexp_call(rt) {
            if let Some(args) = split_sexp_args(rest) {
                if args.len() == 3 {
                    let mut gt = graph.clone();
                    let mut ge = graph.clone();
                    if use_relational {
                        gt.assume(args[0], true, var_map);
                        ge.assume(args[0], false, var_map);
                    }
                    return proves_cmp(op, lt, args[1], &gt, var_map, use_relational, depth - 1)
                        && proves_cmp(op, lt, args[2], &ge, var_map, use_relational, depth - 1);
                }
            }
        }
    }
    if let (Some(a), Some(b)) = (eval_ground_int(lt), eval_ground_int(rt)) {
        return match op {
            "=" => a == b,
            "<=" => a <= b,
            "<" => a < b,
            ">=" => a >= b,
            ">" => a > b,
            _ => false,
        };
    }
    let Some(mut diff) = parse_aff(lt, var_map) else { return false };
    let Some(ra) = parse_aff(rt, var_map) else { return false };
    if diff.add_scaled(&ra, -1).is_none() {
        return false;
    }
    match op {
        "<=" => graph.proves_le_zero(&diff),
        "<" => diff.add_const(1).is_some_and(|d| graph.proves_le_zero(&d)),
        ">=" => diff.neg().is_some_and(|d| graph.proves_le_zero(&d)),
        ">" => diff.neg().and_then(|d| d.add_const(1)).is_some_and(|d| graph.proves_le_zero(&d)),
        "=" => graph.proves_le_zero(&diff) && diff.neg().is_some_and(|d| graph.proves_le_zero(&d)),
        _ => false,
    }
}

fn diff_proves(
    formula: &str,
    graph: &DiffGraph,
    var_map: &HashMap<&str, usize>,
    use_relational: bool,
    depth: u8,
) -> bool {
    if graph.unsat {
        return true;
    }
    let t = formula.trim();
    if t == "true" {
        return true;
    }
    if t == "false" {
        return false;
    }
    let Some((op, rest)) = parse_sexp_call(t) else { return false };
    let Some(args) = split_sexp_args(rest) else { return false };
    match op {
        "=>" if args.len() == 2 => {
            let ant = args[0].trim();
            if ant == "false" {
                return true;
            }
            if ant == "true" || !use_relational {
                return diff_proves(args[1], graph, var_map, use_relational, depth);
            }
            let mut sub = graph.clone();
            sub.assume(ant, true, var_map);
            diff_proves(args[1], &sub, var_map, use_relational, depth)
        }
        "and" => args.iter().all(|a| diff_proves(a, graph, var_map, use_relational, depth)),
        "or" => args.iter().any(|a| diff_proves(a, graph, var_map, use_relational, depth)),
        "not" if args.len() == 1 => {
            let inner = args[0].trim();
            if inner == "false" {
                return true;
            }
            if inner == "true" {
                return false;
            }
            let Some((iop, irest)) = parse_sexp_call(inner) else { return false };
            let Some(iargs) = split_sexp_args(irest) else { return false };
            match iop {
                "not" if iargs.len() == 1 => diff_proves(iargs[0], graph, var_map, use_relational, depth),
                "<=" if iargs.len() == 2 => proves_cmp(">", iargs[0], iargs[1], graph, var_map, use_relational, depth),
                "<" if iargs.len() == 2 => proves_cmp(">=", iargs[0], iargs[1], graph, var_map, use_relational, depth),
                ">=" if iargs.len() == 2 => proves_cmp("<", iargs[0], iargs[1], graph, var_map, use_relational, depth),
                ">" if iargs.len() == 2 => proves_cmp("<=", iargs[0], iargs[1], graph, var_map, use_relational, depth),
                "=" if iargs.len() == 2 => {
                    proves_cmp("<", iargs[0], iargs[1], graph, var_map, use_relational, depth)
                        || proves_cmp(">", iargs[0], iargs[1], graph, var_map, use_relational, depth)
                }
                _ => false,
            }
        }
        "ite" if args.len() == 3 && depth > 0 => {
            let mut gt = graph.clone();
            let mut ge = graph.clone();
            if use_relational {
                gt.assume(args[0], true, var_map);
                ge.assume(args[0], false, var_map);
            }
            diff_proves(args[1], &gt, var_map, use_relational, depth - 1)
                && diff_proves(args[2], &ge, var_map, use_relational, depth - 1)
        }
        "=" | "<=" | "<" | ">=" | ">" if args.len() == 2 => {
            proves_cmp(op, args[0], args[1], graph, var_map, use_relational, depth)
        }
        _ => false,
    }
}

fn pre_discharge(ctx: &mut ProveCtx, req_asserts: &[String], collect_facts: bool) -> (usize, Vec<ProofSite>) {
    if ctx.obligations.is_empty() {
        return (0, Vec::new());
    }
    let mut var_names: Vec<String> = Vec::new();
    for line in &ctx.decls {
        if let Some(sym) = int_decl_symbol(line) {
            var_names.push(sym.to_string());
        }
    }
    const MAX_DIFF_VARS: usize = 64;
    let use_graph = var_names.len() < MAX_DIFF_VARS;
    let var_map: HashMap<&str, usize> = if use_graph {
        var_names
            .iter()
            .enumerate()
            .map(|(i, s)| (s.as_str(), i + 1))
            .collect()
    } else {
        HashMap::new()
    };
    let use_relational = !collect_facts && use_graph && ctx.current_ret_ty != Type::Str;
    let mut base_graph = DiffGraph::new(if use_graph { var_names.len() + 1 } else { 1 });
    if use_graph {
        for b in &ctx.bounds {
            base_graph.assume_assert(b, &var_map);
        }
        if use_relational {
            for r in req_asserts {
                base_graph.assume_assert(r, &var_map);
            }
        }
    }
    let old = std::mem::take(&mut ctx.obligations);
    let mut kept: Vec<(String, String)> = Vec::with_capacity(old.len());
    let mut remap: HashMap<usize, usize> = HashMap::new();
    let mut discharged = 0usize;
    let mut discharged_sites: Vec<ProofSite> = Vec::new();
    let sites = std::mem::take(&mut ctx.obligation_sites);
    let mut kept_sites: HashMap<usize, ProofSite> = HashMap::new();
    for (idx, (desc, formula)) in old.into_iter().enumerate() {
        if formula.len() <= 8192
            && !(collect_facts && sites.contains_key(&idx))
            && diff_proves(&formula, &base_graph, &var_map, use_relational, 4)
        {
            discharged += 1;
            if let Some(site) = sites.get(&idx) {
                discharged_sites.push(site.clone());
            }
            continue;
        }
        remap.insert(idx, kept.len());
        kept.push((desc, formula));
    }
    for (idx, site) in sites {
        if let Some(&n) = remap.get(&idx) {
            kept_sites.insert(n, site);
        }
    }
    ctx.obligation_sites = kept_sites;
    ctx.obligation_watches = std::mem::take(&mut ctx.obligation_watches)
        .into_iter()
        .filter_map(|(idx, w)| remap.get(&idx).map(|&n| (n, w)))
        .collect();
    ctx.obligations = kept;
    (discharged, discharged_sites)
}

fn read_bounded_line<R: BufRead>(reader: &mut R, max_bytes: usize) -> Result<Option<String>, String> {
    let mut buf = Vec::new();
    loop {
        let chunk = reader.fill_buf().map_err(|e| e.to_string())?;
        if chunk.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            let s = String::from_utf8(buf).map_err(|_| "z3 protocol error: invalid UTF-8 output".to_string())?;
            return Ok(Some(s));
        }
        if let Some(pos) = chunk.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if buf.len() + take > max_bytes {
                return Err("z3 model protocol error: response exceeded bounds".into());
            }
            buf.extend_from_slice(&chunk[..take]);
            reader.consume(take);
            let s = String::from_utf8(buf).map_err(|_| "z3 protocol error: invalid UTF-8 output".to_string())?;
            return Ok(Some(s));
        }
        let len = chunk.len();
        if buf.len() + len > max_bytes {
            return Err("z3 model protocol error: response exceeded bounds".into());
        }
        buf.extend_from_slice(chunk);
        reader.consume(len);
    }
}

impl Z3Session {
    fn start(logic: &'static str) -> Result<Self, String> {
        let z3_bin = resolve_z3();
        let mut child = Command::new(&z3_bin)
            .arg("-in")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                if z3_bin.as_os_str() == "z3" {
                    format!(
                        "cannot start z3 from PATH ({e}). Install Z3 (`brew install z3` on macOS, `sudo apt-get install z3` on Debian/Ubuntu) and add its bin directory to PATH; programs without requires/ensures/invariant work without Z3."
                    )
                } else {
                    format!(
                        "cannot start z3 at `{}` ({e}). Check MAGIC_Z3 or install Z3 (`brew install z3` on macOS, `sudo apt-get install z3` on Debian/Ubuntu) and add its bin directory to PATH; programs without requires/ensures/invariant work without Z3.",
                        z3_bin.display()
                    )
                }
            })?;
        let stdin = Some(BufWriter::new(child.stdin.take().unwrap()));
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                match read_bounded_line(&mut reader, 256 * 1024) {
                    Ok(Some(line)) => {
                        if tx.send(Ok(line)).is_err() {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        let _ = tx.send(Err(e));
                        break;
                    }
                }
            }
        });
        let timeout_ms = z3_timeout_ms();
        let mut sess = Self { child, stdin, rx, timeout_ms, query_seq: 0, logic, broken: false };
        sess.send(&format!("(set-logic {logic})\n"))?;
        sess.send(&format!("(set-option :timeout {timeout_ms})\n"))?;
        Ok(sess)
    }

    fn send_negated_batch(&mut self, formulas: &[String]) -> Result<(), String> {
        if formulas.len() == 1 {
            self.send("(assert (not ")?;
            self.send(&formulas[0])?;
            self.send("))\n")?;
        } else {
            self.send("(assert (not (and ")?;
            for f in formulas {
                self.send(f)?;
                self.send(" ")?;
            }
            self.send(")))\n")?;
        }
        Ok(())
    }

    fn check_batch(&mut self, formulas: &[String]) -> Result<String, String> {
        if self.rx.try_recv().is_ok() {
            self.broken = true;
            return Err("z3 protocol error: unexpected buffered solver output".into());
        }
        self.query_seq += 1;
        let status_sentinel = format!("__MAGIC_STATUS_{}_END__", self.query_seq);
        self.send("(push 1)\n")?;
        self.send_negated_batch(formulas)?;
        self.send("(check-sat)\n(echo \"")?;
        self.send(&status_sentinel)?;
        self.send("\")\n")?;
        self.flush()?;
        let status = self.read_status_framed(&status_sentinel)?;
        self.send("(pop 1)\n")?;
        Ok(status)
    }

    fn read_statuses_framed(&mut self, sentinels: &[String]) -> Result<Vec<String>, String> {
        let mut statuses = Vec::with_capacity(sentinels.len());
        for s in sentinels {
            statuses.push(self.read_status_framed(s)?);
        }
        Ok(statuses)
    }

    fn send(&mut self, s: &str) -> Result<(), String> {
        let Some(stdin) = self.stdin.as_mut() else {
            self.broken = true;
            return Err("z3 stdin closed".into());
        };
        if let Err(e) = stdin.write_all(s.as_bytes()) {
            self.broken = true;
            return Err(e.to_string());
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), String> {
        let Some(stdin) = self.stdin.as_mut() else {
            self.broken = true;
            return Err("z3 stdin closed".into());
        };
        if let Err(e) = stdin.flush() {
            self.broken = true;
            return Err(e.to_string());
        }
        Ok(())
    }

    fn read_line_deadline(&mut self, deadline: Instant, timeout_msg: &str) -> Result<Option<String>, String> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            self.broken = true;
            return Err(timeout_msg.to_string());
        }
        match self.rx.recv_timeout(remaining) {
            Ok(Ok(line)) => Ok(Some(line)),
            Ok(Err(e)) => {
                self.broken = true;
                Err(e)
            }
            Err(RecvTimeoutError::Timeout) => {
                self.broken = true;
                Err(timeout_msg.to_string())
            }
            Err(RecvTimeoutError::Disconnected) => Ok(None),
        }
    }

    fn read_status_framed(&mut self, sentinel: &str) -> Result<String, String> {
        let budget_ms = self.timeout_ms.saturating_add(self.timeout_ms.clamp(250, 1000));
        let deadline = Instant::now() + Duration::from_millis(budget_ms);
        let quoted = format!("\"{sentinel}\"");
        let mut status: Option<String> = None;
        let mut lines_read = 0usize;
        let mut bytes_read = 0usize;
        loop {
            let Some(line) = self.read_line_deadline(deadline, "z3 protocol error: timed out waiting for status")? else {
                self.broken = true;
                return Err("z3 terminated unexpectedly".into());
            };
            lines_read += 1;
            bytes_read += line.len();
            if lines_read > 64 || bytes_read > 4096 {
                self.broken = true;
                return Err("z3 protocol error: status response exceeded bounds".into());
            }
            let t = line.trim();
            if t.is_empty() {
                continue;
            }
            if t == sentinel || t == quoted {
                return match status {
                    Some(s) => Ok(s),
                    None => {
                        self.broken = true;
                        Err("z3 protocol error: missing status before sentinel".into())
                    }
                };
            }
            if (t == "sat" || t == "unsat" || t == "unknown") && status.is_none() {
                status = Some(t.to_string());
            } else {
                self.broken = true;
                return Err(format!("z3 protocol error: {t}"));
            }
        }
    }

    fn read_model_until_sentinel(&mut self, max_lines: usize) -> Result<String, String> {
        let mut out = String::new();
        let mut lines_read = 0usize;
        let max_bytes = 256 * 1024usize;
        let budget_ms = self.timeout_ms.clamp(250, 2000);
        let deadline = Instant::now() + Duration::from_millis(budget_ms);
        loop {
            let Some(line) = self.read_line_deadline(deadline, "z3 model protocol error: timed out waiting for sentinel")? else {
                self.broken = true;
                return Err("z3 model protocol error: terminated before sentinel".into());
            };
            let t = line.trim();
            if t == "__MAGIC_MODEL_END__" || t == "\"__MAGIC_MODEL_END__\"" {
                return Ok(out);
            }
            lines_read += 1;
            if lines_read > max_lines || out.len() + line.len() > max_bytes {
                self.broken = true;
                return Err("z3 model protocol error: response exceeded bounds".into());
            }
            out.push_str(&line);
        }
    }

    fn check_obligation(&mut self, formula: &str, watched: &[WatchTarget]) -> Result<(String, Vec<(String, String)>), String> {
        if self.rx.try_recv().is_ok() {
            self.broken = true;
            return Err("z3 protocol error: unexpected buffered solver output".into());
        }
        self.query_seq += 1;
        let status_sentinel = format!("__MAGIC_STATUS_{}_END__", self.query_seq);
        self.send("(push 1)\n")?;
        self.send("(assert (not ")?;
        self.send(formula)?;
        self.send("))\n(check-sat)\n(echo \"")?;
        self.send(&status_sentinel)?;
        self.send("\")\n")?;
        self.flush()?;
        let status = self.read_status_framed(&status_sentinel)?;
        let mut model = Vec::new();
        if status == "sat" && !watched.is_empty() {
            let mut uniq_watched: Vec<WatchTarget> = Vec::with_capacity(watched.len());
            let mut seen_w: HashSet<&str> = HashSet::new();
            for w in watched {
                if seen_w.insert(w.label.as_str()) {
                    uniq_watched.push(w.clone());
                }
            }
            let bind_and_query = |sess: &mut Self, targets: &[WatchTarget], tag: &str| -> Result<Option<Vec<(String, String)>>, String> {
                if targets.is_empty() {
                    return Ok(Some(Vec::new()));
                }
                sess.send("(push 1)\n")?;
                let mut bound = Vec::with_capacity(targets.len());
                let mut syms = Vec::with_capacity(targets.len());
                for (i, w) in targets.iter().enumerate() {
                    let sym = format!("__mg_w_{}_{}_{}", sess.query_seq, tag, i);
                    let sort_name = match w.sort {
                        WatchSort::Int => "Int",
                        WatchSort::Bool => "Bool",
                    };
                    sess.send("(declare-const ")?;
                    sess.send(&sym)?;
                    sess.send(" ")?;
                    sess.send(sort_name)?;
                    sess.send(")\n(assert (= ")?;
                    sess.send(&sym)?;
                    sess.send(" ")?;
                    sess.send(&w.expr)?;
                    sess.send("))\n")?;
                    bound.push(WatchTarget {
                        label: w.label.clone(),
                        expr: sym.clone(),
                        sort: w.sort,
                    });
                    syms.push(sym);
                }
                let watch_sentinel = format!("__MAGIC_WATCH_{}_{}_END__", sess.query_seq, tag);
                sess.send("(check-sat)\n(echo \"")?;
                sess.send(&watch_sentinel)?;
                sess.send("\")\n")?;
                sess.flush()?;
                let wstatus = sess
                    .read_status_framed(&watch_sentinel)
                    .map_err(|e| format!("z3 model protocol error: {e}"))?;
                if wstatus == "unknown" {
                    sess.send("(pop 1)\n")?;
                    return Ok(None);
                }
                if wstatus != "sat" {
                    sess.broken = true;
                    return Err(format!("z3 model protocol error: watch query returned {wstatus}"));
                }
                sess.send("(get-value (")?;
                sess.send(&syms.join(" "))?;
                sess.send("))\n(echo \"__MAGIC_MODEL_END__\")\n")?;
                sess.flush()?;
                let max_lines = bound.len().saturating_mul(8) + 256;
                let raw = sess.read_model_until_sentinel(max_lines)?;
                let parsed = parse_model_targets(&raw, &bound).map_err(|e| {
                    sess.broken = true;
                    e
                })?;
                sess.send("(pop 1)\n")?;
                Ok(Some(parsed))
            };
            if let Some(m) = bind_and_query(self, &uniq_watched, "a")? {
                model = m;
            } else {
                let simple: Vec<WatchTarget> = uniq_watched
                    .into_iter()
                    .filter(|w| !w.expr.contains("forall") && !w.expr.contains("exists"))
                    .collect();
                if let Some(m) = bind_and_query(self, &simple, "b")? {
                    model = m;
                }
            }
        }
        self.send("(pop 1)\n")?;
        Ok((status, model))
    }
}

impl Drop for Z3Session {
    fn drop(&mut self) {
        if !self.broken {
            if let Some(stdin) = self.stdin.as_mut() {
                let _ = stdin.write_all(b"(exit)\n");
                let _ = stdin.flush();
            }
        }
        drop(self.stdin.take());
        let deadline = Instant::now() + Duration::from_millis(150);
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        break;
                    }
                    thread::sleep(Duration::from_micros(200));
                }
                Err(_) => break,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn parse_sexp_token(s: &str, mut i: usize) -> Result<(&str, usize), String> {
    let bytes = s.as_bytes();
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i >= bytes.len() {
        return Err("z3 model protocol error: unexpected end of s-expression".into());
    }
    if bytes[i] == b'(' {
        let start = i;
        let mut depth = 0i32;
        let mut in_str = false;
        let mut in_pipe = false;
        while i < bytes.len() {
            let b = bytes[i];
            if in_str {
                if b == b'"' {
                    if i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                        i += 2;
                        continue;
                    }
                    in_str = false;
                }
            } else if in_pipe {
                if b == b'|' {
                    in_pipe = false;
                }
            } else if b == b'"' {
                in_str = true;
            } else if b == b'|' {
                in_pipe = true;
            } else if b == b'(' {
                depth += 1;
            } else if b == b')' {
                depth -= 1;
                if depth == 0 {
                    i += 1;
                    return Ok((&s[start..i], i));
                }
            }
            i += 1;
        }
        return Err("z3 model protocol error: unbalanced s-expression".into());
    }
    if bytes[i] == b')' {
        return Err("z3 model protocol error: unexpected closing paren".into());
    }
    let start = i;
    if bytes[i] == b'"' {
        i += 1;
        while i < bytes.len() {
            if bytes[i] == b'"' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                    i += 2;
                    continue;
                }
                i += 1;
                return Ok((&s[start..i], i));
            }
            i += 1;
        }
        return Err("z3 model protocol error: unterminated string".into());
    }
    if bytes[i] == b'|' {
        i += 1;
        while i < bytes.len() {
            if bytes[i] == b'|' {
                i += 1;
                return Ok((&s[start..i], i));
            }
            i += 1;
        }
        return Err("z3 model protocol error: unterminated quoted symbol".into());
    }
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'(' && bytes[i] != b')' {
        i += 1;
    }
    Ok((&s[start..i], i))
}

fn parse_smt_model_value(val_tok: &str, sort: WatchSort) -> Result<String, String> {
    let t = val_tok.trim();
    match sort {
        WatchSort::Bool => match t {
            "true" | "false" => Ok(t.to_string()),
            _ => Err(format!("z3 model protocol error: invalid Bool model value {t}")),
        },
        WatchSort::Int => {
            if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) {
                return Ok(t.to_string());
            }
            if let Some(digits) = t.strip_prefix('-') {
                if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                    return Ok(t.to_string());
                }
            }
            if t.starts_with('(') && t.ends_with(')') {
                let inner = t[1..t.len() - 1].trim();
                let (op, after_op) = parse_sexp_token(inner, 0)?;
                if op == "-" {
                    let (num, after_num) = parse_sexp_token(inner, after_op)?;
                    if inner[after_num..].trim().is_empty()
                        && !num.is_empty()
                        && num.bytes().all(|b| b.is_ascii_digit())
                    {
                        return Ok(format!("-{num}"));
                    }
                }
            }
            Err(format!("z3 model protocol error: invalid Int model value {t}"))
        }
    }
}

fn parse_model_targets(raw: &str, watched: &[WatchTarget]) -> Result<Vec<(String, String)>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.starts_with('(') {
        return Err(format!("z3 model protocol error: {trimmed}"));
    }
    let (outer, end_idx) = parse_sexp_token(trimmed, 0)?;
    if !trimmed[end_idx..].trim().is_empty() {
        return Err("z3 model protocol error: trailing tokens after model".into());
    }
    let inner = outer[1..outer.len() - 1].trim();
    if inner.starts_with("error") {
        return Err(format!("z3 model protocol error: {outer}"));
    }
    let mut model = Vec::with_capacity(watched.len());
    let mut seen_syms: HashSet<&str> = HashSet::with_capacity(watched.len());
    let mut pos = 0usize;
    let mut idx = 0usize;
    while pos < inner.len() {
        let rest = &inner[pos..];
        let ws = rest.len() - rest.trim_start().len();
        pos += ws;
        if pos >= inner.len() {
            break;
        }
        let (entry, next_pos) = parse_sexp_token(inner, pos)?;
        pos = next_pos;
        if !entry.starts_with('(') || !entry.ends_with(')') {
            return Err(format!("z3 model protocol error: expected pair, got {entry}"));
        }
        let Some(target) = watched.get(idx) else {
            return Err(format!("z3 model protocol error: extra binding {entry}"));
        };
        let pair_inner = entry[1..entry.len() - 1].trim();
        let (sym, after_sym) = parse_sexp_token(pair_inner, 0)?;
        if sym != target.expr {
            return Err(format!("z3 model protocol error: unexpected model symbol {sym}"));
        }
        if !seen_syms.insert(sym) {
            return Err(format!("z3 model protocol error: duplicate model symbol {sym}"));
        }
        let (val_tok, after_val) = parse_sexp_token(pair_inner, after_sym)?;
        if !pair_inner[after_val..].trim().is_empty() {
            return Err(format!("z3 model protocol error: extra tokens in pair {entry}"));
        }
        let val = parse_smt_model_value(val_tok, target.sort)?;
        model.push((target.label.clone(), val));
        idx += 1;
    }
    if model.len() != watched.len() {
        return Err(format!(
            "z3 model protocol error: expected {} bindings, got {}",
            watched.len(),
            model.len()
        ));
    }
    Ok(model)
}

#[allow(dead_code)]
fn parse_model_strict(raw: &str, watched: &[(String, WatchSort)]) -> Result<Vec<(String, String)>, String> {
    let targets: Vec<WatchTarget> = watched
        .iter()
        .map(|(s, sort)| WatchTarget {
            label: s.replace("$f$", "."),
            expr: s.clone(),
            sort: *sort,
        })
        .collect();
    parse_model_targets(raw, &targets)
}

fn fnv1a_hash(parts: &[&[String]], obligations: &[(String, String)]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    let mix = |h: &mut u64, s: &str| {
        for b in s.as_bytes() {
            *h ^= *b as u64;
            *h = h.wrapping_mul(0x100000001b3);
        }
        *h ^= 0xff;
        *h = h.wrapping_mul(0x100000001b3);
    };
    mix(&mut h, env!("CARGO_PKG_VERSION"));
    mix(&mut h, "v050-s1a-pre-discharge");
    for group in parts {
        for item in *group {
            mix(&mut h, item);
        }
    }
    for (_, formula) in obligations {
        mix(&mut h, formula);
    }
    h
}

pub fn cache_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".cache").join("magic").join("proofs.cache"))
}

fn load_cache() -> HashMap<u64, usize> {
    let mut map = HashMap::new();
    let Some(path) = cache_path() else { return map };
    let Ok(text) = fs::read_to_string(path) else { return map };
    for line in text.split_inclusive('\n') {
        let Some(line) = line.strip_suffix('\n') else { break };
        if let Some((hex, count)) = line.split_once(' ') {
            if hex.len() != 16 { continue; }
            if let (Ok(h), Ok(c)) = (u64::from_str_radix(hex, 16), count.parse::<usize>()) {
                map.insert(h, c);
            }
        }
    }
    map
}

fn append_proofs(entries: impl Iterator<Item = (u64, usize)>) {
    let Some(path) = cache_path() else { return };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut out = String::new();
    for (h, c) in entries {
        out.push_str(&format!("{h:016x} {c}\n"));
    }
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(out.as_bytes());
    }
}

pub fn prove_program(prog: &Program, type_info: &TypeInfo, use_cache: bool) -> Vec<ProofResult> {
    prove_program_inner(prog, type_info, use_cache, false).0
}

pub fn prove_program_with_facts(prog: &Program, type_info: &TypeInfo, use_cache: bool) -> (Vec<ProofResult>, ProofFacts) {
    prove_program_inner(prog, type_info, use_cache, true)
}

fn prove_program_inner(prog: &Program, type_info: &TypeInfo, use_cache: bool, collect_facts: bool) -> (Vec<ProofResult>, ProofFacts) {
    let structs: HashMap<&str, &StructDef> = prog.structs.iter().map(|s| (s.name.as_str(), s)).collect();
    let enums: HashMap<&str, &EnumDef> = prog.enums.iter().map(|e| (e.name.as_str(), e)).collect();
    let mut all_funcs: Vec<(String, &FuncDef)> = prog.funcs.iter().map(|f| (f.name.clone(), f)).collect();
    for imp in &prog.impls {
        for m in &imp.methods {
            all_funcs.push((format!("{}__{}", imp.struct_name, m.name), m));
        }
    }
    let funcs: HashMap<&str, &FuncDef> = all_funcs.iter().map(|(n, f)| (n.as_str(), *f)).collect();
    let mut results = Vec::new();
    let cache = if use_cache { load_cache() } else { HashMap::new() };
    let mut callers: HashMap<String, Vec<usize>> = HashMap::new();
    let mut pending: Vec<PendingProof> = Vec::new();
    let mut facts = ProofFacts::empty();

    for (fname, f) in &all_funcs {
        if f.extern_c.is_some() {
            continue;
        }
        let has_struct_inv_contract = f.needs.is_empty()
            && (type_has_struct_invariant(&f.ret, &structs, &enums)
                || f.params
                    .iter()
                    .any(|p| p.is_mut && type_has_struct_invariant(&p.ty, &structs, &enums)));
        if f.ensures.is_empty()
            && f.requires.is_empty()
            && !has_loop_invariants(&f.body)
            && !has_struct_inv_contract
            && !body_has_local_invariant_work(&f.body, &structs, &enums, type_info)
        {
            continue;
        }
        let t0 = std::time::Instant::now();
        let mut ctx = ProveCtx {
            structs: &structs,
            enums: &enums,
            funcs: &funcs,
            type_info,
            current_func: fname.clone(),
            current_ret_ty: f.ret.clone(),
            decls: Vec::new(),
            bounds: Vec::new(),
            watched: Vec::new(),
            current_watches: Vec::new(),
            obligation_watches: HashMap::new(),
            obligation_sites: HashMap::new(),
            stmt_site_occ: HashMap::new(),
            site_occ_counter: HashMap::new(),
            obligations: Vec::new(),
            returns: Vec::new(),
            arena_slots: HashMap::new(),
            fresh_id: 0,
            inline_calls: Vec::new(),
            req_calls: Vec::new(),
            inv_structs: Vec::new(),
            decl_types: Vec::new(),
            declared_syms: HashSet::new(),
            assumed_contracts: BTreeSet::new(),
            array_mutations: Vec::new(),
            array_len_mutations: Vec::new(),
            quantifier_depth: 0,
            entry_snapshot: None,
            defer_write_invariants: false,
        };
        let mut env = SymEnv::new();
        for (idx, p) in f.params.iter().enumerate() {
            let key = param_sym_key(&p.name, idx);
            let v = ctx.declare_sym(&key, &p.ty, p.name != "_" && !p.name.starts_with('\0'));
            env.declare(key, v);
        }
        ctx.watched = collect_env_watches(&env);
        ctx.current_watches = ctx.watched.clone();
        ctx.entry_snapshot = Some(Box::new(env.clone()));

        let mut req_asserts = Vec::new();
        let mut dummy_pc = "true".to_string();
        let mut parse_err = None;
        for (idx, p) in f.params.iter().enumerate() {
            if type_has_struct_invariant(&p.ty, &structs, &enums) {
                let mut inv_assumes = Vec::new();
                let pval = env.get(&param_sym_key(&p.name, idx)).unwrap().clone();
                match collect_value_invariants(&pval, "true", &mut ctx, &mut inv_assumes) {
                    Ok(()) => {
                        for (_, formula) in inv_assumes {
                            req_asserts.push(format!("(assert {formula})"));
                        }
                    }
                    Err(e) => {
                        parse_err = Some(e);
                        break;
                    }
                }
            }
        }
        if parse_err.is_none() {
            ctx.req_calls.push(fname.clone());
            for req in &f.requires {
                let mut req_env = env.clone();
                let req_mark = ctx.safety_mark();
                match eval_expr(req, &mut req_env, None, &mut ctx, &mut dummy_pc, true, true) {
                    Ok(v) => {
                        let req_safety = ctx.capture_safety(req_mark);
                        for (formula, _) in req_safety {
                            req_asserts.push(format!("(assert {formula})"));
                        }
                        match v.as_scalar() {
                            Ok(s) => req_asserts.push(format!("(assert {s})")),
                            Err(e) => { parse_err = Some(e); break; }
                        }
                    }
                    Err(e) => { parse_err = Some(e); break; }
                }
            }
            ctx.req_calls.pop();
        }
        if let Some(err) = parse_err {
            results.push(ProofResult {
                func: fname.clone(),
                obligations: 0,
                passed: false,
                cached: false,
                failure_reason: Some(err),
                counterexample: Vec::new(),
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            });
            continue;
        }

        let mut body_env = env.clone();
        body_env.push_frame();
        let mut path_cond = "true".to_string();
        match eval_block(&f.body, &mut body_env, &mut ctx, &mut path_cond, true) {
            Ok(terminated) => {
                if !terminated {
                    ctx.returns.push(ReturnPath {
                        path_cond: path_cond.clone(),
                        ret_val: SymVal::Int("0".into(), IntKind::I64),
                        post_env: body_env.clone(),
                    });
                }
            }
            Err(e) => {
                results.push(ProofResult {
                    func: fname.clone(),
                    obligations: 0,
                    passed: false,
                    cached: false,
                    failure_reason: Some(e),
                    counterexample: Vec::new(),
                    elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                });
                continue;
            }
        }

        let ret_paths = std::mem::take(&mut ctx.returns);
        for rp in ret_paths {
            let mut ens_env = env.clone();
            for (idx, p) in f.params.iter().enumerate() {
                if p.is_mut {
                    let key = param_sym_key(&p.name, idx);
                    if let Some(pv) = rp.post_env.frames[0].get(&key) {
                        ens_env.declare(key, pv.clone());
                    }
                }
            }
            ens_env.declare("result".into(), rp.ret_val.clone());
            ctx.set_watches(&rp.post_env);

            if type_has_struct_invariant(&f.ret, &structs, &enums) {
                let mut inv_obs = Vec::new();
                if let Err(e) = collect_value_invariants(&rp.ret_val, &rp.path_cond, &mut ctx, &mut inv_obs) {
                    parse_err = Some(e);
                    break;
                }
                for (desc, formula) in inv_obs {
                    ctx.push_obligation(format!("return {desc}"), formula);
                }
            }
            for (idx, p) in f.params.iter().enumerate() {
                if p.is_mut && type_has_struct_invariant(&p.ty, &structs, &enums) {
                    let key = param_sym_key(&p.name, idx);
                    if let Some(pv) = rp.post_env.frames[0].get(&key) {
                        let mut inv_obs = Vec::new();
                        if let Err(e) = collect_value_invariants(pv, &rp.path_cond, &mut ctx, &mut inv_obs) {
                            parse_err = Some(e);
                            break;
                        }
                        for (desc, formula) in inv_obs {
                            ctx.push_obligation(format!("post-state `{}` {desc}", p.name), formula);
                        }
                    }
                }
            }
            if parse_err.is_some() {
                break;
            }

            for ens in &f.ensures {
                ctx.set_watches(&rp.post_env);
                let mut single_ens_env = ens_env.clone();
                let ens_mark = ctx.safety_mark();
                match eval_expr(ens, &mut single_ens_env, Some(&env), &mut ctx, &mut dummy_pc, true, true) {
                    Ok(v) => {
                        let ens_safety = ctx.capture_safety(ens_mark);
                        for (safety, watches) in ens_safety {
                            let guarded = if rp.path_cond == "true" {
                                safety
                            } else {
                                format!("(=> {} {safety})", rp.path_cond)
                            };
                            ctx.push_obligation_with_watches(
                                format!("ensures trap check at line {}: {}", ens.line, ens.fmt_clean()),
                                guarded,
                                watches,
                            );
                        }
                        match v.as_scalar() {
                            Ok(s) => {
                                let formula = if rp.path_cond == "true" {
                                    s.to_string()
                                } else {
                                    format!("(=> {} {s})", rp.path_cond)
                                };
                                ctx.push_obligation(format!("ensures at line {}: {}", ens.line, ens.fmt_clean()), formula);
                            }
                            Err(e) => { parse_err = Some(e); break; }
                        }
                    }
                    Err(e) => { parse_err = Some(e); break; }
                }
            }
            if parse_err.is_some() {
                break;
            }
        }
        if let Some(err) = parse_err {
            results.push(ProofResult {
                func: fname.clone(),
                obligations: 0,
                passed: false,
                cached: false,
                failure_reason: Some(err),
                counterexample: Vec::new(),
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            });
            continue;
        }

        for callee in &ctx.assumed_contracts {
            callers.entry(callee.clone()).or_default().push(results.len());
        }
        let logic = classify_logic(&ctx, &req_asserts);
        let (discharged, discharged_sites) = pre_discharge(&mut ctx, &req_asserts, collect_facts);
        prune_unused_decls(&mut ctx, &req_asserts);
        let proof_hash = fnv1a_hash(&[&ctx.decls, &ctx.bounds, &req_asserts], &ctx.obligations);
        let skip_cache_for_sites = collect_facts && (!ctx.obligation_sites.is_empty() || !discharged_sites.is_empty());
        let cached = !skip_cache_for_sites && use_cache && !ctx.obligations.is_empty() && cache.get(&proof_hash) == Some(&ctx.obligations.len());
        if ctx.obligations.is_empty() || cached {
            results.push(ProofResult {
                func: fname.clone(),
                obligations: ctx.obligations.len() + discharged,
                passed: true,
                cached,
                failure_reason: None,
                counterexample: Vec::new(),
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            });
            if collect_facts {
                for site in discharged_sites {
                    facts.insert(site);
                }
            }
            continue;
        }

        let sites: Vec<ProofSite> = if collect_facts {
            ctx.obligation_sites.into_values().collect()
        } else {
            Vec::new()
        };
        pending.push(PendingProof {
            index: results.len(),
            logic: logic.label(),
            decls: ctx.decls,
            bounds: ctx.bounds,
            req_asserts,
            watched: ctx.watched,
            obligation_watches: ctx.obligation_watches,
            obligations: ctx.obligations,
            discharged,
            discharged_sites,
            hash: proof_hash,
            sites,
        });
        results.push(ProofResult {
            func: fname.clone(),
            obligations: 0,
            passed: false,
            cached: false,
            failure_reason: None,
            counterexample: Vec::new(),
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
        });
    }

    let pending_meta: Vec<(usize, u64, Vec<ProofSite>, Vec<ProofSite>, usize)> = pending
        .iter_mut()
        .map(|item| (item.index, item.hash, std::mem::take(&mut item.sites), std::mem::take(&mut item.discharged_sites), item.discharged))
        .collect();
    run_pending_jobs(&mut results, pending);
    let mut new_proofs: Vec<(usize, u64, usize)> = Vec::new();
    if use_cache {
        for (index, hash, _, _, discharged) in &pending_meta {
            if results[*index].passed && !new_proofs.iter().any(|(seen, _, _)| seen == index) {
                let remaining = results[*index].obligations.saturating_sub(*discharged);
                new_proofs.push((*index, *hash, remaining));
            }
        }
    }
    let verified_funcs: HashSet<String> = results
        .iter()
        .filter(|p| p.passed)
        .map(|p| p.func.clone())
        .collect();
    let mut failed: Vec<_> = results.iter().filter(|p| !p.passed).map(|p| p.func.clone()).collect();
    for callee in callers.keys() {
        if !verified_funcs.contains(callee) && !failed.contains(callee) {
            failed.push(callee.clone());
        }
    }
    while let Some(callee) = failed.pop() {
        let Some(dependents) = callers.remove(&callee) else { continue };
        for index in dependents {
            let caller = &mut results[index];
            if caller.passed {
                caller.passed = false;
                caller.cached = false;
                caller.failure_reason = Some(format!("relies on unverified contract of `{callee}`"));
                failed.push(caller.func.clone());
            }
        }
    }
    new_proofs.retain(|(index, _, _)| results[*index].passed);
    if !new_proofs.is_empty() {
        append_proofs(new_proofs.into_iter().map(|(_, hash, count)| (hash, count)));
    }
    if collect_facts {
        for (index, _, sites, discharged_sites, _) in pending_meta {
            if results[index].passed && !results[index].cached {
                for site in sites {
                    facts.insert(site);
                }
                for site in discharged_sites {
                    facts.insert(site);
                }
            }
        }
    }
    (results, facts)
}

struct PendingProof {
    index: usize,
    logic: &'static str,
    decls: Vec<String>,
    bounds: Vec<String>,
    req_asserts: Vec<String>,
    watched: Vec<WatchTarget>,
    obligation_watches: HashMap<usize, Vec<WatchTarget>>,
    obligations: Vec<(String, String)>,
    discharged: usize,
    discharged_sites: Vec<ProofSite>,
    hash: u64,
    sites: Vec<ProofSite>,
}

fn prove_jobs(work: usize, obligations: usize) -> usize {
    let available = thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let default = available.clamp(1, 256);
    let requested = match std::env::var("MAGIC_PROVE_JOBS") {
        Ok(value) => value.trim().parse::<usize>().ok().filter(|&n| (1..=256).contains(&n)).unwrap_or(default),
        Err(_) => {
            let scaled = obligations.max(1).div_ceil(2);
            default.min(scaled.max(1))
        }
    };
    requested.min(work.max(1))
}

fn run_pending_jobs(results: &mut [ProofResult], pending: Vec<PendingProof>) {
    let total: usize = pending.iter().map(|p| p.obligations.len() + p.discharged).sum();
    let jobs = prove_jobs(pending.len(), total);
    if jobs == 1 {
        let count = pending.len();
        let mut idx = 0usize;
        while idx < count {
            if pending[idx].obligations.is_empty() {
                let item = &pending[idx];
                let outcome = finish_outcome_ms(item, None, Vec::new(), None, 0.0);
                apply_job_outcome(&mut results[item.index], outcome);
                idx += 1;
                continue;
            }
            let logic = pending[idx].logic;
            let mut end = idx + 1;
            while end < count && pending[end].logic == logic && !pending[end].obligations.is_empty() {
                end += 1;
            }
            if end == idx + 1 {
                let item = &pending[idx];
                let outcome = run_pending_item(item, None);
                apply_job_outcome(&mut results[item.index], outcome);
                idx += 1;
                continue;
            }
            match run_batch_prepared(&pending[idx..end]) {
                Some(outcomes) => {
                    for (item, outcome) in pending[idx..end].iter().zip(outcomes) {
                        apply_job_outcome(&mut results[item.index], outcome);
                    }
                }
                None => {
                    for item in &pending[idx..end] {
                        let outcome = run_pending_item(item, None);
                        apply_job_outcome(&mut results[item.index], outcome);
                    }
                }
            }
            idx = end;
        }
        return;
    }
    let items: Vec<Mutex<PendingProof>> = pending.into_iter().map(Mutex::new).collect();
    let count = items.len();
    let mut seeded: Vec<(Option<Z3Session>, Option<Z3Session>)> = (0..jobs).map(|_| (None, None)).collect();
    SESSION_POOL.with(|pool| {
        let mut pool = pool.borrow_mut();
        let mut remaining = Vec::new();
        for sess in pool.drain(..) {
            if sess.broken {
                continue;
            }
            let slot = if sess.logic == "QF_LIA" {
                seeded.iter_mut().find(|s| s.0.is_none()).map(|s| &mut s.0)
            } else {
                seeded.iter_mut().find(|s| s.1.is_none()).map(|s| &mut s.1)
            };
            if let Some(target) = slot {
                *target = Some(sess);
            } else {
                remaining.push(sess);
            }
        }
        *pool = remaining;
    });
    let workers: Vec<Mutex<(Option<Z3Session>, Option<Z3Session>)>> = seeded.into_iter().map(Mutex::new).collect();
    let next = AtomicUsize::new(0);
    let outcomes: Vec<Mutex<Option<PendingOutcome>>> = (0..count).map(|_| Mutex::new(None)).collect();
    thread::scope(|scope| {
        for slot in &workers {
            let items = &items;
            let next = &next;
            let outcomes = &outcomes;
            let handle = thread::Builder::new().spawn_scoped(scope, move || {
                loop {
                    let idx = next.fetch_add(1, Ordering::Relaxed);
                    if idx >= count {
                        return;
                    }
                    let item = items[idx].lock().unwrap();
                    let is_lia = item.logic == "QF_LIA";
                    let session = {
                        let mut guard = slot.lock().unwrap();
                        if is_lia { guard.0.take() } else { guard.1.take() }
                    };
                    let mut outcome = run_pending_item(&item, session);
                    drop(item);
                    if let Some(kept) = outcome.keep_session.take() {
                        let mut guard = slot.lock().unwrap();
                        if kept.logic == "QF_LIA" {
                            guard.0 = Some(kept);
                        } else {
                            guard.1 = Some(kept);
                        }
                    }
                    *outcomes[idx].lock().unwrap() = Some(outcome);
                }
            });
            if let Err(e) = handle {
                for idx in 0..count {
                    let mut slot = outcomes[idx].lock().unwrap();
                    if slot.is_none() {
                        *slot = Some(PendingOutcome {
                            obligations: items[idx].lock().unwrap().obligations.len(),
                            passed: false,
                            cached: false,
                            failure_reason: Some(format!("cannot start proof worker thread ({e})")),
                            counterexample: Vec::new(),
                            keep_session: None,
                            ms: 0.0,
                        });
                    }
                }
                break;
            }
        }
    });
    const MAX_POOLED_PER_LOGIC: usize = 8;
    SESSION_POOL.with(|pool| {
        let mut pool = pool.borrow_mut();
        let mut lia_count = pool.iter().filter(|s| s.logic == "QF_LIA").count();
        let mut all_count = pool.iter().filter(|s| s.logic != "QF_LIA").count();
        for slot in &workers {
            let mut guard = slot.lock().unwrap();
            if let Some(session) = guard.0.take() {
                if !session.broken && lia_count < MAX_POOLED_PER_LOGIC {
                    pool.push(session);
                    lia_count += 1;
                }
            }
            if let Some(session) = guard.1.take() {
                if !session.broken && all_count < MAX_POOLED_PER_LOGIC {
                    pool.push(session);
                    all_count += 1;
                }
            }
        }
    });
    for idx in 0..count {
        let index = items[idx].lock().unwrap().index;
        let obligations = { let it = items[idx].lock().unwrap(); it.obligations.len() + it.discharged };
        let outcome = outcomes[idx].lock().unwrap().take();
        match outcome {
            Some(outcome) => apply_job_outcome(&mut results[index], outcome),
            None => {
                results[index].obligations = obligations;
                results[index].passed = false;
                results[index].cached = false;
                results[index].failure_reason = Some("proof worker did not run".into());
                results[index].counterexample = Vec::new();
            }
        }
    }
}

struct PendingOutcome {
    obligations: usize,
    passed: bool,
    cached: bool,
    failure_reason: Option<String>,
    counterexample: Vec<(String, String)>,
    keep_session: Option<Z3Session>,
    ms: f64,
}

fn apply_job_outcome(result: &mut ProofResult, outcome: PendingOutcome) {
    result.obligations = outcome.obligations;
    result.passed = outcome.passed;
    result.cached = outcome.cached;
    result.failure_reason = outcome.failure_reason;
    result.counterexample = outcome.counterexample;
    result.elapsed_ms += outcome.ms;
    if let Some(session) = outcome.keep_session {
        if !session.broken {
            SESSION_POOL.with(|pool| pool.borrow_mut().push(session));
        }
    }
}

fn finish_outcome_ms(
    item: &PendingProof,
    failed_reason: Option<String>,
    counterexample: Vec<(String, String)>,
    session: Option<Z3Session>,
    ms: f64,
) -> PendingOutcome {
    PendingOutcome {
        obligations: item.obligations.len() + item.discharged,
        passed: failed_reason.is_none(),
        cached: false,
        failure_reason: failed_reason,
        counterexample,
        keep_session: session,
        ms,
    }
}

fn send_setup(sess: &mut Z3Session, item: &PendingProof) -> Result<(), String> {
    sess.send("(push 1)\n")?;
    for line in item.decls.iter().chain(item.bounds.iter()).chain(item.req_asserts.iter()) {
        sess.send(line)?;
        sess.send("\n")?;
    }
    Ok(())
}

fn run_pending_item(item: &PendingProof, session: Option<Z3Session>) -> PendingOutcome {
    let started = std::time::Instant::now();
    let mut session = session.filter(|s| !s.broken && s.logic == item.logic);
    if session.is_none() {
        session = checkout_session(item.logic);
    }
    if session.is_none() {
        match Z3Session::start(item.logic) {
            Ok(s) => session = Some(s),
            Err(e) => return finish_outcome_ms(item, Some(e), Vec::new(), None, started.elapsed().as_secs_f64() * 1000.0),
        }
    }
    let mut sess = session.take().unwrap();
    if let Err(e) = send_setup(&mut sess, item) {
        sess.broken = true;
        return finish_outcome_ms(item, Some(e), Vec::new(), None, started.elapsed().as_secs_f64() * 1000.0);
    }
    let (reason, cex, ok) = solve_item(&mut sess, item, true);
    if sess.send("(pop 1)\n").is_err() || !ok {
        sess.broken = true;
    }
    let keep = (!sess.broken).then_some(sess);
    finish_outcome_ms(item, reason, cex, keep, started.elapsed().as_secs_f64() * 1000.0)
}

fn localize_item(sess: &mut Z3Session, item: &PendingProof, localized: bool) -> (Option<String>, Vec<(String, String)>, bool) {
    let mut failed_reason = None;
    let mut counterexample = Vec::new();
    let mut protocol_ok = true;
    for idx in 0..item.obligations.len() {
        let formula = &item.obligations[idx].1;
        let active_watch = item
            .obligation_watches
            .get(&idx)
            .map(|v| v.as_slice())
            .unwrap_or(&item.watched);
        let watch = if localized { active_watch } else { &[] };
        match sess.check_obligation(formula, watch) {
            Ok((st, _m)) if st == "unsat" => {}
            Ok((st, _m)) if st == "unknown" => {
                if failed_reason.is_none() {
                    failed_reason = Some(format!(
                        "{} (z3: unknown: timed out after {}ms or undecidable quantifier; simplify invariants or raise MAGIC_Z3_TIMEOUT_MS)",
                        item.obligations[idx].0, sess.timeout_ms
                    ));
                }
                break;
            }
            Ok((st, model)) => {
                if failed_reason.is_none() {
                    failed_reason = Some(format!("{} (z3: {st})", item.obligations[idx].0));
                    counterexample = model;
                }
                break;
            }
            Err(e) => {
                failed_reason = Some(e);
                protocol_ok = false;
                break;
            }
        }
    }
    (failed_reason, counterexample, protocol_ok)
}

fn solve_item(sess: &mut Z3Session, item: &PendingProof, localized: bool) -> (Option<String>, Vec<(String, String)>, bool) {
    let formulas: Vec<String> = item.obligations.iter().map(|(_, f)| f.clone()).collect();
    match sess.check_batch(&formulas) {
        Ok(status) if status == "unsat" => (None, Vec::new(), true),
        Ok(status) if status == "sat" || status == "unknown" => {
            localize_item(sess, item, localized)
        }
        Err(e) => (Some(e), Vec::new(), false),
        Ok(other) => (Some(format!("z3 protocol error: unexpected batch status {other}")), Vec::new(), false),
    }
}

fn run_batch_prepared(batch: &[PendingProof]) -> Option<Vec<PendingOutcome>> {
    let logic = batch[0].logic;
    let mut session = checkout_session(logic);
    if session.is_none() {
        session = Z3Session::start(logic).ok();
    }
    let mut sess = session?;
    if sess.rx.try_recv().is_ok() {
        sess.broken = true;
        return None;
    }
    let batch_start = Instant::now();
    let generation = sess.query_seq + 1;
    let mut sentinels = Vec::with_capacity(batch.len());
    for (i, item) in batch.iter().enumerate() {
        sess.query_seq += 1;
        let sentinel = format!("__MAGIC_STATUS_{generation}_B{i}_END__");
        if send_setup(&mut sess, item).is_err() {
            sess.broken = true;
            return None;
        }
        let formulas: Vec<String> = item.obligations.iter().map(|(_, f)| f.clone()).collect();
        if sess.send_negated_batch(&formulas).is_err()
            || sess.send("(check-sat)\n(echo \"").is_err()
            || sess.send(&sentinel).is_err()
            || sess.send("\")\n(pop 1)\n").is_err()
        {
            sess.broken = true;
            return None;
        }
        sentinels.push(sentinel);
    }
    if sess.flush().is_err() {
        sess.broken = true;
        return None;
    }
    let statuses = match sess.read_statuses_framed(&sentinels) {
        Ok(s) => s,
        Err(_) => {
            sess.broken = true;
            return None;
        }
    };
    let batch_share_ms = batch_start.elapsed().as_secs_f64() * 1000.0 / (batch.len() as f64);
    let mut outcomes = Vec::with_capacity(batch.len());
    for (item, status) in batch.iter().zip(&statuses) {
        if status == "unsat" {
            outcomes.push(finish_outcome_ms(item, None, Vec::new(), None, batch_share_ms));
        } else {
            let replay_start = Instant::now();
            if send_setup(&mut sess, item).is_err() {
                sess.broken = true;
                return None;
            }
            let (reason, cex, ok) = localize_item(&mut sess, item, true);
            if sess.send("(pop 1)\n").is_err() || !ok {
                sess.broken = true;
                return None;
            }
            let total_ms = batch_share_ms + replay_start.elapsed().as_secs_f64() * 1000.0;
            outcomes.push(finish_outcome_ms(item, reason, cex, None, total_ms));
        }
    }
    SESSION_POOL.with(|pool| pool.borrow_mut().push(sess));
    Some(outcomes)
}

thread_local! {
    static SESSION_POOL: std::cell::RefCell<Vec<Z3Session>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn checkout_session(logic: &'static str) -> Option<Z3Session> {
    SESSION_POOL.with(|pool| {
        let mut pool = pool.borrow_mut();
        let pos = pool.iter().position(|s| !s.broken && s.logic == logic)?;
        Some(pool.swap_remove(pos))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prove_src(src: &str) -> Vec<ProofResult> {
        let tokens = crate::lexer::lex(src).expect("lex succeeds");
        let mut prog = crate::parser::Parser::new(tokens).parse_program().expect("parse succeeds");
        let expr_count = crate::ast::assign_expr_ids(&mut prog);
        let (diags, type_info, concrete) = crate::check::check_program(&prog, expr_count);
        assert!(diags.is_empty(), "unexpected diagnostics: {diags:?}");
        prove_program(&concrete, &type_info, false)
    }

    fn passed(proofs: &[ProofResult], name: &str) -> bool {
        proofs.iter().find(|p| p.func == name).expect(name).passed
    }

    fn assert_unsupported(proofs: &[ProofResult], name: &str, reason: &str) {
        let proof = proofs.iter().find(|p| p.func == name).expect(name);
        assert!(!proof.passed, "{proof:?}");
        assert_eq!(proof.failure_reason.as_deref(), Some(reason), "{proof:?}");
    }

    #[test]
    fn composite_captures_reject_later_mutations() {
        let proofs = prove_src(r#"
struct Pair {
    xs: [i64]
    n: i64
}

enum Wrap {
    Two([i64], i64)
}

fn mutate(mut xs: [i64]) -> i64 {
    xs[0] = 8
    return 0
}

fn mutate_returning_5(mut xs: [i64]) -> [i64] {
    xs[0] = 8
    return [5]
}

fn tuple_lit_mutation() -> i64 {
    ensures result == 5
    let mut xs = [5]
    let p = (xs, mutate(mut xs))
    return p.0[0]
}

fn struct_lit_mutation() -> i64 {
    ensures result == 5
    let mut xs = [5]
    let p = Pair(xs: xs, n: mutate(mut xs))
    return p.xs[0]
}

fn enum_lit_mutation() -> i64 {
    ensures result == 5
    let mut xs = [5]
    let w = Wrap.Two(xs, mutate(mut xs))
    match w {
        Two(values, n) {
            return values[0]
        }
    }
}

fn bin_eq_mutation() -> bool {
    ensures result == true
    let mut xs = [5]
    return xs == mutate_returning_5(mut xs)
}

fn unrelated_capture() -> i64 {
    ensures result == 5
    let xs = [5]
    let mut ys = [6]
    let p = (xs, mutate(mut ys))
    return p.0[0]
}
"#);
        for (name, operation) in [
            ("tuple_lit_mutation", "later tuple element"),
            ("struct_lit_mutation", "later struct field"),
            ("enum_lit_mutation", "later variant argument"),
            ("bin_eq_mutation", "binary RHS"),
        ] {
            assert_unsupported(&proofs, name, &format!("proof_unsupported: {operation} mutates captured collection"));
        }
        assert!(passed(&proofs, "unrelated_capture"), "{proofs:?}");
    }

    #[test]
    fn struct_field_rebinding_invalidates_indexed_targets() {
        let proofs = prove_src(r#"
struct Box {
    xs: [i64]
}

fn replace_field(mut b: Box) -> i64 {
    ensures result == 7 and b.xs.len() == 1
    b.xs = [22]
    return 7
}

fn replace_field_index(mut b: Box) -> i64 {
    ensures result == 0 and b.xs.len() == 1
    b.xs = [22]
    return 0
}

fn replace_xs(mut xs: [i64]) -> i64 {
    xs = [22]
    return 7
}

fn forward_replace_field(mut b: Box) -> i64 {
    ensures result == 7 and b.xs.len() == 1
    return replace_xs(mut b.xs)
}

fn inline_replace_field(mut b: Box) -> i64 {
    b.xs = [22]
    return 7
}

fn contracted_field_rebind_rhs() -> i64 {
    ensures result == 7
    let mut b = Box(xs: [5])
    b.xs[0] = replace_field(mut b)
    return b.xs[0]
}

fn contracted_field_rebind_idx() -> i64 {
    ensures result == 7
    let mut b = Box(xs: [5])
    b.xs[replace_field_index(mut b)] = 7
    return b.xs[0]
}

fn forwarded_field_rebind_rhs() -> i64 {
    ensures result == 7
    let mut b = Box(xs: [5])
    b.xs[0] = forward_replace_field(mut b)
    return b.xs[0]
}

fn inlined_field_rebind_rhs() -> i64 {
    ensures result == 7
    let mut b = Box(xs: [5])
    b.xs[0] = inline_replace_field(mut b)
    return b.xs[0]
}
"#);
        for name in ["contracted_field_rebind_rhs", "forwarded_field_rebind_rhs", "inlined_field_rebind_rhs"] {
            assert_unsupported(&proofs, name, "proof_unsupported: assignment RHS rebinds target collection");
        }
        assert_unsupported(&proofs, "contracted_field_rebind_idx", "proof_unsupported: target index rebinds collection");
    }

    #[test]
    fn tuple_indexed_mutation_distinguishes_self_from_alias() {
        let proofs = prove_src(r#"
fn set_first(mut xs: [i64]) {
    xs[0] = 8
}

fn unaliased_tuple() -> i64 {
    ensures result == 8
    let mut t = ([5], 1)
    t.0[0] = 8
    return t.0[0]
}

fn unaliased_tuple_argument() -> i64 {
    ensures result == 8
    let mut t = ([5], 1)
    set_first(mut t.0)
    return t.0[0]
}

fn aliased_tuple() -> i64 {
    ensures result == 5
    let mut xs = [5]
    let mut t = (xs, 1)
    t.0[0] = 8
    return xs[0]
}
"#);
        for name in ["unaliased_tuple", "unaliased_tuple_argument"] {
            assert!(passed(&proofs, name), "{proofs:?}");
        }
        let proof = proofs.iter().find(|p| p.func == "aliased_tuple").unwrap();
        assert!(!proof.passed, "{proof:?}");
        assert!(proof.failure_reason.as_deref().is_some_and(|reason| reason.contains("may alias `xs`")), "{proof:?}");
    }

    #[test]
    fn compound_assign_evaluates_index_once() {
        let proofs = prove_src(r#"
fn next(mut i: i64) -> i64 {
    let prev = i
    i += 1
    return prev
}

fn compound_assign() -> i64 {
    ensures result == 16
    let i = 0
    let xs: [i64] = [10, 20, 30]
    xs[next(mut i)] += 5
    assert xs[1] == 20
    return xs[0] + i
}
"#);
        assert!(passed(&proofs, "compound_assign"), "{proofs:?}");
    }

    #[test]
    fn mutable_arguments_evaluate_index_once() {
        let proofs = prove_src(r#"
fn next(mut i: i64) -> i64 {
    let prev = i
    i += 1
    return prev
}

fn set_inline(mut x: i64) {
    x = 42
}

fn set_contract(mut x: i64) {
    ensures x == 42
    x = 42
}

fn mutable_index() -> i64 {
    ensures result == 2
    let i = 0
    let xs: [i64] = [10, 20, 30, 40, 50, 60]
    set_inline(mut xs[next(mut i)])
    assert xs[0] == 42 and xs[1] == 20
    set_contract(mut xs[next(mut i)])
    assert xs[1] == 42 and xs[2] == 30
    return i
}
"#);
        assert!(passed(&proofs, "mutable_index"), "{proofs:?}");
    }

    #[test]
    fn index_assign_evaluates_target_before_rhs() {
        let proofs = prove_src(r#"
fn next(mut i: i64) -> i64 {
    let prev = i
    i += 1
    return prev
}

fn index_assign() -> i64 {
    ensures result == 2
    let i = 0
    let xs: [i64] = [10, 20]
    xs[next(mut i)] = next(mut i)
    assert xs[0] == 1 and xs[1] == 20
    return i
}
"#);
        assert!(passed(&proofs, "index_assign"), "{proofs:?}");
    }

    #[test]
    fn while_havocs_mutations_from_its_condition() {
        let proofs = prove_src(r#"
fn tick(mut i: i64) -> bool {
    i += 1
    return i < 3
}

fn wrong_exit() -> i64 {
    ensures result == 1
    let i = 0
    while tick(mut i) {
        invariant i >= 0 and i <= 2
    }
    return i
}

fn correct_exit() -> i64 {
    ensures result == 3
    let i = 0
    while tick(mut i) {
        invariant i >= 0 and i <= 2
    }
    return i
}
"#);
        let wrong = proofs.iter().find(|p| p.func == "wrong_exit").unwrap();
        assert!(!wrong.passed, "{wrong:?}");
        assert!(wrong.failure_reason.as_deref().unwrap_or_default().contains("ensures"), "{wrong:?}");
        assert!(passed(&proofs, "correct_exit"), "{proofs:?}");
    }

    #[test]
    fn quantified_preconditions_check_arithmetic_safety() {
        let proofs = prove_src(r#"
fn quantified(x: u8) -> i64 {
    requires forall k in 0..1 { x + 1 > x }
    ensures result == 1
    return 1
}

fn overflowing_body() -> i64 {
    ensures result == 1
    let x: u8 = 255
    return quantified(x)
}

fn safe_body() -> i64 {
    ensures result == 1
    let x: u8 = 254
    return quantified(x)
}

fn quantified_bound(x: u8) -> i64 {
    requires forall k in x..x + 1 { k == x }
    ensures result == 1
    return 1
}

fn overflowing_bound() -> i64 {
    ensures result == 1
    let x: u8 = 255
    return quantified_bound(x)
}

fn empty_range(x: u8) -> i64 {
    requires forall k in 0..0 { x + 1 > x }
    ensures result == 1
    return 1
}

fn safe_empty_range() -> i64 {
    ensures result == 1
    let x: u8 = 255
    return empty_range(x)
}
"#);
        for name in ["overflowing_body", "overflowing_bound"] {
            let bad = proofs.iter().find(|p| p.func == name).unwrap();
            assert!(!bad.passed, "{bad:?}");
            assert!(bad.failure_reason.as_deref().unwrap_or_default().contains("requires trap check"), "{bad:?}");
        }
        assert!(passed(&proofs, "safe_body"), "{proofs:?}");
        assert!(passed(&proofs, "safe_empty_range"), "{proofs:?}");
    }

    #[test]
    fn consume_preserves_argument_effects() {
        let proofs = prove_src(r#"
fn tick(mut i: u8) -> u8 {
    i += 1
    return i
}

fn consume_tick() -> u8 {
    ensures result == 1
    let i: u8 = 0
    consume(move tick(mut i))
    return i
}

fn consume_overflow() -> u8 {
    ensures result == 255
    let i: u8 = 255
    consume(move tick(mut i))
    return i
}

fn consume_multi_ok() -> u8 {
    ensures result == 2
    let mut i: u8 = 0
    consume(move 0, move tick(mut i), move tick(mut i))
    return i
}

fn consume_multi_bad() -> u8 {
    ensures result == 0
    let mut i: u8 = 0
    consume(move 0, move tick(mut i))
    return i
}

fn consume_second_overflow() -> u8 {
    ensures result == 255
    let mut i: u8 = 255
    consume(move 0, move tick(mut i))
    return i
}
"#);
        assert!(passed(&proofs, "consume_tick"), "{proofs:?}");
        assert!(passed(&proofs, "consume_multi_ok"), "{proofs:?}");
        assert!(!passed(&proofs, "consume_multi_bad"), "{proofs:?}");
        let bad = proofs.iter().find(|p| p.func == "consume_overflow").unwrap();
        assert!(!bad.passed, "{bad:?}");
        assert!(bad.failure_reason.as_deref().unwrap_or_default().contains("overflow check"), "{bad:?}");
        let bad2 = proofs.iter().find(|p| p.func == "consume_second_overflow").unwrap();
        assert!(!bad2.passed, "{bad2:?}");
        assert!(bad2.failure_reason.as_deref().unwrap_or_default().contains("overflow check"), "{bad2:?}");
    }

    fn slice_val(data: &str, len: &str) -> SymVal {
        SymVal::Array {
            data: SymArrayData::Int(data.into(), IntKind::I64),
            len: len.into(),
            elem_ty: Type::I64,
            origins: BTreeSet::new(),
        }
    }

    #[test]
    fn list_equality_binds_one_index_per_nesting_depth() {
        let smt = slice_val("a0", "la0")
            .eq_expr(&slice_val("b0", "lb0"), 0)
            .expect("equality is expressible");
        assert!(smt.contains("(forall (($eq_i_0 Int))"), "{smt}");
        assert!(!smt.contains("$eq_i_1"), "{smt}");
        let nested = slice_val("a0", "la0")
            .eq_expr(&slice_val("b0", "lb0"), 1)
            .expect("equality is expressible");
        assert!(nested.contains("(forall (($eq_i_1 Int))"), "{nested}");
        assert!(!nested.contains("$eq_i_0"), "{nested}");
        let siblings = SymVal::Tuple(vec![slice_val("a0", "la0"), slice_val("a1", "la1")])
            .eq_expr(
                &SymVal::Tuple(vec![slice_val("b0", "lb0"), slice_val("b1", "lb1")]),
                0,
            )
            .expect("equality is expressible");
        assert!(siblings.contains("(= la0 lb0)"), "{siblings}");
        assert!(siblings.contains("(= la1 lb1)"), "{siblings}");
    }

    #[test]
    fn list_equality_formula_is_accepted_by_z3() {
        let smt = slice_val("a0", "la0")
            .eq_expr(&slice_val("b0", "lb0"), 0)
            .expect("equality is expressible");
        let mut sess = Z3Session::start("ALL").expect("z3 is available");
        sess.send("(declare-const a0 (Array Int Int))\n").unwrap();
        sess.send("(declare-const b0 (Array Int Int))\n").unwrap();
        sess.send("(declare-const la0 Int)\n").unwrap();
        sess.send("(declare-const lb0 Int)\n").unwrap();
        sess.send("(assert (= la0 1))\n").unwrap();
        sess.send("(assert (= lb0 1))\n").unwrap();
        let (proved, _) = sess
            .check_obligation(
                &format!("(=> {smt} (= (select a0 0) (select b0 0)))"),
                &[],
            )
            .expect("z3 responds");
        assert_eq!(proved, "unsat");
        let (weaker, _) = sess
            .check_obligation("(=> (= (select a0 0) (select b0 0)) (not (= la0 lb0)))", &[])
            .expect("z3 responds");
        assert_eq!(weaker, "sat", "length agreement stays a separate conjunct");
    }

    #[test]
    fn callee_requires_overflow_is_checked_at_call_site() {
        let src = concat!(
            "fn needs_room(x: i64) -> i64 {\n",
            "    requires x + 1 > 0\n",
            "    ensures result > 0\n",
            "    return x + 1\n",
            "}\n\n",
            "fn leaky_caller(y: i64) -> i64 {\n",
            "    requires y > 0\n",
            "    ensures result > 0\n",
            "    return needs_room(y)\n",
            "}\n\n",
            "fn safe_caller(y: i64) -> i64 {\n",
            "    requires y > 0 and y < 100\n",
            "    ensures result > 0\n",
            "    return needs_room(y)\n",
            "}\n"
        );
        let proofs = prove_src(src);
        assert!(passed(&proofs, "needs_room"));
        assert!(!passed(&proofs, "leaky_caller"));
        let leaky = proofs.iter().find(|p| p.func == "leaky_caller").unwrap();
        let reason = leaky.failure_reason.clone().unwrap_or_default();
        assert!(reason.contains("requires trap check"), "{reason}");
        assert!(passed(&proofs, "safe_caller"));
    }

    #[test]
    fn own_precondition_overflow_is_not_assumed_unsoundly() {
        let src = concat!(
            "fn entry_assumes_no_overflow(x: i64) -> i64 {\n",
            "    requires x > 0\n",
            "    requires x + 1 > 0\n",
            "    ensures result > 1\n",
            "    return x + 1\n",
            "}\n\n",
            "fn entry_bounded(x: i64) -> i64 {\n",
            "    requires x > 0 and x < 100\n",
            "    requires x + 1 > 0\n",
            "    ensures result > 1\n",
            "    return x + 1\n",
            "}\n\n",
            "fn entry_not_max(x: i64) -> i64 {\n",
            "    requires x + 1 > 0\n",
            "    ensures x < 9223372036854775807\n",
            "    return 0\n",
            "}\n"
        );
        let proofs = prove_src(src);
        assert!(passed(&proofs, "entry_assumes_no_overflow"));
        assert!(passed(&proofs, "entry_bounded"));
        assert!(passed(&proofs, "entry_not_max"));
    }

    #[test]
    fn loop_invariant_arithmetic_is_checked_for_overflow() {
        let src = concat!(
            "fn grow(n: i64) -> i64 {\n",
            "    requires n >= 0\n",
            "    ensures result >= 0\n",
            "    let i: i64 = 0\n",
            "    while i < n {\n",
            "        invariant i + 1 > 0\n",
            "        i += 1\n",
            "    }\n",
            "    return i\n",
            "}\n"
        );
        let proofs = prove_src(src);
        assert!(!passed(&proofs, "grow"));
    }

    #[test]
    fn ensures_arithmetic_is_checked_for_overflow() {
        let src = concat!(
            "fn overflowing_ensures(x: i64) -> i64 {\n",
            "    ensures x + 1 > 0\n",
            "    return 0\n",
            "}\n\n",
            "fn bounded_ensures(x: i64) -> i64 {\n",
            "    requires x >= 0 and x < 100\n",
            "    ensures x + 1 > 0\n",
            "    return 0\n",
            "}\n"
        );
        let proofs = prove_src(src);
        assert!(!passed(&proofs, "overflowing_ensures"));
        let bad = proofs.iter().find(|p| p.func == "overflowing_ensures").unwrap();
        let reason = bad.failure_reason.clone().unwrap_or_default();
        assert!(reason.contains("ensures trap check"), "{reason}");
        assert!(passed(&proofs, "bounded_ensures"));
    }

    #[test]
    fn indexed_assignments_reject_rhs_collection_rebinding() {
        let proofs = prove_src(r#"
fn replace(mut xs: [i64]) -> i64 {
    xs = [22]
    return 7
}

fn index_assign_rebind() -> i64 {
    ensures result == 7
    let mut xs = [10]
    xs[0] = match Some(1) { Some(_) => replace(mut xs), None => 0 }
    return xs[0]
}

fn compound_assign_rebind() -> i64 {
    ensures result == 17
    let mut xs = [10]
    xs[0] += match Some(1) { Some(_) => replace(mut xs), None => 0 }
    return xs[0]
}
"#);
        for name in ["index_assign_rebind", "compound_assign_rebind"] {
            let proof = proofs.iter().find(|p| p.func == name).unwrap();
            assert!(!proof.passed, "{proof:?}");
            assert_eq!(proof.failure_reason.as_deref(), Some("proof_unsupported: assignment RHS rebinds target collection"));
        }
    }

    #[test]
    fn existential_entry_precondition_does_not_assume_body_safety() {
        let proofs = prove_src(r#"
fn testq(x: u8) -> u8 {
    requires exists k in 0..2 { k == 0 or x + 1 > x }
    ensures result < 255
    return x
}
"#);
        let proof = proofs.iter().find(|p| p.func == "testq").unwrap();
        assert!(!proof.passed, "{proof:?}");
        assert!(proof.failure_reason.as_deref().unwrap_or_default().contains("ensures"), "{proof:?}");
        assert!(proof.counterexample.iter().any(|(name, value)| name == "x" && value == "255"), "{proof:?}");
    }

    #[test]
    fn mutable_argument_input_reflects_later_argument_effects() {
        let proofs = prove_src(r#"
fn set(mut n: i64) -> i64 {
    n = 7
    return 1
}

fn step(mut n: i64, amount: i64) -> i64 {
    n = n + amount
    return n
}

fn stale_input() -> i64 {
    ensures result == 5
    let mut xs = [4]
    return step(mut xs[0], set(mut xs[0]))
}

fn current_input() -> i64 {
    ensures result == 8
    let mut xs = [4]
    return step(mut xs[0], set(mut xs[0]))
}

fn replace(mut xs: [i64]) -> i64 {
    xs = [22]
    return 1
}

fn rebound_argument() -> i64 {
    ensures result == 23
    let mut xs = [4]
    return step(mut xs[0], replace(mut xs))
}
"#);
        let stale = proofs.iter().find(|p| p.func == "stale_input").unwrap();
        assert!(!stale.passed, "{stale:?}");
        assert!(stale.failure_reason.as_deref().unwrap_or_default().contains("ensures"), "{stale:?}");
        assert!(passed(&proofs, "current_input"), "{proofs:?}");
        let rebound = proofs.iter().find(|p| p.func == "rebound_argument").unwrap();
        assert!(!rebound.passed, "{rebound:?}");
        assert_eq!(rebound.failure_reason.as_deref(), Some("proof_unsupported: later argument rebinds mutable argument collection"));
    }

    #[test]
    fn indexed_reads_distinguish_mutation_and_rebinding() {
        let proofs = prove_src(r#"
fn mutate(mut xs: [i64]) -> i64 {
    xs[0] = 22
    return 0
}

fn replace(mut xs: [i64]) -> i64 {
    xs = [22]
    return 0
}

fn mutate_and_replace(mut xs: [i64]) -> i64 {
    mutate(mut xs)
    return replace(mut xs)
}

fn current_read() -> i64 {
    ensures result == 22
    let mut xs = [10]
    return xs[mutate(mut xs)]
}

fn stale_read() -> i64 {
    ensures result == 10
    let mut xs = [10]
    return xs[mutate(mut xs)]
}

fn detached_read() -> i64 {
    ensures result == 10
    let mut xs = [10]
    return xs[replace(mut xs)]
}

fn mixed_read() -> i64 {
    ensures result == 10
    let mut xs = [10]
    return xs[mutate_and_replace(mut xs)]
}
"#);
        assert!(passed(&proofs, "current_read"), "{proofs:?}");
        assert!(passed(&proofs, "detached_read"), "{proofs:?}");
        let stale = proofs.iter().find(|p| p.func == "stale_read").unwrap();
        assert!(!stale.passed && stale.failure_reason.as_deref().unwrap_or_default().contains("ensures"), "{stale:?}");
        let mixed = proofs.iter().find(|p| p.func == "mixed_read").unwrap();
        assert!(!mixed.passed && mixed.failure_reason.as_deref().unwrap_or_default().starts_with("proof_unsupported:"), "{mixed:?}");
    }

    #[test]
    fn indexed_assignments_reject_index_collection_rebinding() {
        let proofs = prove_src(r#"
fn replace(mut xs: [i64]) -> i64 {
    xs = [22]
    return 0
}

fn forward_replace(mut xs: [i64]) -> i64 {
    ensures result == 0
    return replace(mut xs)
}

fn assign_after_rebind() -> i64 {
    ensures result == 7
    let mut xs = [10]
    xs[replace(mut xs)] = 7
    return xs[0]
}

fn compound_after_rebind() -> i64 {
    ensures result == 29
    let mut xs = [10]
    xs[forward_replace(mut xs)] += 7
    return xs[0]
}
"#);
        for name in ["assign_after_rebind", "compound_after_rebind"] {
            let proof = proofs.iter().find(|p| p.func == name).unwrap();
            assert!(!proof.passed, "{proof:?}");
            assert_eq!(proof.failure_reason.as_deref(), Some("proof_unsupported: target index rebinds collection"));
        }
    }

    #[test]
    fn non_rebinding_mutable_helpers_preserve_indexed_targets() {
        let proofs = prove_src(r#"
fn read_index(mut xs: [i64]) -> i64 {
    requires len(xs) == 1
    ensures result == 0
    return xs[0] - xs[0]
}

fn set_index(mut xs: [i64]) -> i64 {
    xs[0] = 8
    return 0
}

fn forward_set_index(mut xs: [i64]) -> i64 {
    requires len(xs) == 1
    ensures len(xs) == 1 and result == 0 and xs[0] == 8
    return set_index(mut xs)
}

fn assign_after_read() -> i64 {
    ensures result == 7
    let mut xs = [5]
    xs[read_index(mut xs)] = 7
    return xs[0]
}

fn assign_after_mutation() -> i64 {
    ensures result == 7
    let mut xs = [5]
    xs[forward_set_index(mut xs)] = 7
    return xs[0]
}

fn read_after_mutation() -> i64 {
    ensures result == 8
    let mut xs = [5]
    return xs[forward_set_index(mut xs)]
}
"#);
        for name in ["assign_after_read", "assign_after_mutation", "read_after_mutation"] {
            assert!(passed(&proofs, name), "{proofs:?}");
        }
    }

    #[test]
    fn captured_collection_arguments_reject_mutation_through_aliases() {
        let proofs = prove_src(r#"
fn read_first(xs: [i64], index: i64) -> i64 {
    return xs[index]
}

fn set_elem(mut xs: [i64]) -> i64 {
    xs[0] = 8
    return 0
}

fn via_alias() -> i64 {
    ensures result == 5
    let mut xs = [5]
    let mut ys = xs
    return read_first(xs, set_elem(mut ys))
}

fn via_reassigned_alias() -> i64 {
    ensures result == 5
    let mut xs = [5]
    let mut ys = [0]
    ys = xs
    return read_first(xs, set_elem(mut ys))
}

fn via_same_binding() -> i64 {
    ensures result == 5
    let mut xs = [5]
    return read_first(xs, set_elem(mut xs))
}

fn via_unrelated_binding() -> i64 {
    ensures result == 5
    let xs = [5]
    let mut ys = [0]
    return read_first(xs, set_elem(mut ys))
}

fn mutate_value(xs: [i64]) -> i64 {
    requires len(xs) == 1
    let mut ys = xs
    return set_elem(mut ys)
}

fn via_value_argument() -> i64 {
    ensures result == 5
    let xs = [5]
    mutate_value(xs)
    return xs[0]
}
"#);
        let via_value = proofs.iter().find(|p| p.func == "via_value_argument").unwrap();
        assert!(!via_value.passed, "{via_value:?}");
        assert_eq!(via_value.failure_reason.as_deref(), Some("proof_unsupported: callee may mutate collection passed by value"));
        for name in ["via_alias", "via_reassigned_alias", "via_same_binding"] {
            let proof = proofs.iter().find(|p| p.func == name).unwrap();
            let reason = proof.failure_reason.as_deref().unwrap_or_default();
            assert!(!proof.passed && (reason.contains("aliased collection") || reason.contains("mutates captured collection")), "{proof:?}");
        }
        assert!(passed(&proofs, "via_unrelated_binding"), "{proofs:?}");
    }

    #[test]
    fn quantified_safety_follows_runtime_iteration_and_branch_order() {
        let proofs = prove_src(r#"
fn early_exists(x: u8) -> u8 {
    requires exists k in 0..2 { k == 0 or x + 1 > x }
    ensures result == x
    return x
}

fn single_exists(x: u8) -> u8 {
    requires exists k in 0..1 { x + 1 > x }
    ensures result < 255
    return x
}

fn single_forall(x: u8) -> u8 {
    requires forall k in 0..1 { x + 1 > x }
    ensures result < 255
    return x
}

fn exists_at_limit() -> u8 {
    ensures result == 255
    let x: u8 = 255
    return early_exists(x)
}

fn forall_at_limit() -> u8 {
    ensures result == 255
    let x: u8 = 255
    return single_forall(x)
}

fn exists_still_checks_first_iteration(x: u8) -> u8 {
    requires exists k in 0..2 { if k == 0 { x + 1 > 0 and k != 0 } else { true } }
    ensures result < 255
    return x
}

fn guard_both_branches(x: u8) -> u8 {
    requires forall k in 0..2 { if k == 0 { k != 0 and x + 1 > x } else { x + 1 > x } }
    return x
}

fn forall_stops_at_first_false() -> u8 {
    ensures result == 255
    let x: u8 = 255
    return guard_both_branches(x)
}
"#);
        for name in ["single_exists", "single_forall", "exists_at_limit", "exists_still_checks_first_iteration"] {
            assert!(passed(&proofs, name), "{proofs:?}");
        }
        let forall_limit = proofs.iter().find(|p| p.func == "forall_at_limit").unwrap();
        assert!(!forall_limit.passed && forall_limit.failure_reason.as_deref().unwrap_or_default().contains("requires trap check"), "{forall_limit:?}");
        let early_false = proofs.iter().find(|p| p.func == "forall_stops_at_first_false").unwrap();
        let reason = early_false.failure_reason.as_deref().unwrap_or_default();
        assert!(!early_false.passed && reason.contains("requires") && !reason.contains("trap check"), "{early_false:?}");
    }

    #[test]
    fn push_preserves_i64_len_bound() {
        let proofs = prove_src(r#"
fn push_nonneg(mut xs: [i64], v: i64) {
    requires xs.len() < 100 and v >= 0
    requires forall k in 0..xs.len() { xs[k] >= 0 }
    ensures xs.len() == old(xs.len()) + 1
    ensures xs[old(xs.len())] == v
    ensures forall k in 0..xs.len() { xs[k] >= 0 }
    xs.push(v)
}

fn push_len_stays_in_i64(mut xs: [i64]) -> i64 {
    requires xs.len() < 100
    ensures result == xs.len()
    xs.push(1)
    return xs.len() + 0
}

fn push_at_max_len(mut xs: [i64]) -> i64 {
    requires xs.len() == 9223372036854775807
    ensures true
    xs.push(1)
    return xs.len()
}
"#);
        assert!(passed(&proofs, "push_nonneg"), "{proofs:?}");
        assert!(passed(&proofs, "push_len_stays_in_i64"), "{proofs:?}");
        let maxed = proofs.iter().find(|p| p.func == "push_at_max_len").unwrap();
        assert!(!maxed.passed, "{maxed:?}");
        assert!(maxed.failure_reason.as_deref().unwrap_or_default().contains("length"), "{maxed:?}");
    }

    #[test]
    fn runtime_quantifier_body_mutations_are_refused() {
        let proofs = prove_src(r#"
fn stop(mut i: i64) -> i64 {
    i = 1
    return 2
}

fn bad_exists() -> i64 {
    ensures result == 0
    let mut i = 0
    let _ = exists j in 0..2 { stop(mut i) == 2 }
    return i
}

fn bad_forall() -> i64 {
    ensures result == 0
    let mut i = 0
    let _ = forall j in 0..2 { stop(mut i) == 2 }
    return i
}

fn bad_nested() -> i64 {
    ensures result == 0
    let mut i = 0
    let _ = exists j in 0..2 { exists k in i..(stop(mut i) + 0) { k == 0 } }
    return i
}

fn bad_nested_body() -> i64 {
    ensures result == 0
    let mut i = 0
    let _ = exists j in 0..2 { exists k in 0..2 { stop(mut i) == 2 } }
    return i
}

fn bad_nested_forall_body() -> i64 {
    ensures result == 0
    let mut i = 0
    let _ = forall j in 0..2 { forall k in 0..2 { stop(mut i) == 2 } }
    return i
}

fn ok_bounds() -> i64 {
    ensures result == 1
    let mut i = 0
    let _ = exists j in (stop(mut i) - 2)..(i + 1) { j == 0 }
    return i
}
"#);
        assert!(!passed(&proofs, "bad_exists"), "{proofs:?}");
        assert!(!passed(&proofs, "bad_forall"), "{proofs:?}");
        assert!(!passed(&proofs, "bad_nested"), "{proofs:?}");
        assert!(!passed(&proofs, "bad_nested_body"), "{proofs:?}");
        assert!(!passed(&proofs, "bad_nested_forall_body"), "{proofs:?}");
        assert!(passed(&proofs, "ok_bounds"), "{proofs:?}");
    }

    #[test]
    fn runtime_quantifier_callee_preconditions_are_checked() {
        let proofs = prove_src(r#"
fn positive(x: i64) -> bool {
    requires x > 0
    return true
}

fn positive_ens(x: i64) -> bool {
    requires x > 0
    ensures result == true
    return true
}

fn loop_helper(x: i64) -> bool {
    let mut k = 0
    while k < x {
        invariant k >= 0
        k += 1
    }
    return k == x
}

fn bad_quant() -> bool {
    ensures result == true
    return forall j in 0..1 { positive(j) }
}

fn bad_nested() -> bool {
    ensures result == true
    return exists i in 0..1 { forall j in 0..1 { positive(j) } }
}

fn bad_ens() -> bool {
    ensures result == true
    return forall j in 0..1 { positive_ens(j) }
}

fn ok_skip() -> bool {
    ensures result == true
    return exists j in 0..2 { if j == 0 { true } else { positive(0) } }
}

fn ok_valid() -> bool {
    ensures result == true
    return forall j in 1..4 { positive(j) }
}

fn ok_valid_ens() -> bool {
    ensures result == true
    return forall j in 1..4 { positive_ens(j) }
}

fn bad_loop_in_quant() -> bool {
    ensures result == true
    return forall j in 0..2 { loop_helper(j) }
}

fn bad_try_in_quant() -> Result<bool, i64> {
    ensures true
    let err: Result<bool, i64> = Err(1)
    let ok = forall j in 0..1 { err? }
    return Ok(ok)
}
"#);
        assert!(!passed(&proofs, "bad_quant"), "{proofs:?}");
        assert!(!passed(&proofs, "bad_nested"), "{proofs:?}");
        assert!(!passed(&proofs, "bad_ens"), "{proofs:?}");
        assert!(passed(&proofs, "ok_skip"), "{proofs:?}");
        assert!(passed(&proofs, "ok_valid"), "{proofs:?}");
        assert!(passed(&proofs, "ok_valid_ens"), "{proofs:?}");
        assert!(!passed(&proofs, "bad_loop_in_quant"), "{proofs:?}");
        assert!(!passed(&proofs, "bad_try_in_quant"), "{proofs:?}");
    }

    #[test]
    fn recursive_preconditions_refuse_without_overflow_and_small_unrolled_loops_prove() {
        let proofs = prove_src(r#"
fn rec_req(n: i64) -> bool {
    requires n == 0 or rec_req(n - 1)
    return true
}

fn rec_quant(n: i64) -> bool {
    requires forall i in 0..n { rec_quant(i) }
    return true
}

fn small_loop() -> bool {
    for j in 0..2 {
        assert j < 2
    }
    return true
}

fn ok_small_in_quant() -> bool {
    ensures result == true
    return forall i in 0..3 { small_loop() }
}

fn ok_small_in_spec() -> i64 {
    ensures forall j in 1..3 { small_loop() }
    return 4
}
"#);
        assert!(!passed(&proofs, "rec_req"), "{proofs:?}");
        assert!(!passed(&proofs, "rec_quant"), "{proofs:?}");
        assert!(passed(&proofs, "ok_small_in_quant"), "{proofs:?}");
        assert!(passed(&proofs, "ok_small_in_spec"), "{proofs:?}");
    }

    #[test]
    fn recursive_struct_invariants_refuse_and_quantifier_binders_avoid_capture() {
        let proofs = prove_src(r#"
fn positive(x: i64) -> bool {
    requires x > 0
    return true
}

fn id_contract(x: i64) -> i64 {
    ensures result == x
    return x
}

fn ok_if_contract(x: i64) -> i64 {
    ensures result == x
    return if true { id_contract(x) } else { 0 }
}

fn ok_prev_binder() -> i64 {
    ensures result == 7
    let b = forall prev in 0..2 { 1 / (1 - prev) == 2 }
    return if b { 0 } else { 7 }
}

fn ok_loop_names(loop_0_x: i64, exit_0_x: i64) -> i64 {
    ensures result == 2
    let mut x = 0
    while x < 2 {
        invariant x >= 0 and x <= 2
        x = x + 1
    }
    return if loop_0_x == exit_0_x { x } else { x }
}

fn bad_capture_simple(__q_i_0: i64) -> bool {
    ensures result == true
    return forall i in 0..1 { __q_i_0 == i }
}

fn bad_capture_req(__q_i_0: i64) -> bool {
    ensures result == true
    return forall i in 1..2 { positive(__q_i_0) }
}

fn bad_capture_spec(__q_i_0: i64) -> i64 {
    ensures forall i in 0..1 { __q_i_0 == i }
    return __q_i_0
}
"#);
        assert!(passed(&proofs, "ok_if_contract"), "{proofs:?}");
        assert!(passed(&proofs, "ok_prev_binder"), "{proofs:?}");
        assert!(passed(&proofs, "ok_loop_names"), "{proofs:?}");
        assert!(!passed(&proofs, "bad_capture_simple"), "{proofs:?}");
        assert!(!passed(&proofs, "bad_capture_req"), "{proofs:?}");
        assert!(!passed(&proofs, "bad_capture_spec"), "{proofs:?}");
    }

    #[test]
    fn smt_field_and_binder_names_are_disjoint_and_z3_errors_do_not_desync() {
        let proofs = prove_src(r#"
struct Cell { x: i64 }

fn count_binder() -> i64 {
    ensures result == 3
    let mut a = Cell(x: 0)
    for a__x in 0..3 {
        invariant a.x == a__x
        a.x = a.x + 1
    }
    return a.x
}

fn count_fields() -> i64 {
    ensures result == 3
    let mut a = Cell(x: 0)
    let mut a__x = 0
    for i in 0..3 {
        invariant a.x == i and a__x == i
        a.x = a.x + 1
        a__x = a__x + 1
    }
    return a__x
}

fn wrong() -> i64 {
    ensures result == 0
    return 1
}
"#);
        assert!(passed(&proofs, "count_binder"), "{proofs:?}");
        assert!(passed(&proofs, "count_fields"), "{proofs:?}");
        assert!(!passed(&proofs, "wrong"), "{proofs:?}");

        let mut sess = Z3Session::start("ALL").expect("z3");
        sess.send("(push 1)\n(declare-const dup Int)\n(declare-const dup Int)\n").unwrap();
        let err = sess.check_obligation("false", &[]).expect_err("z3 error must not pass as status");
        assert!(err.contains("z3 protocol error"), "{err}");

        let mut sess2 = Z3Session::start("ALL").expect("z3");
        sess2.send("(push 1)\n").unwrap();
        let merr = sess2
            .check_obligation(
                "false",
                &[WatchTarget {
                    label: "nonexistent_sym".to_string(),
                    expr: "nonexistent_sym".to_string(),
                    sort: WatchSort::Int,
                }],
            )
            .expect_err("z3 get-value error must fail and poison session");
        assert!(merr.contains("z3 model protocol error"), "{merr}");

        let parsed = parse_model_strict(
            "((a$f$y$f$z 1) (a$f$y__z 2) (a__y__z 3))",
            &[
                ("a$f$y$f$z".to_string(), WatchSort::Int),
                ("a$f$y__z".to_string(), WatchSort::Int),
                ("a__y__z".to_string(), WatchSort::Int),
            ],
        )
        .expect("valid model");
        assert_eq!(
            parsed,
            vec![
                ("a.y.z".to_string(), "1".to_string()),
                ("a.y__z".to_string(), "2".to_string()),
                ("a__y__z".to_string(), "3".to_string()),
            ]
        );
        let x_int = &[("x".to_string(), WatchSort::Int)];
        let b_bool = &[("b".to_string(), WatchSort::Bool)];
        assert!(parse_model_strict("((x))", x_int).is_err());
        assert!(parse_model_strict("((x))\n((x 1))", x_int).is_err());
        assert!(parse_model_strict("unsupported", x_int).is_err());
        assert!(parse_model_strict("((x 1)", x_int).is_err());
        assert!(parse_model_strict("((x ()))", x_int).is_err());
        assert!(parse_model_strict("((x ((()))))", x_int).is_err());
        assert!(parse_model_strict("((x (- )))", x_int).is_err());
        assert!(parse_model_strict("((x (- 1 2)))", x_int).is_err());
        assert!(parse_model_strict("((x true))", x_int).is_err());
        assert!(parse_model_strict("((b ()))", b_bool).is_err());
        assert!(parse_model_strict("((b 1))", b_bool).is_err());
        assert_eq!(parse_model_strict("((x (- 5)))", x_int).unwrap(), vec![("x".to_string(), "-5".to_string())]);
        assert_eq!(parse_model_strict("((b false))", b_bool).unwrap(), vec![("b".to_string(), "false".to_string())]);

        let mut sess3 = Z3Session::start("ALL").expect("z3");
        sess3.send("(push 1)\n").unwrap();
        let (st1, _) = sess3.check_obligation("true", &[]).expect("first framed query");
        assert_eq!(st1, "unsat");
        sess3.send("(echo \"unsat\")\n").unwrap();
        let dup_err = sess3
            .check_obligation("false", &[])
            .expect_err("duplicate status before framed check-sat must fail");
        assert!(dup_err.contains("z3 protocol error"), "{dup_err}");

        let wild_proofs = prove_src(r#"
fn ignore(mut _: i64, _: i64) {}
fn ignore_both(mut _: i64, mut _: i64) {}

fn wild_ok() -> i64 {
    ensures result == 1
    let mut x = 1
    ignore(mut x, 2)
    return x
}

fn wild_bad() -> i64 {
    ensures result == 2
    let mut x = 1
    ignore(mut x, 2)
    return x
}

fn wild_mut_ok() -> i64 {
    ensures result == 1
    let mut x = 1
    let mut y = 2
    ignore_both(mut x, mut y)
    return x
}

fn wild_mut_bad() -> i64 {
    ensures result == 2
    let mut x = 1
    let mut y = 2
    ignore_both(mut x, mut y)
    return x
}
"#);
        assert!(passed(&wild_proofs, "wild_ok"), "{wild_proofs:?}");
        assert!(!passed(&wild_proofs, "wild_bad"), "{wild_proofs:?}");
        assert!(passed(&wild_proofs, "wild_mut_ok"), "{wild_proofs:?}");
        assert!(!passed(&wild_proofs, "wild_mut_bad"), "{wild_proofs:?}");
    }

    #[test]
    fn effect_handler_contracts_prove_positive_and_reject_false() {
        let ok_proofs = prove_src(r#"
effect Weight { fn factor() -> i64 }
struct Policy { scale: i64 }
impl Weight for Policy {
    fn factor(self) -> i64 { return 2 }
}
fn weight() -> i64 needs { Weight } {
    ensures result > 0
    return Weight.factor()
}
fn main() needs { io } {
    handle Weight with Policy(scale: 2) { print(weight()) }
}
"#);
        assert!(!ok_proofs.is_empty(), "{ok_proofs:?}");
        assert!(ok_proofs.iter().all(|p| p.passed), "{ok_proofs:?}");

        let bad_proofs = prove_src(r#"
effect Weight { fn factor() -> i64 }
struct Policy { scale: i64 }
impl Weight for Policy {
    fn factor(self) -> i64 { return 2 }
}
fn weight_bad(x: i64) -> i64 needs { Weight } {
    requires x >= 0
    ensures result > 10
    return Weight.factor() + x
}
fn main() needs { io } {
    handle Weight with Policy(scale: 2) { print(weight_bad(1)) }
}
"#);
        assert!(bad_proofs.iter().any(|p| !p.passed && p.failure_reason.as_deref().is_some_and(|r| !r.contains("protocol error"))), "{bad_proofs:?}");
    }

    #[test]
    fn astra_v041_review_regressions() {
        let p1 = prove_src(r#"
fn edit(mut xs: [i64]) -> i64 { xs[0] = 9; return 0 }
fn edit_hi(mut xs: [i64]) -> i64 { xs[0] = 9; return 1 }
fn grow(mut xs: [i64]) -> i64 { xs.push(7); return 0 }
fn stale_lo_bad() -> i64 {
    ensures result == 1
    let mut xs = [1]
    let ys = xs[edit(mut xs)..1]
    return ys[0]
}
fn stale_lo_ok() -> i64 {
    ensures result == 9
    let mut xs = [1]
    let ys = xs[edit(mut xs)..1]
    return ys[0]
}
fn stale_hi_bad() -> i64 {
    ensures result == 1
    let mut xs = [1]
    let ys = xs[0..edit_hi(mut xs)]
    return ys[0]
}
fn stale_end_bad() -> i64 {
    ensures result == 1
    let mut xs = [1]
    let ys = xs[grow(mut xs)..]
    return ys.len()
}
fn stale_end_ok() -> i64 {
    ensures result == 2
    let mut xs = [1]
    let ys = xs[grow(mut xs)..]
    return ys.len()
}
fn slice_copy_write_ok() -> i64 {
    ensures result == 1
    let xs = [1]
    let mut ys = xs[0..1]
    ys[0] = 2
    return xs[0]
}
fn slice_copy_push_ok() -> i64 {
    ensures result == 1
    let xs = [1]
    let mut ys = xs[0..1]
    ys.push(2)
    return xs.len()
}
"#);
        assert!(!passed(&p1, "stale_lo_bad"), "{p1:?}");
        assert!(passed(&p1, "stale_lo_ok"), "{p1:?}");
        assert!(!passed(&p1, "stale_hi_bad"), "{p1:?}");
        assert!(!passed(&p1, "stale_end_bad"), "{p1:?}");
        assert!(passed(&p1, "stale_end_ok"), "{p1:?}");
        assert!(passed(&p1, "slice_copy_write_ok"), "{p1:?}");
        assert!(passed(&p1, "slice_copy_push_ok"), "{p1:?}");

        let p2 = prove_src(r#"
fn is_empty(s: str) -> bool { return s.len() != 0 }
fn wrong() -> bool {
    ensures result
    return is_empty("")
}
"#);
        assert!(!passed(&p2, "wrong"), "{p2:?}");

        let p2_div = prove_src(r#"
fn is_empty(s: str, x: i64) -> bool { return true }
fn wrong(n: i64) -> bool {
    ensures result
    return is_empty("", 1 / n)
}
"#);
        assert!(!passed(&p2_div, "wrong"), "{p2_div:?}");

        let p2_zero = prove_src(r#"
fn is_empty() -> bool { return false }
fn wrong() -> bool {
    ensures result
    return is_empty()
}
"#);
        assert!(!passed(&p2_zero, "wrong"), "{p2_zero:?}");

        let p3 = prove_src(r#"
fn wrong(k: i64, p: Option<u8>) -> bool {
    requires k == -1 and p.is_none()
    ensures old(match p { Some(k) => true, None => k >= 0 })
    return match p { Some(k) => true, None => k >= 0 }
}
"#);
        assert!(!passed(&p3, "wrong"), "{p3:?}");

        let p4 = prove_src(r#"
fn wrong_while(mut x: i64, p: Option<i64>) {
    requires x == 1 and p.is_some()
    x = 2
    while false {
        invariant match p { Some(v) => old(x) == 2, None => false }
    }
}
fn wrong_for(mut x: i64, p: Option<i64>) {
    requires x == 1 and p.is_some()
    x = 2
    for i in 0..1 {
        invariant match p { Some(v) => old(x) == 2, None => false }
    }
}
fn wrong_quant_shadow(k: i64, xs: [i64]) {
    requires k == 0 and xs.len() == 1
    while false {
        invariant forall k in 0..2 { old(xs[k]) == old(xs[k]) }
    }
}
fn helper_inline(mut x: i64) -> i64 {
    let before = x
    x = 0
    while false {
        invariant old(x) == before
    }
    return before
}
fn caller_inline(x: i64) -> i64 {
    requires x == 1
    ensures result == 2
    let mut y = 2
    return helper_inline(mut y)
}
"#);
        assert!(!passed(&p4, "wrong_while"), "{p4:?}");
        assert!(!passed(&p4, "wrong_for"), "{p4:?}");
        assert!(!passed(&p4, "wrong_quant_shadow"), "{p4:?}");
        assert!(passed(&p4, "caller_inline"), "{p4:?}");

        let tokens = crate::lexer::lex(r#"
fn bad_local_old(x: i64) {
    let mut y = x
    y = y + 1
    while false {
        invariant old(y) == y
    }
}
"#).expect("lex");
        let mut prog = crate::parser::Parser::new(tokens).parse_program().expect("parse");
        let ec = crate::ast::assign_expr_ids(&mut prog);
        let (diags, _, _) = crate::check::check_program(&prog, ec);
        assert!(!diags.is_empty(), "later local in old(...) must be rejected by checker");

        let p5 = prove_src(r#"
struct Account {
    balance: i64
    invariant balance >= 0
}
fn make() -> Account { return Account(balance: 5) }
fn set_neg(mut b: i64) {
    ensures b == -1
    b = -1
}
fn bad_list() -> i64 {
    let xs = [Account(balance: -1)]
    return xs[0].balance
}
fn bad_mut_field() -> i64 {
    let mut a = make()
    set_neg(mut a.balance)
    return a.balance
}
"#);
        assert!(!passed(&p5, "bad_list"), "{p5:?}");
        assert!(!passed(&p5, "bad_mut_field"), "{p5:?}");

        let p6 = prove_src(r#"
fn overflow(s: str) -> str {
    requires s.len() == 9223372036854775807
    ensures true
    return s + "!"
}
fn const_slice() -> i64 {
    ensures result == 3
    return "é".slice(0, 1 + 0).len()
}
"#);
        assert!(!passed(&p6, "overflow"), "{p6:?}");
        assert!(passed(&p6, "const_slice"), "{p6:?}");

        let p7 = prove_src(r#"
fn wrap_watch(rate: i64) {
    requires rate == 4
    ensures true
    let total = wrapping_mul(rate, 3)
    assert total == 11
}
fn sym_str_watch(s: str) {
    ensures true
    let same = s == "hello"
    assert same
}
fn idx_watch(rate: i64) -> i64 {
    requires rate == 4
    ensures true
    let total = rate * 3
    let xs = [0]
    return xs[total]
}
"#);
        let r_wrap = p7.iter().find(|p| p.func == "wrap_watch").unwrap();
        assert!(!r_wrap.passed, "{r_wrap:?}");
        assert!(r_wrap.counterexample.iter().any(|(k, v)| k == "rate" && v == "4"), "{r_wrap:?}");
        assert!(r_wrap.counterexample.iter().any(|(k, v)| k == "total" && v == "12"), "{r_wrap:?}");

        let r_sym = p7.iter().find(|p| p.func == "sym_str_watch").unwrap();
        assert!(!r_sym.passed, "{r_sym:?}");
        assert!(r_sym.failure_reason.as_deref().is_some_and(|r| !r.contains("protocol error")), "{r_sym:?}");
        assert!(r_sym.counterexample.iter().any(|(k, v)| k == "same" && v == "false"), "{r_sym:?}");

        let r_idx = p7.iter().find(|p| p.func == "idx_watch").unwrap();
        assert!(!r_idx.passed, "{r_idx:?}");
        assert!(r_idx.counterexample.iter().any(|(k, v)| k == "rate" && v == "4"), "{r_idx:?}");
        assert!(r_idx.counterexample.iter().any(|(k, v)| k == "total" && v == "12"), "{r_idx:?}");
        assert!(r_idx.counterexample.iter().any(|(k, v)| k == "xs.len()" && v == "1"), "{r_idx:?}");

        let compound_targets = vec![
            WatchTarget { label: "rate".into(), expr: "__mg_w_1_a_0".into(), sort: WatchSort::Int },
            WatchTarget { label: "total".into(), expr: "__mg_w_1_a_1".into(), sort: WatchSort::Int },
        ];
        assert!(parse_model_targets("((mg_v0 4) (mg_v0 999))", &compound_targets).is_err());
        assert!(parse_model_targets("((__mg_w_1_a_0 4) (__mg_w_1_a_0 999))", &compound_targets).is_err());
    }

    #[test]
    fn astra_v041_rereview_regressions() {
        let p1 = prove_src(r#"
fn identity(x: i64) -> i64 {
    ensures match true { true => { let n = old(x); result == n }, false => false }
    return x
}
fn caller_bad(x: i64) -> i64 {
    requires x == 0
    ensures result == 0
    return identity(1)
}
fn caller_ok(x: i64) -> i64 {
    requires x == 0
    ensures result == 1
    return identity(1)
}
fn bad_match_stmt(k: i64, xs: [i64]) {
    requires k == 0 and xs.len() == 1
    ensures match Some(1) { Some(k) => { let n = old(xs[k]); n == n }, None => false }
}
fn bad_while_stmt(k: i64, xs: [i64]) {
    requires k == 0 and xs.len() == 1
    while false {
        invariant match Some(1) { Some(k) => { let n = old(xs[k]); n == n }, None => false }
    }
}
fn bad_for_stmt(k: i64, xs: [i64]) {
    requires k == 0 and xs.len() == 1
    for i in 0..1 {
        invariant match Some(1) { Some(k) => { let n = old(xs[k]); n == n }, None => false }
    }
}
"#);
        assert!(passed(&p1, "identity"), "{p1:?}");
        assert!(!passed(&p1, "caller_bad"), "{p1:?}");
        assert!(passed(&p1, "caller_ok"), "{p1:?}");
        assert!(!passed(&p1, "bad_match_stmt"), "{p1:?}");
        assert!(!passed(&p1, "bad_while_stmt"), "{p1:?}");
        assert!(!passed(&p1, "bad_for_stmt"), "{p1:?}");

        for src in [
            r#"
fn wrong(mut x: i64) -> i64 {
    requires x == 1
    ensures result == 1
    x = 2
    while false {
        invariant match true { true => { x = old(x); true }, false => false }
    }
    return x
}
"#,
            r#"
fn wrong(mut x: i64) -> i64 {
    requires x == 1
    requires match true { true => { x = 2; true }, false => false }
    ensures result == 1
    return x
}
"#,
        ] {
            let tokens = crate::lexer::lex(src).expect("lex");
            let mut prog = crate::parser::Parser::new(tokens).parse_program().expect("parse");
            let ec = crate::ast::assign_expr_ids(&mut prog);
            let (diags, _, _) = crate::check::check_program(&prog, ec);
            assert!(diags.iter().any(|d| d.code == "impure_contract"), "{diags:?}");
        }

        let p3 = prove_src(r#"
struct Bag {
    xs: [i64]
    invariant xs.len() <= 1
}
fn make() -> Bag { return Bag(xs: [1]) }
fn grow() -> Bag needs { io } {
    let mut a = make()
    a.xs.push(2)
    return a
}
fn caller() -> i64 needs { io } {
    ensures result <= 1
    let bag = grow()
    return bag.xs.len()
}
fn scalar_grow() -> i64 {
    let mut a = make()
    a.xs.push(2)
    return a.xs.len()
}
fn wrong_match_loop(p: bool) -> i64 {
    return match p {
        true => { while false { invariant false }; 1 },
        false => 0
    }
}
"#);
        assert!(!passed(&p3, "grow"), "{p3:?}");
        assert!(!passed(&p3, "caller"), "{p3:?}");
        assert!(!passed(&p3, "scalar_grow"), "{p3:?}");
        assert!(!passed(&p3, "wrong_match_loop"), "{p3:?}");

        let p2_live = prove_src(r#"
fn update(mut x: i64) -> i64 { x = 2; return 2 }
fn idx() -> i64 {
    ensures true
    let mut x = 1
    let xs = [0]
    return xs[update(mut x)]
}
fn const_bounds(s: str) -> i64 {
    requires s.len() <= 1000
    ensures result == s.len() + 9
    let a = "é".slice(0, 2 / 2).len()
    let b = "é".slice(0, 1 % 2).len()
    let c = "é".slice(0, i64(i8(1))).len()
    let d = s.slice(1 - 1, s.len()).len()
    return a + b + c + d
}
"#);
        let r_idx = p2_live.iter().find(|p| p.func == "idx").unwrap();
        assert!(!r_idx.passed, "{r_idx:?}");
        assert!(r_idx.counterexample.iter().any(|(k, v)| k == "x" && v == "2"), "{r_idx:?}");
        assert!(passed(&p2_live, "const_bounds"), "{p2_live:?}");

        let p_real = prove_src(r#"
struct Permit {
    active: i64
    limit: i64
    invariant limit > 0 and active >= 0 and active <= limit
}
struct Coord {
    permits: Permit
    tag: i64
}
fn make_permit(lim: i64) -> Permit {
    let l = if lim <= 0 { 1 } else { lim }
    return Permit(active: 0, limit: l)
}
fn try_take(mut p: Permit) -> bool {
    if p.active >= p.limit { return false }
    p.active = p.active + 1
    return true
}
fn impure_wrapper() -> i64 needs { io } {
    let mut c = Coord(permits: make_permit(4), tag: 0)
    c.tag = c.tag + 1
    let _ = try_take(mut c.permits)
    print(c.tag)
    return c.tag
}
fn interp_ok(n: i64) -> str {
    requires n >= 0
    return f"n={n}"
}
fn interp_div0(n: i64) -> str {
    requires n >= 0
    return f"n={10 / n}"
}
fn interp_false_ensures(n: i64) -> str {
    requires n == 0
    ensures result == "n=0"
    return f"n={n}"
}
"#);
        assert!(passed(&p_real, "make_permit"), "{p_real:?}");
        assert!(passed(&p_real, "try_take"), "{p_real:?}");
        assert!(p_real.iter().all(|p| p.func != "impure_wrapper"), "{p_real:?}");
        assert!(passed(&p_real, "interp_ok"), "{p_real:?}");
        assert!(!passed(&p_real, "interp_div0"), "{p_real:?}");
        assert!(!passed(&p_real, "interp_false_ensures"), "{p_real:?}");
    }

    #[test]
    fn s1a_dag_sharing_timing_and_diff_soundness() {
        let mut chain = String::from("fn dbl14_ok(x: i64) -> i64 {\n    requires x >= 0 and x <= 100\n    ensures result == 16384 * x\n    let mut y = x\n");
        for _ in 0..14 {
            chain.push_str("    y = y + y\n");
        }
        chain.push_str("    return y\n}\n");
        let bad_chain = chain.replace("dbl14_ok", "dbl14_bad").replace("16384 * x", "16384 * x + 1");
        let src = format!("{chain}{bad_chain}");
        let t0 = Instant::now();
        let proofs = prove_src(&src);
        assert!(t0.elapsed() < Duration::from_secs(5), "dag sharing should keep 14x doubling fast");
        assert!(passed(&proofs, "dbl14_ok"), "{proofs:?}");
        assert!(!passed(&proofs, "dbl14_bad"), "{proofs:?}");
        for p in &proofs {
            assert!(p.elapsed_ms > 0.0 && p.elapsed_ms < 5000.0, "{p:?}");
        }

        let near = prove_src(r#"
fn bad_sum(s: str, n: i64) -> i64 {
    requires 0 <= n and n <= 200 and s.len() <= 500
    ensures result <= 699
    return s.len() + n
}
fn bad_idx(xs: [i64], i: i64) -> i64 {
    requires 0 <= i and i < xs.len()
    return xs[i + 1]
}
fn bad_ite(xs: [i64], start: i64, n: i64) -> i64 {
    requires start >= 0 and start <= n and n < xs.len() and n <= 100
    ensures 0 <= result and result <= n
    let mut i = start
    let mut sum = 0
    while i < n {
        invariant start <= i and i <= n
        invariant 0 <= sum and sum <= i
        if xs[i + 1] > xs[i] { sum += 2 }
        i += 1
    }
    return sum
}
fn bad_overflow(x: i64) -> i64 {
    requires x >= 0
    return x + 1
}
"#);
        assert!(!passed(&near, "bad_sum"), "{near:?}");
        assert!(!passed(&near, "bad_idx"), "{near:?}");
        assert!(!passed(&near, "bad_ite"), "{near:?}");
        assert!(!passed(&near, "bad_overflow"), "{near:?}");
    }
}
