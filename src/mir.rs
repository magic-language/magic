use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::check::TypeInfo;

pub const DISPLAY_DEPTH_LIMIT: usize = 128;

#[derive(Debug, Clone)]
pub enum MirJsonDefault {
    Int(i128),
    Float(f64),
    Bool(bool),
    Str(String),
    Enum(usize, usize),
    List(Vec<MirJsonDefault>),
    Map(Vec<(String, MirJsonDefault)>),
    None,
    Some(Box<MirJsonDefault>),
}

#[derive(Debug, Clone)]
pub struct MirFieldJson {
    pub wire_name: String,
    pub default: Option<MirJsonDefault>,
}

#[derive(Debug, Clone)]
pub struct MirStruct {
    pub name: String,
    #[allow(dead_code)]
    pub linear: bool,
    pub value: bool,
    pub fields: Vec<(String, Type)>,
    pub field_json: Vec<MirFieldJson>,
    pub json_inv_fn: Option<String>,
}

mod codegen;
mod payloads;
mod text;
pub use codegen::{Codegen, Target};

#[derive(Debug, Clone)]
pub struct MirEnum {
    pub name: String,
    pub variants: Vec<(String, Vec<Type>)>,
    pub json_case: EnumJsonCase,
}

impl MirEnum {
    pub fn has_payload(&self) -> bool {
        self.variants.iter().any(|(_, fields)| !fields.is_empty())
    }

    pub fn json_variant_name(&self, idx: usize) -> String {
        self.json_case.format_variant(&self.variants[idx].0)
    }
}

#[derive(Debug, Clone)]
pub struct MirParam {
    pub access: ParamAccess,
    pub local: usize,
    #[allow(dead_code)]
    pub name: String,
    pub is_mut: bool,
    pub ty: Type,
}

#[derive(Debug, Clone)]
pub struct MirLocal {
    #[allow(dead_code)]
    pub id: usize,
    #[allow(dead_code)]
    pub name: String,
    pub ty: Type,
    #[allow(dead_code)]
    pub is_param: bool,
    pub is_mut_param: bool,
}

#[derive(Debug, Clone)]
pub struct MirFunc {
    pub source_file: Option<String>,
    pub line: usize,
    pub name: String,
    pub is_priv: bool,
    pub extern_c: Option<String>,
    pub params: Vec<MirParam>,
    pub ret: Type,
    pub locals: Vec<MirLocal>,
    pub growing_elements: Vec<Type>,
    pub body: Vec<MirStmt>,
    pub needs: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct MirTest {
    pub line: usize,
    pub name: String,
    pub fake_clock_ms: Option<i64>,
    pub locals: Vec<MirLocal>,
    #[cfg(test)]
    pub growing_elements: Vec<Type>,
    pub body: Vec<MirStmt>,
}

#[derive(Debug, Clone)]
pub struct MirFuzzParam {
    #[allow(dead_code)]
    pub local: usize,
    pub name: String,
    pub ty: Type,
    pub range: Option<(i64, i64)>,
}

#[derive(Debug, Clone)]
pub struct MirFuzz {
    pub line: usize,
    pub name: String,
    pub params: Vec<MirFuzzParam>,
    pub locals: Vec<MirLocal>,
    pub body: Vec<MirStmt>,
}

#[derive(Debug, Clone)]
pub struct MirProgram {
    pub uses_systems: bool,
    pub structs: Vec<MirStruct>,
    pub enums: Vec<MirEnum>,
    pub funcs: Vec<MirFunc>,
    pub tests: Vec<MirTest>,
    pub fuzzes: Vec<MirFuzz>,
}

impl MirProgram {
    pub fn growing_elements(&self) -> Vec<Type> {
        let mut elements = Vec::new();
        for ty in self.funcs.iter().flat_map(|f| &f.growing_elements) {
            if !elements.contains(ty) {
                elements.push(ty.clone());
            }
        }
        elements
    }
}

#[derive(Debug, Clone)]
pub enum MirPlace {
    Local(usize),
    Field(Box<MirPlace>, usize, String),
    Index(Box<MirPlace>, Box<MirExpr>, Type, Check),
}

#[derive(Debug, Clone)]
pub struct MirCallArg {
    pub expr: MirExpr,
    pub mut_place: Option<MirPlace>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WrapperKind {
    Ok,
    Err,
    Some,
    None,
}

#[derive(Debug, Clone)]
pub enum MirPattern {
    Wildcard,
    Int(i128),
    Bool(bool),
    EnumVariant { enum_idx: usize, variant_idx: usize, binds: Vec<usize> },
    Ok(Option<usize>),
    Err(Option<usize>),
    Some(Option<usize>),
    None,
}

#[derive(Debug, Clone)]
pub struct MirMatchArm {
    pub pattern: MirPattern,
    pub body: Vec<MirStmt>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    Runtime,
    NonZero,
    Proven,
    FoldedRemainder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(dead_code)]
pub enum ProofOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    SliceGet,
    SliceSet,
    IndexPlace,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(dead_code)]
pub struct ProofSite {
    pub func: String,
    pub expr_id: usize,
    pub stmt_line: usize,
    pub op: ProofOp,
    pub occurrence: u32,
    pub width_bits: u8,
    pub signed: bool,
}

#[allow(dead_code)]
impl ProofSite {
    pub fn new(
        func: String,
        expr_id: usize,
        stmt_line: usize,
        op: ProofOp,
        occurrence: u32,
        width_bits: u8,
        signed: bool,
    ) -> ProofSite {
        ProofSite { func, expr_id, stmt_line, op, occurrence, width_bits, signed }
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ProofFacts {
    pub sites: HashSet<ProofSite>,
}

#[allow(dead_code)]
impl ProofFacts {
    pub fn empty() -> ProofFacts {
        ProofFacts { sites: HashSet::new() }
    }

    pub fn insert(&mut self, site: ProofSite) {
        self.sites.insert(site);
    }

    pub fn contains(&self, site: &ProofSite) -> bool {
        self.sites.contains(site)
    }

    pub fn is_empty(&self) -> bool {
        self.sites.is_empty()
    }
}

#[allow(dead_code)]
pub fn int_type_width_signed(ty: &Type) -> Option<(u8, bool)> {
    let bits = ty.int_bit_width()?;
    Some((bits as u8, ty.is_signed_int()))
}

#[derive(Debug, Clone)]
pub enum MirStmt {
    Assign { dst: usize, is_decl: bool, expr: MirExpr },
    PlaceSet { place: MirPlace, val: MirExpr },
    SliceSet { slice: MirExpr, idx: MirExpr, val: MirExpr, check: Check },
    If { cond: MirExpr, then_body: Vec<MirStmt>, else_body: Vec<MirStmt> },
    While { cond: MirExpr, step: Vec<MirStmt>, body: Vec<MirStmt> },
    Break { unwind_arenas: usize, unwind_scopes: usize, unwind_locks: Vec<usize> },
    Continue { unwind_arenas: usize, unwind_scopes: usize, unwind_locks: Vec<usize> },
    Match { scrutinee: MirExpr, arms: Vec<MirMatchArm> },
    ArenaScope { body: Vec<MirStmt> },
    TaskScope { body: Vec<MirStmt> },
    LockScope { mutex: MirExpr, binding: usize, is_mut: bool, body: Vec<MirStmt> },
    Spawn { func: String, args: Vec<MirExpr> },
    Assert { cond: MirExpr, line: usize, text: String },
    Return { val: Option<MirExpr>, unwind_arenas: usize, unwind_scopes: usize, unwind_locks: Vec<usize> },
    Expr(MirExpr),
}

#[derive(Debug, Clone)]
pub struct MirExpr {
    pub kind: MirExprKind,
    pub ty: Type,
    pub line: usize,
}

impl MirExpr {
    pub fn is_void_call(&self) -> bool {
        self.ty == Type::Void && matches!(self.kind, MirExprKind::Call { .. } | MirExprKind::Intrinsic { .. })
    }
}

#[derive(Debug, Clone)]
pub enum MirExprKind {
    ConstInt(i128),
    ConstFloat(f64),
    ConstBool(bool),
    ConstStr(String),
    Zero,
    Local(usize),
    BinOp { op: BinOp, lhs: Box<MirExpr>, rhs: Box<MirExpr>, check: Check },
    UnaryOp { op: UnOp, expr: Box<MirExpr> },
    Cast { expr: Box<MirExpr>, to: Type },
    Call { func: String, args: Vec<MirCallArg> },
    Intrinsic { name: String, args: Vec<MirExpr> },
    SliceAlloc { len: Box<MirExpr>, init: Box<MirExpr>, elem_ty: Type },
    SliceLen { slice: Box<MirExpr> },
    SliceGet { slice: Box<MirExpr>, idx: Box<MirExpr>, check: Check },
    PoolNew { cap: Box<MirExpr>, elem_ty: Type },
    PoolInsert { pool: Box<MirExpr>, val: Box<MirExpr> },
    PoolGet { pool: Box<MirExpr>, id: Box<MirExpr> },
    PoolSet { pool: Box<MirExpr>, id: Box<MirExpr>, val: Box<MirExpr> },
    PoolRemove { pool: Box<MirExpr>, id: Box<MirExpr> },
    PoolLen { pool: Box<MirExpr> },
    PoolCap { pool: Box<MirExpr> },
    IdIndex { id: Box<MirExpr> },
    IdGen { id: Box<MirExpr> },
    FieldGet { base: Box<MirExpr>, field_idx: usize, field_name: String },
    Construct { struct_name: String, fields: Vec<MirExpr> },
    ConstructEnum { enum_idx: usize, variant_idx: usize, fields: Vec<MirExpr> },
    ConstructWrapper { kind: WrapperKind, payload: Option<Box<MirExpr>> },
    ListLit(Vec<MirExpr>),
    MapLit(Vec<(MirExpr, MirExpr)>),
    Interp(Vec<MirExpr>),
    FnRef(String),
    Lambda {
        captures: Vec<(usize, Type)>,
        locals: Vec<MirLocal>,
        pre: Vec<MirStmt>,
        body: Box<MirExpr>,
    },
    Try { expr: Box<MirExpr>, check: Check, unwind_arenas: usize, unwind_scopes: usize, unwind_locks: Vec<usize> },
    DeepClone(Box<MirExpr>),
    If { cond: Box<MirExpr>, then_expr: Box<MirExpr>, else_expr: Box<MirExpr> },
}

pub(crate) fn ends_block(body: &[MirStmt]) -> bool {
    match body.last() {
        Some(MirStmt::Return { .. } | MirStmt::Break { .. } | MirStmt::Continue { .. }) => true,
        Some(MirStmt::If { then_body, else_body, .. }) => ends_block(then_body) && ends_block(else_body),
        Some(MirStmt::Match { arms, .. }) => !arms.is_empty() && arms.iter().all(|arm| ends_block(&arm.body)),
        Some(MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } | MirStmt::LockScope { body, .. }) => ends_block(body),
        _ => false,
    }
}

fn lower_tuple_type(
    ty: &Type,
    tuple_structs: &mut HashMap<String, MirStruct>,
    tuple_order: &mut Vec<String>,
) -> Type {
    match ty {
        Type::Tuple(elems) => {
            let lowered: Vec<Type> = elems
                .iter()
                .map(|t| lower_tuple_type(t, tuple_structs, tuple_order))
                .collect();
            let name = format!("__magic$tup${}", crate::mono::mangle_type(&Type::Tuple(lowered.clone())));
            if !tuple_structs.contains_key(&name) {
                let fields: Vec<(String, Type)> = lowered
                    .into_iter()
                    .enumerate()
                    .map(|(i, t)| (i.to_string(), t))
                    .collect();
                let field_json = fields
                    .iter()
                    .map(|(fname, _)| MirFieldJson { wire_name: fname.clone(), default: None })
                    .collect();
                tuple_structs.insert(name.clone(), MirStruct { name: name.clone(), linear: false, value: false, fields, field_json, json_inv_fn: None });
                tuple_order.push(name.clone());
            }
            Type::Struct(name)
        }
        Type::List(a) => Type::List(Box::new(lower_tuple_type(a, tuple_structs, tuple_order))),
        Type::Array(a, n) => Type::Array(Box::new(lower_tuple_type(a, tuple_structs, tuple_order)), *n),
        Type::Map(k, v) => Type::Map(
            Box::new(lower_tuple_type(k, tuple_structs, tuple_order)),
            Box::new(lower_tuple_type(v, tuple_structs, tuple_order)),
        ),
        Type::Set(a) => Type::Set(Box::new(lower_tuple_type(a, tuple_structs, tuple_order))),
        Type::Chan(a) => Type::Chan(Box::new(lower_tuple_type(a, tuple_structs, tuple_order))),
        Type::Mutex(a) => Type::Mutex(Box::new(lower_tuple_type(a, tuple_structs, tuple_order))),
        Type::Result(o, e) => Type::Result(
            Box::new(lower_tuple_type(o, tuple_structs, tuple_order)),
            Box::new(lower_tuple_type(e, tuple_structs, tuple_order)),
        ),
        Type::Option(a) => Type::Option(Box::new(lower_tuple_type(a, tuple_structs, tuple_order))),
        Type::Pool(a) => Type::Pool(Box::new(lower_tuple_type(a, tuple_structs, tuple_order))),
        Type::Id(a) => Type::Id(Box::new(lower_tuple_type(a, tuple_structs, tuple_order))),
        Type::Table(a) => Type::Table(Box::new(lower_tuple_type(a, tuple_structs, tuple_order))),
        Type::Idx(a) => Type::Idx(Box::new(lower_tuple_type(a, tuple_structs, tuple_order))),
        _ => ty.clone(),
    }
}

struct LowerCtx<'a> {
    structs: &'a HashMap<&'a str, &'a StructDef>,
    enums: &'a HashMap<&'a str, &'a EnumDef>,
    enum_index: &'a HashMap<&'a str, usize>,
    funcs: &'a HashMap<String, &'a FuncDef>,
    type_info: &'a TypeInfo,
    tuple_structs: &'a mut HashMap<String, MirStruct>,
    tuple_order: &'a mut Vec<String>,
    inv_helpers: &'a mut Vec<MirFunc>,
    inv_helper_names: &'a mut HashMap<String, String>,
    locals: Vec<MirLocal>,
    growing_elements: Vec<Type>,
    env: HashMap<String, usize>,
    ret_ty: Type,
    in_test: bool,
    arena_depth: usize,
    scope_depth: usize,
    lock_stack: Vec<usize>,
    lock_outer_locals: Vec<std::collections::HashSet<usize>>,
    loop_depths: Vec<(usize, usize, usize)>,
    defer_stack: Vec<Vec<(Vec<Stmt>, HashMap<String, usize>)>>,
    loop_defer_depths: Vec<usize>,
    active_invariants: Vec<String>,
    pending_pre: Vec<MirStmt>,
    facts: &'a ProofFacts,
    current_func: String,
    site_occurrence: HashMap<(usize, usize, ProofOp), u32>,
}

impl<'a> LowerCtx<'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        structs: &'a HashMap<&'a str, &'a StructDef>,
        enums: &'a HashMap<&'a str, &'a EnumDef>,
        enum_index: &'a HashMap<&'a str, usize>,
        funcs: &'a HashMap<String, &'a FuncDef>,
        type_info: &'a TypeInfo,
        tuple_structs: &'a mut HashMap<String, MirStruct>,
        tuple_order: &'a mut Vec<String>,
        inv_helpers: &'a mut Vec<MirFunc>,
        inv_helper_names: &'a mut HashMap<String, String>,
        ret_ty: Type,
        in_test: bool,
        facts: &'a ProofFacts,
        current_func: String,
    ) -> Self {
        let ret_ty = lower_tuple_type(&ret_ty, tuple_structs, tuple_order);
        Self {
            structs,
            enums,
            enum_index,
            funcs,
            type_info,
            tuple_structs,
            tuple_order,
            inv_helpers,
            inv_helper_names,
            locals: Vec::new(),
            growing_elements: Vec::new(),
            env: HashMap::new(),
            ret_ty,
            in_test,
            arena_depth: 0,
            scope_depth: 0,
            lock_stack: Vec::new(),
            lock_outer_locals: Vec::new(),
            loop_depths: Vec::new(),
            defer_stack: Vec::new(),
            loop_defer_depths: Vec::new(),
            active_invariants: Vec::new(),
            pending_pre: Vec::new(),
            facts,
            current_func,
            site_occurrence: HashMap::new(),
        }
    }

    fn site_check(&mut self, expr_id: usize, stmt_line: usize, op: ProofOp, ws: Option<(u8, bool)>) -> Check {
        if self.facts.is_empty() {
            return Check::Runtime;
        }
        let Some((width_bits, signed)) = ws else {
            return Check::Runtime;
        };
        let counter = self.site_occurrence.entry((expr_id, stmt_line, op)).or_insert(0);
        let occurrence = *counter;
        *counter += 1;
        let site = ProofSite::new(self.current_func.clone(), expr_id, stmt_line, op, occurrence, width_bits, signed);
        if self.facts.contains(&site) {
            Check::Proven
        } else {
            Check::Runtime
        }
    }

    fn proof_op(op: BinOp) -> Option<ProofOp> {
        match op {
            BinOp::Add => Some(ProofOp::Add),
            BinOp::Sub => Some(ProofOp::Sub),
            BinOp::Mul => Some(ProofOp::Mul),
            BinOp::Div => Some(ProofOp::Div),
            BinOp::Mod => Some(ProofOp::Mod),
            _ => None,
        }
    }

    fn binop_check(&mut self, expr_id: usize, stmt_line: usize, op: BinOp, ty: &Type) -> Check {
        match Self::proof_op(op) {
            Some(proof_op) => self.site_check(expr_id, stmt_line, proof_op, int_type_width_signed(ty)),
            None => Check::Runtime,
        }
    }

    fn lower_ty(&mut self, ty: &Type) -> Type {
        lower_tuple_type(ty, self.tuple_structs, self.tuple_order)
    }

    fn ty_has_mut_collection_inner(&self, ty: &Type, visited: &mut std::collections::HashSet<String>) -> bool {
        match ty {
            Type::List(_) | Type::Map(_, _) | Type::Set(_) | Type::Pool(_) | Type::Table(_) | Type::StrBuf => true,
            Type::Mutex(_) | Type::Chan(_) => false,
            Type::Option(inner) => self.ty_has_mut_collection_inner(inner, visited),
            Type::Result(ok, err) => {
                self.ty_has_mut_collection_inner(ok, visited)
                    || self.ty_has_mut_collection_inner(err, visited)
            }
            Type::Tuple(elems) => elems.iter().any(|t| self.ty_has_mut_collection_inner(t, visited)),
            Type::Struct(sname) => {
                let key = format!("S:{sname}");
                if !visited.insert(key.clone()) {
                    return false;
                }
                let res = if let Some(sd) = self.structs.get(sname.as_str()) {
                    sd.fields
                        .iter()
                        .any(|f| self.ty_has_mut_collection_inner(&f.ty, visited))
                } else if let Some(ms) = self.tuple_structs.get(sname.as_str()) {
                    ms.fields
                        .iter()
                        .any(|(_, ft)| self.ty_has_mut_collection_inner(ft, visited))
                } else {
                    false
                };
                visited.remove(&key);
                res
            }
            Type::Enum(ename) => {
                let key = format!("E:{ename}");
                if !visited.insert(key.clone()) {
                    return false;
                }
                let res = self.enums.get(ename.as_str()).is_some_and(|ed| {
                    ed.variants
                        .iter()
                        .any(|v| v.fields.iter().any(|f| self.ty_has_mut_collection_inner(f, visited)))
                });
                visited.remove(&key);
                res
            }
            _ => false,
        }
    }

    fn ty_has_mut_collection(&self, ty: &Type) -> bool {
        let mut visited = std::collections::HashSet::new();
        self.ty_has_mut_collection_inner(ty, &mut visited)
    }

    fn maybe_deep_clone(&self, expr: MirExpr) -> MirExpr {
        if self.ty_has_mut_collection(&expr.ty) {
            let line = expr.line;
            let ty = expr.ty.clone();
            MirExpr { line, kind: MirExprKind::DeepClone(Box::new(expr)), ty }
        } else {
            expr
        }
    }

    fn is_outer_local(&self, id: usize) -> bool {
        self.lock_outer_locals.iter().any(|s| s.contains(&id))
    }

    fn root_local_of_place(p: &MirPlace) -> usize {
        match p {
            MirPlace::Local(id) => *id,
            MirPlace::Field(b, ..) | MirPlace::Index(b, ..) => Self::root_local_of_place(b),
        }
    }

    fn root_local_of_expr(e: &MirExpr) -> Option<usize> {
        match &e.kind {
            MirExprKind::Local(id) => Some(*id),
            MirExprKind::FieldGet { base, .. } | MirExprKind::SliceGet { slice: base, .. } => {
                Self::root_local_of_expr(base)
            }
            _ => None,
        }
    }

    fn expr_uses_outer_local(&self, e: &MirExpr) -> bool {
        match &e.kind {
            MirExprKind::Local(id) => self.is_outer_local(*id),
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
            | MirExprKind::DeepClone(expr) => self.expr_uses_outer_local(expr),
            MirExprKind::ConstructWrapper { payload: Some(expr), .. } => self.expr_uses_outer_local(expr),
            MirExprKind::BinOp { lhs, rhs, .. }
            | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
            | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
            | MirExprKind::PoolInsert { pool: lhs, val: rhs }
            | MirExprKind::PoolGet { pool: lhs, id: rhs }
            | MirExprKind::PoolRemove { pool: lhs, id: rhs } => {
                self.expr_uses_outer_local(lhs) || self.expr_uses_outer_local(rhs)
            }
            MirExprKind::PoolSet { pool, id, val } => {
                self.expr_uses_outer_local(pool)
                    || self.expr_uses_outer_local(id)
                    || self.expr_uses_outer_local(val)
            }
            MirExprKind::If { cond, then_expr, else_expr } => {
                self.expr_uses_outer_local(cond)
                    || self.expr_uses_outer_local(then_expr)
                    || self.expr_uses_outer_local(else_expr)
            }
            MirExprKind::Construct { fields, .. }
            | MirExprKind::ConstructEnum { fields, .. }
            | MirExprKind::ListLit(fields)
            | MirExprKind::Interp(fields)
            | MirExprKind::Intrinsic { args: fields, .. } => {
                fields.iter().any(|f| self.expr_uses_outer_local(f))
            }
            MirExprKind::Call { args, .. } => args.iter().any(|a| self.expr_uses_outer_local(&a.expr)),
            MirExprKind::MapLit(entries) => {
                entries.iter().any(|(k, v)| self.expr_uses_outer_local(k) || self.expr_uses_outer_local(v))
            }
            MirExprKind::Lambda { captures, .. } => captures.iter().any(|(id, _)| self.is_outer_local(*id)),
            _ => false,
        }
    }

    fn active_unwind_locks(&self) -> Vec<usize> {
        self.lock_stack.iter().rev().copied().collect()
    }

    fn loop_unwind_locks(&self, base: usize) -> Vec<usize> {
        self.lock_stack[base..].iter().rev().copied().collect()
    }

    fn has_active_defers(&self) -> bool {
        self.defer_stack.iter().any(|f| !f.is_empty())
    }

    fn is_pure_val(&self, e: &MirExpr) -> bool {
        match &e.kind {
            MirExprKind::ConstInt(_)
            | MirExprKind::ConstFloat(_)
            | MirExprKind::ConstBool(_)
            | MirExprKind::ConstStr(_)
            | MirExprKind::Zero
            | MirExprKind::FnRef(_) => true,
            MirExprKind::UnaryOp { expr, .. } => self.is_pure_val(expr),
            MirExprKind::Cast { expr, .. } => self.is_pure_val(expr),
            MirExprKind::DeepClone(inner) => self.is_pure_val(inner),
            MirExprKind::BinOp { op, lhs, rhs, .. } => {
                !matches!(op, BinOp::And | BinOp::Or | BinOp::Implies)
                    && self.is_pure_val(lhs)
                    && self.is_pure_val(rhs)
            }
            MirExprKind::Construct { fields, .. } | MirExprKind::ConstructEnum { fields, .. } => {
                fields.iter().all(|f| self.is_pure_val(f))
            }
            MirExprKind::ConstructWrapper { payload, .. } => {
                payload.as_deref().is_none_or(|p| self.is_pure_val(p))
            }
            MirExprKind::ListLit(items) | MirExprKind::Interp(items) => items.iter().all(|f| self.is_pure_val(f)),
            MirExprKind::MapLit(entries) => entries
                .iter()
                .all(|(k, v)| self.is_pure_val(k) && self.is_pure_val(v)),
            _ => false,
        }
    }

    fn spill_val(&mut self, m: MirExpr) -> MirExpr {
        if self.is_pure_val(&m) {
            return m;
        }
        self.materialize_val(m)
    }

    fn materialize_val(&mut self, m: MirExpr) -> MirExpr {
        let t = self.alloc_temp(m.ty.clone());
        let ty = m.ty.clone();
        let line = m.line;
        self.pending_pre.push(MirStmt::Assign { dst: t, is_decl: true, expr: m });
        MirExpr { line, kind: MirExprKind::Local(t), ty }
    }

    fn guard_head(&mut self, head: MirExpr, mark: usize) -> MirExpr {
        if self.pending_pre.len() > mark {
            let tail: Vec<MirStmt> = self.pending_pre.split_off(mark);
            let head = self.spill_val(head);
            self.pending_pre.extend(tail);
            head
        } else {
            head
        }
    }

    fn guard_head_for(&mut self, head: MirExpr, mark: usize, rhs: &MirExpr) -> MirExpr {
        if self.pending_pre.len() > mark || crate::mir_opt::may_mutate_local(rhs) {
            let tail: Vec<MirStmt> = self.pending_pre.split_off(mark);
            let head = self.spill_val(head);
            self.pending_pre.extend(tail);
            head
        } else {
            head
        }
    }

    fn seq_after(&mut self, head: MirExpr, args: &[&Expr]) -> (MirExpr, Vec<MirExpr>) {
        let head = if crate::mir_opt::may_mutate_local(&head) {
            self.spill_val(head)
        } else {
            head
        };
        let mark = self.pending_pre.len();
        let vals = self.load_seq(args);
        let head = self.guard_head(head, mark);
        (head, vals)
    }

    fn freeze_place_seq_bases(&mut self, place: &mut MirPlace) {
        match place {
            MirPlace::Local(_) => {}
            MirPlace::Field(base, _, _) => self.freeze_place_seq_bases(base),
            MirPlace::Index(base, _, _, _) => {
                self.freeze_place_seq_bases(base);
                let base_expr = self.place_to_expr(base);
                if matches!(base_expr.ty, Type::List(_) | Type::Table(_)) {
                    let spilled = self.spill_val(base_expr);
                    if let MirExprKind::Local(id) = spilled.kind {
                        **base = MirPlace::Local(id);
                    }
                }
            }
        }
    }

    fn spill_prev_call_args(&mut self, args: &mut [MirCallArg]) {
        for a in args.iter_mut() {
            if let Some(place) = &mut a.mut_place {
                let line = a.expr.line;
                self.freeze_place_seq_bases(place);
                let mut expr = self.place_to_expr(place);
                expr.line = line;
                a.expr = expr;
                continue;
            }
            let cur = std::mem::replace(
                &mut a.expr,
                MirExpr { line: 0, kind: MirExprKind::Zero, ty: Type::Void },
            );
            a.expr = self.spill_val(cur);
        }
    }

    fn lower_call_arg(&mut self, expr: &Expr, is_mut: bool, prev_args: &mut [MirCallArg]) -> MirCallArg {
        let mark = self.pending_pre.len();
        let mut_place = if is_mut { self.lower_place_with_indices(expr, true) } else { None };
        let value = if let Some(place) = &mut_place {
            let mut value = self.place_to_expr(place);
            value.line = expr.line;
            value
        } else {
            self.lower_expr(expr)
        };
        let has_mut = crate::mir_opt::may_mutate_local(&value);
        if self.pending_pre.len() > mark || has_mut {
            let tail = self.pending_pre.split_off(mark);
            self.spill_prev_call_args(prev_args);
            self.pending_pre.extend(tail);
        }
        let value = if mut_place.is_none() && has_mut {
            self.spill_val(value)
        } else {
            value
        };
        MirCallArg { expr: value, mut_place }
    }

    fn load_seq<'e>(&mut self, exprs: &[&'e Expr]) -> Vec<MirExpr> {
        let mut vals: Vec<MirExpr> = Vec::with_capacity(exprs.len());
        for e in exprs {
            let mark = self.pending_pre.len();
            let m = self.lower_expr(e);
            let has_mut = crate::mir_opt::may_mutate_local(&m);
            if self.pending_pre.len() > mark || has_mut {
                let tail: Vec<MirStmt> = self.pending_pre.split_off(mark);
                let mut spilled = Vec::with_capacity(vals.len());
                for prev in vals {
                    spilled.push(self.spill_val(prev));
                }
                vals = spilled;
                self.pending_pre.extend(tail);
            }
            let m = if has_mut { self.spill_val(m) } else { m };
            vals.push(m);
        }
        vals
    }

    fn flush_pre(&mut self, out: &mut Vec<MirStmt>) {
        if !self.pending_pre.is_empty() {
            out.append(&mut self.pending_pre);
        }
    }

    fn emit_defers_from(&mut self, start_depth: usize, out: &mut Vec<MirStmt>) {
        let mut to_run: Vec<(Vec<Stmt>, HashMap<String, usize>)> = Vec::new();
        for frame in self.defer_stack[start_depth..].iter().rev() {
            for entry in frame.iter().rev() {
                to_run.push(entry.clone());
            }
        }
        if to_run.is_empty() {
            return;
        }
        let saved_env = self.env.clone();
        let saved_pre = std::mem::take(&mut self.pending_pre);
        let saved_defers = std::mem::take(&mut self.defer_stack);
        let saved_loop_depths = std::mem::take(&mut self.loop_defer_depths);
        for (stmts, snap_env) in to_run {
            self.env = snap_env;
            let lowered = self.lower_stmts(&stmts);
            out.extend(lowered);
        }
        self.env = saved_env;
        self.pending_pre = saved_pre;
        self.defer_stack = saved_defers;
        self.loop_defer_depths = saved_loop_depths;
    }

    fn alloc_local(&mut self, name: String, ty: Type, is_param: bool, is_mut_param: bool) -> usize {
        let ty = self.lower_ty(&ty);
        let id = self.locals.len();
        self.locals.push(MirLocal {
            id,
            name: name.clone(),
            ty,
            is_param,
            is_mut_param,
        });
        if !name.starts_with("__tmp_") {
            self.env.insert(name, id);
        }
        id
    }

    fn alloc_temp(&mut self, ty: Type) -> usize {
        let ty = self.lower_ty(&ty);
        let id = self.locals.len();
        self.locals.push(MirLocal {
            id,
            name: format!("__tmp_{id}"),
            ty,
            is_param: false,
            is_mut_param: false,
        });
        id
    }

    fn field_index(&mut self, struct_name: &str, field_name: &str) -> (usize, Type) {
        if let Some(sd) = self.structs.get(struct_name) {
            let (idx, fd) = sd
                .fields
                .iter()
                .enumerate()
                .find(|(_, f)| f.name == field_name)
                .unwrap();
            let fty = fd.ty.clone();
            return (idx, self.lower_ty(&fty));
        }
        let sd = &self.tuple_structs[struct_name];
        let (idx, (_, fty)) = sd
            .fields
            .iter()
            .enumerate()
            .find(|(_, (n, _))| n == field_name)
            .unwrap();
        (idx, fty.clone())
    }

    fn find_unique_variant(&self, vname: &str) -> Option<(usize, usize)> {
        let mut found = None;
        for (ename, edef) in self.enums {
            if let Some((vi, _)) = edef.variants.iter().enumerate().find(|(_, v)| v.name == vname) {
                if found.is_some() {
                    return None;
                }
                found = Some((self.enum_index[ename], vi));
            }
        }
        found
    }

    fn lower_place_with_indices(&mut self, expr: &Expr, freeze_indices: bool) -> Option<MirPlace> {
        match &expr.kind {
            ExprKind::Var(name) => self.env.get(name).map(|&id| MirPlace::Local(id)),
            ExprKind::Field(base, field) => {
                let bp = self.lower_place_with_indices(base, freeze_indices)?;
                let bty = self.lower_ty(self.type_info.expr_type(base.id));
                if let Type::Struct(sname) = bty {
                    let (fidx, _) = self.field_index(&sname, field);
                    Some(MirPlace::Field(Box::new(bp), fidx, field.clone()))
                } else {
                    None
                }
            }
            ExprKind::Index(base, idx) => {
                let bp = self.lower_place_with_indices(base, freeze_indices)?;
                let bty = self.lower_ty(self.type_info.expr_type(base.id));
                let is_shared_seq = matches!(bty, Type::List(_) | Type::Table(_));
                let elem_ty = match bty {
                    Type::List(inner) | Type::Table(inner) | Type::Array(inner, _) => *inner,
                    _ => self.lower_ty(self.type_info.expr_type(expr.id)),
                };
                if freeze_indices && is_shared_seq {
                    let base_expr = self.place_to_expr(&bp);
                    let mark = self.pending_pre.len();
                    let idx_m = self.lower_expr(idx);
                    let frozen_base = self.guard_head_for(base_expr, mark, &idx_m);
                    let idx_expr = self.materialize_val(idx_m);
                    let new_bp = if let MirExprKind::Local(id) = frozen_base.kind {
                        MirPlace::Local(id)
                    } else {
                        bp
                    };
                    return Some(MirPlace::Index(Box::new(new_bp), Box::new(idx_expr), elem_ty, Check::Runtime));
                }
                let idx_m = self.lower_expr(idx);
                let idx_expr = if freeze_indices || !matches!(idx_m.kind, MirExprKind::Local(_) | MirExprKind::ConstInt(_)) {
                    self.materialize_val(idx_m)
                } else {
                    idx_m
                };
                Some(MirPlace::Index(Box::new(bp), Box::new(idx_expr), elem_ty, Check::Runtime))
            }
            _ => None,
        }
    }

    fn place_to_expr(&mut self, place: &MirPlace) -> MirExpr {
        match place {
            MirPlace::Local(id) => MirExpr {
                line: 0,
                kind: MirExprKind::Local(*id),
                ty: self.locals[*id].ty.clone(),
            },
            MirPlace::Field(base, fidx, fname) => {
                let be = self.place_to_expr(base);
                let line = be.line;
                let fty = if let Type::Struct(ref sname) = be.ty {
                    if let Some(sd) = self.structs.get(sname.as_str()) {
                        let t = sd.fields[*fidx].ty.clone();
                        self.lower_ty(&t)
                    } else {
                        self.tuple_structs[sname.as_str()].fields[*fidx].1.clone()
                    }
                } else {
                    Type::Unknown
                };
                MirExpr {
                    line,
                    kind: MirExprKind::FieldGet {
                        base: Box::new(be),
                        field_idx: *fidx,
                        field_name: fname.clone(),
                    },
                    ty: fty,
                }
            }
            MirPlace::Index(base, idx, elem_ty, check) => {
                let be = self.place_to_expr(base);
                let line = idx.line;
                MirExpr {
                    line,
                    kind: MirExprKind::SliceGet {
                        slice: Box::new(be),
                        idx: idx.clone(),
                        check: *check,
                    },
                    ty: elem_ty.clone(),
                }
            }
        }
    }

    fn type_has_struct_invariant(&self, ty: &Type, visited: &mut HashSet<String>) -> bool {
        match ty {
            Type::Struct(sname) => {
                if !visited.insert(format!("S:{sname}")) {
                    return false;
                }
                let res = if let Some(sd) = self.structs.get(sname.as_str()) {
                    !sd.invariants.is_empty()
                        || sd.fields.iter().any(|f| self.type_has_struct_invariant(&f.ty, visited))
                } else if let Some(ms) = self.tuple_structs.get(sname.as_str()) {
                    let ftys: Vec<Type> = ms.fields.iter().map(|(_, t)| t.clone()).collect();
                    ftys.iter().any(|t| self.type_has_struct_invariant(t, visited))
                } else {
                    false
                };
                visited.remove(&format!("S:{sname}"));
                res
            }
            Type::Enum(ename) => {
                if !visited.insert(format!("E:{ename}")) {
                    return false;
                }
                let res = self.enums.get(ename.as_str()).is_some_and(|ed| {
                    ed.variants
                        .iter()
                        .any(|v| v.fields.iter().any(|f| self.type_has_struct_invariant(f, visited)))
                });
                visited.remove(&format!("E:{ename}"));
                res
            }
            Type::List(inner) | Type::Option(inner) => self.type_has_struct_invariant(inner, visited),
            Type::Result(ok, err) => {
                self.type_has_struct_invariant(ok, visited) || self.type_has_struct_invariant(err, visited)
            }
            Type::Tuple(elems) => elems.iter().any(|e| self.type_has_struct_invariant(e, visited)),
            _ => false,
        }
    }

    fn type_reaches_key(&self, ty: &Type, target_key: &str, visited: &mut HashSet<String>) -> bool {
        match ty {
            Type::Struct(sname) => {
                let key = format!("S:{sname}");
                if key == target_key {
                    return true;
                }
                if !visited.insert(key) {
                    return false;
                }
                if let Some(sd) = self.structs.get(sname.as_str()) {
                    sd.fields.iter().any(|f| self.type_reaches_key(&f.ty, target_key, visited))
                } else if let Some(ms) = self.tuple_structs.get(sname.as_str()) {
                    let ftys: Vec<Type> = ms.fields.iter().map(|(_, t)| t.clone()).collect();
                    ftys.iter().any(|t| self.type_reaches_key(t, target_key, visited))
                } else {
                    false
                }
            }
            Type::Enum(ename) => {
                let key = format!("E:{ename}");
                if key == target_key {
                    return true;
                }
                if !visited.insert(key) {
                    return false;
                }
                self.enums.get(ename.as_str()).is_some_and(|ed| {
                    ed.variants
                        .iter()
                        .any(|v| v.fields.iter().any(|f| self.type_reaches_key(f, target_key, visited)))
                })
            }
            Type::List(inner) | Type::Option(inner) => self.type_reaches_key(inner, target_key, visited),
            Type::Result(ok, err) => {
                self.type_reaches_key(ok, target_key, visited) || self.type_reaches_key(err, target_key, visited)
            }
            Type::Tuple(elems) => elems.iter().any(|e| self.type_reaches_key(e, target_key, visited)),
            _ => false,
        }
    }

    fn recursive_inv_key(&self, ty: &Type) -> Option<String> {
        match ty {
            Type::Struct(sname) => {
                let key = format!("S:{sname}");
                let sd = self.structs.get(sname.as_str())?;
                if sd
                    .fields
                    .iter()
                    .any(|f| self.type_reaches_key(&f.ty, &key, &mut HashSet::new()))
                {
                    Some(key)
                } else {
                    None
                }
            }
            Type::Enum(ename) => {
                let key = format!("E:{ename}");
                let ed = self.enums.get(ename.as_str())?;
                if ed
                    .variants
                    .iter()
                    .any(|v| v.fields.iter().any(|f| self.type_reaches_key(f, &key, &mut HashSet::new())))
                {
                    Some(key)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn emit_value_invariant_asserts(
        &mut self,
        ty: &Type,
        target_local: usize,
        line: usize,
        out: &mut Vec<MirStmt>,
    ) {
        if let Some(key) = self.recursive_inv_key(ty) {
            let lowered_ty = self.lower_ty(ty);
            let hname = if let Some(existing) = self.inv_helper_names.get(&key) {
                existing.clone()
            } else {
                let mut idx = self.inv_helper_names.len();
                let hname = loop {
                    let cand = format!("__magic_inv_check_{idx}");
                    if !self.funcs.contains_key(&cand)
                        && !self.inv_helper_names.values().any(|existing| existing == &cand)
                    {
                        break cand;
                    }
                    idx += 1;
                };
                self.inv_helper_names.insert(key, hname.clone());
                let mut helper_ctx = LowerCtx::new(
                    self.structs,
                    self.enums,
                    self.enum_index,
                    self.funcs,
                    self.type_info,
                    self.tuple_structs,
                    self.tuple_order,
                    self.inv_helpers,
                    self.inv_helper_names,
                    Type::Void,
                    false,
                    self.facts,
                    hname.clone(),
                );
                let param_local = helper_ctx.alloc_local("v".into(), lowered_ty.clone(), true, false);
                let mut hbody = Vec::new();
                helper_ctx.emit_value_invariant_asserts_direct(ty, param_local, line, &mut hbody);
                let helper_fn = MirFunc {
                    source_file: None,
                    line,
                    name: hname.clone(),
                    is_priv: true,
                    extern_c: None,
                    params: vec![MirParam {
                        access: ParamAccess::Legacy,
                        local: param_local,
                        name: "v".into(),
                        is_mut: false,
                        ty: lowered_ty.clone(),
                    }],
                    ret: Type::Void,
                    locals: helper_ctx.locals,
                    growing_elements: helper_ctx.growing_elements,
                    body: hbody,
                    needs: Vec::new(),
                };
                self.inv_helpers.push(helper_fn);
                hname
            };
            out.push(MirStmt::Expr(MirExpr {
                line,
                kind: MirExprKind::Call {
                    func: hname,
                    args: vec![MirCallArg {
                        expr: MirExpr {
                            line,
                            kind: MirExprKind::Local(target_local),
                            ty: lowered_ty,
                        },
                        mut_place: None,
                    }],
                },
                ty: Type::Void,
            }));
            return;
        }
        self.emit_value_invariant_asserts_direct(ty, target_local, line, out);
    }

    fn emit_value_invariant_asserts_direct(
        &mut self,
        ty: &Type,
        target_local: usize,
        line: usize,
        out: &mut Vec<MirStmt>,
    ) {
        match ty {
            Type::Struct(sname) => {
                if let Some(&sd) = self.structs.get(sname.as_str()) {
                    let sty = Type::Struct(sd.name.clone());
                    for (fidx, fd) in sd.fields.iter().enumerate() {
                        let mut visited = HashSet::new();
                        if self.type_has_struct_invariant(&fd.ty, &mut visited) {
                            let lowered_fty = self.lower_ty(&fd.ty);
                            let floc = self.alloc_temp(lowered_fty.clone());
                            out.push(MirStmt::Assign {
                                dst: floc,
                                is_decl: true,
                                expr: MirExpr {
                                    line,
                                    kind: MirExprKind::FieldGet {
                                        base: Box::new(MirExpr {
                                            line,
                                            kind: MirExprKind::Local(target_local),
                                            ty: sty.clone(),
                                        }),
                                        field_idx: fidx,
                                        field_name: fd.name.clone(),
                                    },
                                    ty: lowered_fty,
                                },
                            });
                            self.emit_value_invariant_asserts(&fd.ty, floc, line, out);
                        }
                    }
                    if !sd.invariants.is_empty() {
                        self.emit_struct_invariant_asserts(sd, target_local, out);
                    }
                }
            }
            Type::Tuple(elems) => {
                let lowered_tup = self.lower_ty(ty);
                for (i, ety) in elems.iter().enumerate() {
                    let mut visited = HashSet::new();
                    if self.type_has_struct_invariant(ety, &mut visited) {
                        let lowered_ety = self.lower_ty(ety);
                        let eloc = self.alloc_temp(lowered_ety.clone());
                        out.push(MirStmt::Assign {
                            dst: eloc,
                            is_decl: true,
                            expr: MirExpr {
                                line,
                                kind: MirExprKind::FieldGet {
                                    base: Box::new(MirExpr {
                                        line,
                                        kind: MirExprKind::Local(target_local),
                                        ty: lowered_tup.clone(),
                                    }),
                                    field_idx: i,
                                    field_name: i.to_string(),
                                },
                                ty: lowered_ety,
                            },
                        });
                        self.emit_value_invariant_asserts(ety, eloc, line, out);
                    }
                }
            }
            Type::List(inner) => {
                let mut visited = HashSet::new();
                if self.type_has_struct_invariant(inner, &mut visited) {
                    let lowered_list = self.lower_ty(ty);
                    let lowered_elem = self.lower_ty(inner);
                    let len_loc = self.alloc_temp(Type::I64);
                    let idx_loc = self.alloc_temp(Type::I64);
                    out.push(MirStmt::Assign {
                        dst: len_loc,
                        is_decl: true,
                        expr: MirExpr {
                            line,
                            kind: MirExprKind::SliceLen {
                                slice: Box::new(MirExpr {
                                    line,
                                    kind: MirExprKind::Local(target_local),
                                    ty: lowered_list.clone(),
                                }),
                            },
                            ty: Type::I64,
                        },
                    });
                    out.push(MirStmt::Assign {
                        dst: idx_loc,
                        is_decl: true,
                        expr: MirExpr { line, kind: MirExprKind::ConstInt(0), ty: Type::I64 },
                    });
                    let cond = MirExpr {
                        line,
                        kind: MirExprKind::BinOp {
                            op: BinOp::Lt,
                            lhs: Box::new(MirExpr { line, kind: MirExprKind::Local(idx_loc), ty: Type::I64 }),
                            rhs: Box::new(MirExpr { line, kind: MirExprKind::Local(len_loc), ty: Type::I64 }),
                            check: Check::Proven,
                        },
                        ty: Type::Bool,
                    };
                    let step = vec![MirStmt::Assign {
                        dst: idx_loc,
                        is_decl: false,
                        expr: MirExpr {
                            line,
                            kind: MirExprKind::BinOp {
                                op: BinOp::Add,
                                lhs: Box::new(MirExpr { line, kind: MirExprKind::Local(idx_loc), ty: Type::I64 }),
                                rhs: Box::new(MirExpr { line, kind: MirExprKind::ConstInt(1), ty: Type::I64 }),
                                check: Check::Proven,
                            },
                            ty: Type::I64,
                        },
                    }];
                    let elem_loc = self.alloc_temp(lowered_elem.clone());
                    let mut loop_body = vec![MirStmt::Assign {
                        dst: elem_loc,
                        is_decl: true,
                        expr: MirExpr {
                            line,
                            kind: MirExprKind::SliceGet {
                                slice: Box::new(MirExpr {
                                    line,
                                    kind: MirExprKind::Local(target_local),
                                    ty: lowered_list,
                                }),
                                idx: Box::new(MirExpr { line, kind: MirExprKind::Local(idx_loc), ty: Type::I64 }),
                                check: Check::Proven,
                            },
                            ty: lowered_elem,
                        },
                    }];
                    self.emit_value_invariant_asserts(inner, elem_loc, line, &mut loop_body);
                    out.push(MirStmt::While { cond, step, body: loop_body });
                }
            }
            Type::Option(inner) => {
                let mut visited = HashSet::new();
                if self.type_has_struct_invariant(inner, &mut visited) {
                    let lowered_opt = self.lower_ty(ty);
                    let lowered_inner = self.lower_ty(inner);
                    let ploc = self.alloc_temp(lowered_inner);
                    let mut some_body = Vec::new();
                    self.emit_value_invariant_asserts(inner, ploc, line, &mut some_body);
                    out.push(MirStmt::Match {
                        scrutinee: MirExpr {
                            line,
                            kind: MirExprKind::Local(target_local),
                            ty: lowered_opt,
                        },
                        arms: vec![
                            MirMatchArm { pattern: MirPattern::Some(Some(ploc)), body: some_body },
                            MirMatchArm { pattern: MirPattern::None, body: Vec::new() },
                        ],
                    });
                }
            }
            Type::Result(ok_ty, err_ty) => {
                let mut v1 = HashSet::new();
                let ok_has = self.type_has_struct_invariant(ok_ty, &mut v1);
                let mut v2 = HashSet::new();
                let err_has = self.type_has_struct_invariant(err_ty, &mut v2);
                if ok_has || err_has {
                    let lowered_res = self.lower_ty(ty);
                    let (ok_pat, mut ok_body) = if ok_has {
                        let lowered_ok = self.lower_ty(ok_ty);
                        let loc = self.alloc_temp(lowered_ok);
                        let mut b = Vec::new();
                        self.emit_value_invariant_asserts(ok_ty, loc, line, &mut b);
                        (MirPattern::Ok(Some(loc)), b)
                    } else {
                        (MirPattern::Ok(None), Vec::new())
                    };
                    let (err_pat, mut err_body) = if err_has {
                        let lowered_err = self.lower_ty(err_ty);
                        let loc = self.alloc_temp(lowered_err);
                        let mut b = Vec::new();
                        self.emit_value_invariant_asserts(err_ty, loc, line, &mut b);
                        (MirPattern::Err(Some(loc)), b)
                    } else {
                        (MirPattern::Err(None), Vec::new())
                    };
                    out.push(MirStmt::Match {
                        scrutinee: MirExpr {
                            line,
                            kind: MirExprKind::Local(target_local),
                            ty: lowered_res,
                        },
                        arms: vec![
                            MirMatchArm { pattern: ok_pat, body: std::mem::take(&mut ok_body) },
                            MirMatchArm { pattern: err_pat, body: std::mem::take(&mut err_body) },
                        ],
                    });
                }
            }
            Type::Enum(ename) => {
                if let Some(&ed) = self.enums.get(ename.as_str()) {
                    let mut visited = HashSet::new();
                    if self.type_has_struct_invariant(ty, &mut visited) {
                        let ei = self.enum_index[ename.as_str()];
                        let lowered_enum = self.lower_ty(ty);
                        let mut arms = Vec::with_capacity(ed.variants.len());
                        for (vi, vdef) in ed.variants.iter().enumerate() {
                            let mut binds = Vec::with_capacity(vdef.fields.len());
                            let mut abody = Vec::new();
                            for fty in &vdef.fields {
                                let lowered_fty = self.lower_ty(fty);
                                let bloc = self.alloc_temp(lowered_fty);
                                binds.push(bloc);
                            }
                            for (&bloc, fty) in binds.iter().zip(&vdef.fields) {
                                let mut fv = HashSet::new();
                                if self.type_has_struct_invariant(fty, &mut fv) {
                                    self.emit_value_invariant_asserts(fty, bloc, line, &mut abody);
                                }
                            }
                            arms.push(MirMatchArm {
                                pattern: MirPattern::EnumVariant { enum_idx: ei, variant_idx: vi, binds },
                                body: abody,
                            });
                        }
                        out.push(MirStmt::Match {
                            scrutinee: MirExpr {
                                line,
                                kind: MirExprKind::Local(target_local),
                                ty: lowered_enum,
                            },
                            arms,
                        });
                    }
                }
            }
            _ => {}
        }
    }

    fn emit_place_chain_invariant_asserts(&mut self, place: &MirPlace, line: usize, out: &mut Vec<MirStmt>) {
        let cur_expr = self.place_to_expr(place);
        if let Type::Struct(sname) = &cur_expr.ty {
            if let Some(&sd) = self.structs.get(sname.as_str()) {
                if !sd.invariants.is_empty() {
                    let tmp = self.alloc_temp(cur_expr.ty.clone());
                    out.push(MirStmt::Assign {
                        dst: tmp,
                        is_decl: true,
                        expr: MirExpr { line, ..cur_expr },
                    });
                    self.emit_struct_invariant_asserts(sd, tmp, out);
                }
            }
        }
        match place {
            MirPlace::Field(parent, _, _) | MirPlace::Index(parent, _, _, _) => {
                self.emit_place_chain_invariant_asserts(parent, line, out);
            }
            MirPlace::Local(_) => {}
        }
    }

    fn emit_struct_invariant_asserts(&mut self, sd: &StructDef, target_local: usize, out: &mut Vec<MirStmt>) {
        if self.active_invariants.iter().any(|n| n == &sd.name) {
            return;
        }
        self.active_invariants.push(sd.name.clone());
        let saved_env = self.env.clone();
        let saved_pre = std::mem::take(&mut self.pending_pre);
        let sty = Type::Struct(sd.name.clone());
        for (fidx, fd) in sd.fields.iter().enumerate() {
            let fty = self.lower_ty(&fd.ty);
            let floc = self.alloc_temp(fty.clone());
            out.push(MirStmt::Assign {
                dst: floc,
                is_decl: true,
                expr: MirExpr {
                    line: fd.line,
                    kind: MirExprKind::FieldGet {
                        base: Box::new(MirExpr {
                            line: fd.line,
                            kind: MirExprKind::Local(target_local),
                            ty: sty.clone(),
                        }),
                        field_idx: fidx,
                        field_name: fd.name.clone(),
                    },
                    ty: fty,
                },
            });
            self.env.insert(fd.name.clone(), floc);
        }
        if !sd.fields.iter().any(|fd| fd.name == "self") {
            self.env.insert("self".into(), target_local);
        }
        for inv in &sd.invariants {
            let cond = self.lower_expr(inv);
            self.flush_pre(out);
            out.push(MirStmt::Assert {
                cond,
                line: inv.line,
                text: format!("invariant {}", inv.fmt_clean()),
            });
        }
        self.env = saved_env;
        self.pending_pre = saved_pre;
        self.active_invariants.pop();
    }

    fn lower_stmts(&mut self, stmts: &[Stmt]) -> Vec<MirStmt> {
        let mut out = Vec::new();
        self.defer_stack.push(Vec::new());
        for s in stmts {
            match &s.kind {
                StmtKind::Let(name, _is_mut, ty_ann, expr) => {
                    let me = self.lower_expr(expr);
                    self.flush_pre(&mut out);
                    let lty = match ty_ann {
                        Some(t) if *t != Type::Unknown => self.lower_ty(t),
                        _ => me.ty.clone(),
                    };
                    let taints_outer = !self.lock_stack.is_empty()
                        && self.ty_has_mut_collection(&lty)
                        && self.expr_uses_outer_local(&me);
                    let id = self.alloc_local(name.clone(), lty, false, false);
                    if taints_outer {
                        if let Some(outer) = self.lock_outer_locals.last_mut() {
                            outer.insert(id);
                        }
                    }
                    out.push(MirStmt::Assign { dst: id, is_decl: true, expr: me });
                }
                StmtKind::LetTuple(binds, _ty_ann, expr) => {
                    let me = self.lower_expr(expr);
                    self.flush_pre(&mut out);
                    let tup_ty = me.ty.clone();
                    let tmp = self.alloc_temp(tup_ty.clone());
                    out.push(MirStmt::Assign { dst: tmp, is_decl: true, expr: me });
                    let Type::Struct(sname) = tup_ty.clone() else {
                        panic!("tuple destructuring on non-tuple: {:?}", tup_ty)
                    };
                    for (i, bind) in binds.iter().enumerate() {
                        if bind.name == "_" {
                            continue;
                        }
                        let fname = i.to_string();
                        let (field_idx, fty) = self.field_index(&sname, &fname);
                        let id = self.alloc_local(bind.name.clone(), fty.clone(), false, false);
                        out.push(MirStmt::Assign {
                            dst: id,
                            is_decl: true,
                            expr: MirExpr {
                                line: s.line,
                                kind: MirExprKind::FieldGet {
                                    base: Box::new(MirExpr {
                                        line: s.line,
                                        kind: MirExprKind::Local(tmp),
                                        ty: tup_ty.clone(),
                                    }),
                                    field_idx,
                                    field_name: fname,
                                },
                                ty: fty,
                            },
                        });
                    }
                }
                StmtKind::Assign(name, expr) => {
                    let mut me = self.lower_expr(expr);
                    self.flush_pre(&mut out);
                    let id = self.env[name];
                    if self.locals[id].ty == Type::Unknown && me.ty != Type::Unknown {
                        self.locals[id].ty = me.ty.clone();
                    }
                    if !self.lock_stack.is_empty() && (self.is_outer_local(id) || self.expr_uses_outer_local(&me)) {
                        me = self.maybe_deep_clone(me);
                    }
                    out.push(MirStmt::Assign { dst: id, is_decl: false, expr: me });
                }
                StmtKind::FieldAssign(base, field, rhs) => {
                    let mut place = self.lower_place_with_indices(base, true).expect("field assign base must be place");
                    let bty = self.lower_ty(self.type_info.expr_type(base.id));
                    let Type::Struct(sname) = bty else {
                        panic!("field assign on non-struct")
                    };
                    let (field_idx, _) = self.field_index(&sname, field);
                    let mark_rhs = self.pending_pre.len();
                    let mut val = self.lower_expr(rhs);
                    if self.pending_pre.len() > mark_rhs || crate::mir_opt::may_mutate_local(&val) {
                        let tail = self.pending_pre.split_off(mark_rhs);
                        self.freeze_place_seq_bases(&mut place);
                        self.pending_pre.extend(tail);
                    }
                    self.flush_pre(&mut out);
                    if !self.lock_stack.is_empty()
                        && (self.is_outer_local(Self::root_local_of_place(&place)) || self.expr_uses_outer_local(&val))
                    {
                        val = self.maybe_deep_clone(val);
                    }
                    out.push(MirStmt::PlaceSet {
                        place: MirPlace::Field(Box::new(place.clone()), field_idx, field.clone()),
                        val,
                    });
                    self.emit_place_chain_invariant_asserts(&place, s.line, &mut out);
                }
                StmtKind::IndexAssign(base, idx, rhs) => {
                    if let Type::Array(elem, _) = self.type_info.expr_type(base.id) {
                        let base_place = self.lower_place_with_indices(base, true).expect("array assignment needs a place");
                        let index = self.lower_expr(idx);
                        let index = self.materialize_val(index);
                        let place = MirPlace::Index(Box::new(base_place), Box::new(index), self.lower_ty(elem), Check::Runtime);
                        let val = self.lower_expr(rhs);
                        self.flush_pre(&mut out);
                        out.push(MirStmt::PlaceSet { place, val });
                        continue;
                    }
                    let place_for_inv = if matches!(base.kind, ExprKind::Field(_, _)) {
                        self.lower_place_with_indices(base, true)
                    } else {
                        None
                    };
                    let slice = if let Some(ref p) = place_for_inv {
                        self.place_to_expr(p)
                    } else {
                        self.lower_expr(base)
                    };
                    let slice = if crate::mir_opt::may_mutate_local(&slice) {
                        self.spill_val(slice)
                    } else {
                        slice
                    };
                    let mark_idx = self.pending_pre.len();
                    let idx_m = self.lower_expr(idx);
                    let slice = self.guard_head_for(slice, mark_idx, &idx_m);
                    let idx_m = if crate::mir_opt::may_mutate_local(&idx_m) {
                        self.spill_val(idx_m)
                    } else {
                        idx_m
                    };
                    let mark_rhs = self.pending_pre.len();
                    let mut val = self.lower_expr(rhs);
                    let (slice, idx_m) = if self.pending_pre.len() > mark_rhs
                        || crate::mir_opt::may_mutate_local(&val)
                    {
                        let tail: Vec<MirStmt> = self.pending_pre.split_off(mark_rhs);
                        let s_spilled = self.spill_val(slice);
                        let i_spilled = self.spill_val(idx_m);
                        self.pending_pre.extend(tail);
                        (s_spilled, i_spilled)
                    } else {
                        (slice, idx_m)
                    };
                    self.flush_pre(&mut out);
                    if !self.lock_stack.is_empty()
                        && (Self::root_local_of_expr(&slice).is_some_and(|id| self.is_outer_local(id))
                            || self.expr_uses_outer_local(&val))
                    {
                        val = self.maybe_deep_clone(val);
                    }
                    let idx_check = self.site_check(s.line, s.line, ProofOp::SliceSet, Some((64, true)));
                    out.push(MirStmt::SliceSet { check: idx_check, slice, idx: idx_m, val });
                    if let Some(ref p) = place_for_inv {
                        self.emit_place_chain_invariant_asserts(p, s.line, &mut out);
                    }
                }
                StmtKind::CompoundAssign(target, op, rhs) => match target {
                    CompoundTarget::Var(name) => {
                        let id = self.env[name];
                        let vty = self.locals[id].ty.clone();
                        let lhs_init = MirExpr { line: s.line, kind: MirExprKind::Local(id), ty: vty.clone() };
                        let mark = self.pending_pre.len();
                        let rhs_m = self.lower_expr(rhs);
                        let lhs_val = self.guard_head_for(lhs_init, mark, &rhs_m);
                        self.flush_pre(&mut out);
                        let op_check = self.binop_check(0, s.line, *op, &vty);
                        let combined = MirExpr {
                            line: s.line,
                            kind: MirExprKind::BinOp {
                                check: op_check,
                                op: *op,
                                lhs: Box::new(lhs_val),
                                rhs: Box::new(rhs_m),
                            },
                            ty: vty,
                        };
                        out.push(MirStmt::Assign { dst: id, is_decl: false, expr: combined });
                    }
                    CompoundTarget::Field(base, field) => {
                        let mut place = self.lower_place_with_indices(base, true).expect("field assign base must be place");
                        let bty = self.lower_ty(self.type_info.expr_type(base.id));
                        let Type::Struct(sname) = bty else {
                            panic!("field assign on non-struct")
                        };
                        let (field_idx, fty) = self.field_index(&sname, field);
                        let cur = MirExpr {
                            line: s.line,
                            kind: MirExprKind::FieldGet {
                                base: Box::new(self.place_to_expr(&place)),
                                field_idx,
                                field_name: field.clone(),
                            },
                            ty: fty.clone(),
                        };
                        let cur_val = self.materialize_val(cur);
                        let mark_rhs = self.pending_pre.len();
                        let rhs_m = self.lower_expr(rhs);
                        if self.pending_pre.len() > mark_rhs || crate::mir_opt::may_mutate_local(&rhs_m) {
                            let tail = self.pending_pre.split_off(mark_rhs);
                            self.freeze_place_seq_bases(&mut place);
                            self.pending_pre.extend(tail);
                        }
                        self.flush_pre(&mut out);
                        let op_check = self.binop_check(0, s.line, *op, &fty);
                        let combined = MirExpr {
                            line: s.line,
                            kind: MirExprKind::BinOp {
                                check: op_check,
                                op: *op,
                                lhs: Box::new(cur_val),
                                rhs: Box::new(rhs_m),
                            },
                            ty: fty,
                        };
                        out.push(MirStmt::PlaceSet {
                            place: MirPlace::Field(Box::new(place.clone()), field_idx, field.clone()),
                            val: combined,
                        });
                        self.emit_place_chain_invariant_asserts(&place, s.line, &mut out);
                    }
                    CompoundTarget::Index(base, idx) => {
                        if let Type::Array(elem, _) = self.type_info.expr_type(base.id) {
                            let base_place = self.lower_place_with_indices(base, true).expect("array assignment needs a place");
                            let index = self.lower_expr(idx);
                            let index = self.materialize_val(index);
                            let ty = self.lower_ty(elem);
                            let idx_check = self.site_check(idx.id, s.line, ProofOp::IndexPlace, Some((64, true)));
                            let place = MirPlace::Index(Box::new(base_place), Box::new(index), ty.clone(), idx_check);
                            let lhs = self.place_to_expr(&place);
                            let lhs = self.materialize_val(lhs);
                            let rhs = self.lower_expr(rhs);
                            self.flush_pre(&mut out);
                            let op_check = self.binop_check(0, s.line, *op, &ty);
                            let val = MirExpr {
                                line: s.line, ty,
                                kind: MirExprKind::BinOp { op: *op, lhs: Box::new(lhs), rhs: Box::new(rhs), check: op_check },
                            };
                            out.push(MirStmt::PlaceSet { place, val });
                            continue;
                        }
                        let place_for_inv = if matches!(base.kind, ExprKind::Field(_, _)) {
                            self.lower_place_with_indices(base, true)
                        } else {
                            None
                        };
                        let slice_m = if let Some(ref p) = place_for_inv {
                            self.place_to_expr(p)
                        } else {
                            self.lower_expr(base)
                        };
                        let slice_ty = slice_m.ty.clone();
                        let elem_ty = match &slice_ty {
                            Type::List(inner) | Type::Table(inner) => inner.as_ref().clone(),
                            _ => Type::Unknown,
                        };
                        let slice_m = if crate::mir_opt::may_mutate_local(&slice_m) {
                            self.spill_val(slice_m)
                        } else {
                            slice_m
                        };
                        let mark_idx = self.pending_pre.len();
                        let idx_m = self.lower_expr(idx);
                        let slice_m = self.guard_head_for(slice_m, mark_idx, &idx_m);
                        let idx_ty = idx_m.ty.clone();
                        self.flush_pre(&mut out);
                        let slice_id = self.alloc_temp(slice_ty.clone());
                        let idx_id = self.alloc_temp(idx_ty.clone());
                        out.push(MirStmt::Assign { dst: slice_id, is_decl: true, expr: slice_m });
                        out.push(MirStmt::Assign { dst: idx_id, is_decl: true, expr: idx_m });
                        let get_check = self.site_check(idx.id, s.line, ProofOp::SliceGet, Some((64, true)));
                        let cur = MirExpr {
                            line: s.line,
                            kind: MirExprKind::SliceGet {
                                check: get_check,
                                slice: Box::new(MirExpr { line: s.line, kind: MirExprKind::Local(slice_id), ty: slice_ty.clone() }),
                                idx: Box::new(MirExpr { line: s.line, kind: MirExprKind::Local(idx_id), ty: idx_ty.clone() }),
                            },
                            ty: elem_ty.clone(),
                        };
                        let mark_rhs = self.pending_pre.len();
                        let rhs_m = self.lower_expr(rhs);
                        let cur_val = self.guard_head_for(cur, mark_rhs, &rhs_m);
                        self.flush_pre(&mut out);
                        let op_check = self.binop_check(0, s.line, *op, &elem_ty);
                        let combined = MirExpr {
                            line: s.line,
                            kind: MirExprKind::BinOp {
                                check: op_check,
                                op: *op,
                                lhs: Box::new(cur_val),
                                rhs: Box::new(rhs_m),
                            },
                            ty: elem_ty,
                        };
                        let set_check = self.site_check(idx.id, s.line, ProofOp::SliceSet, Some((64, true)));
                        out.push(MirStmt::SliceSet {
                            check: set_check,
                            slice: MirExpr { line: s.line, kind: MirExprKind::Local(slice_id), ty: slice_ty },
                            idx: MirExpr { line: s.line, kind: MirExprKind::Local(idx_id), ty: idx_ty },
                            val: combined,
                        });
                        if let Some(ref p) = place_for_inv {
                            self.emit_place_chain_invariant_asserts(p, s.line, &mut out);
                        }
                    }
                },
                StmtKind::If(cond, then_b, else_b) => {
                    let mc = self.lower_expr(cond);
                    self.flush_pre(&mut out);
                    let saved = self.env.clone();
                    let tb = self.lower_stmts(then_b);
                    self.env = saved.clone();
                    let eb = self.lower_stmts(else_b);
                    self.env = saved;
                    out.push(MirStmt::If { cond: mc, then_body: tb, else_body: eb });
                }
                StmtKind::While(cond, _invs, body) => {
                    let saved = self.env.clone();
                    self.loop_depths.push((self.arena_depth, self.scope_depth, self.lock_stack.len()));
                    self.loop_defer_depths.push(self.defer_stack.len());
                    let saved_pre = std::mem::take(&mut self.pending_pre);
                    let mc = self.lower_expr(cond);
                    let cond_pre = std::mem::replace(&mut self.pending_pre, saved_pre);
                    if !cond_pre.is_empty() || (self.has_active_defers() && ast_expr_has_try(cond)) {
                        let mut mb = cond_pre;
                        mb.push(MirStmt::If {
                            cond: MirExpr {
                                line: s.line,
                                kind: MirExprKind::UnaryOp { op: UnOp::Not, expr: Box::new(mc) },
                                ty: Type::Bool,
                            },
                            then_body: vec![MirStmt::Break { unwind_arenas: 0, unwind_scopes: 0, unwind_locks: Vec::new() }],
                            else_body: Vec::new(),
                        });
                        mb.extend(self.lower_stmts(body));
                        self.loop_defer_depths.pop();
                        self.loop_depths.pop();
                        self.env = saved;
                        out.push(MirStmt::While {
                            cond: MirExpr { line: s.line, kind: MirExprKind::ConstBool(true), ty: Type::Bool },
                            step: Vec::new(),
                            body: mb,
                        });
                    } else {
                        let mb = self.lower_stmts(body);
                        self.loop_defer_depths.pop();
                        self.loop_depths.pop();
                        self.env = saved;
                        out.push(MirStmt::While { cond: mc, step: Vec::new(), body: mb });
                    }
                }
                StmtKind::WhileLet { pat, expr, body } => {
                    let saved = self.env.clone();
                    self.loop_depths.push((self.arena_depth, self.scope_depth, self.lock_stack.len()));
                    self.loop_defer_depths.push(self.defer_stack.len());
                    let saved_pre = std::mem::take(&mut self.pending_pre);
                    let scrut = self.lower_expr(expr);
                    let mut mb = std::mem::replace(&mut self.pending_pre, saved_pre);
                    let sty = scrut.ty.clone();
                    let arm_saved = self.env.clone();
                    let mir_pat = match pat {
                        Pattern::Wildcard => MirPattern::Wildcard,
                        Pattern::Int(n) => MirPattern::Int(*n),
                        Pattern::Bool(b) => MirPattern::Bool(*b),
                        Pattern::Variant(_, vname, binds) => match &sty {
                            Type::Result(ok_ty, err_ty) => {
                                if vname == "Ok" {
                                    let bid = binds.first().map(|b| self.alloc_local(b.clone(), ok_ty.as_ref().clone(), false, false));
                                    MirPattern::Ok(bid)
                                } else {
                                    let bid = binds.first().map(|b| self.alloc_local(b.clone(), err_ty.as_ref().clone(), false, false));
                                    MirPattern::Err(bid)
                                }
                            }
                            Type::Option(inner_ty) => {
                                if vname == "Some" {
                                    let bid = binds.first().map(|b| self.alloc_local(b.clone(), inner_ty.as_ref().clone(), false, false));
                                    MirPattern::Some(bid)
                                } else {
                                    MirPattern::None
                                }
                            }
                            Type::Enum(ename) => {
                                let ei = self.enum_index[ename.as_str()];
                                let edef = self.enums[ename.as_str()];
                                let (vi, vdef) = edef.variants.iter().enumerate().find(|(_, v)| v.name == *vname).unwrap();
                                let mut bids = Vec::new();
                                for (bname, bty) in binds.iter().zip(&vdef.fields) {
                                    bids.push(self.alloc_local(bname.clone(), bty.clone(), false, false));
                                }
                                MirPattern::EnumVariant { enum_idx: ei, variant_idx: vi, binds: bids }
                            }
                            _ => MirPattern::Wildcard,
                        },
                    };
                    let matched_body = self.lower_stmts(body);
                    self.env = arm_saved;
                    let arms = if matches!(pat, Pattern::Wildcard) {
                        vec![MirMatchArm { pattern: MirPattern::Wildcard, body: matched_body }]
                    } else {
                        vec![
                            MirMatchArm { pattern: mir_pat, body: matched_body },
                            MirMatchArm {
                                pattern: MirPattern::Wildcard,
                                body: vec![MirStmt::Break { unwind_arenas: 0, unwind_scopes: 0, unwind_locks: Vec::new() }],
                            },
                        ]
                    };
                    mb.push(MirStmt::Match { scrutinee: scrut, arms });
                    self.loop_defer_depths.pop();
                    self.loop_depths.pop();
                    self.env = saved;
                    out.push(MirStmt::While {
                        cond: MirExpr { line: s.line, kind: MirExprKind::ConstBool(true), ty: Type::Bool },
                        step: Vec::new(),
                        body: mb,
                    });
                }
                StmtKind::For(var, iter, _, body) => {
                    let saved = self.env.clone();
                    if self.text_loop(&mut out, iter, var, body) {
                        self.env = saved;
                        continue;
                    }
                    if let ExprKind::Call(cname, _, cargs) = &iter.kind {
                        if cname == "range" && (cargs.len() == 1 || cargs.len() == 2) {
                            let elem_ty = match self.type_info.expr_type(iter.id) {
                                Type::List(inner) if **inner != Type::Unknown => inner.as_ref().clone(),
                                _ => Type::I64,
                            };
                            let (start_expr, end_expr) = if cargs.len() == 1 {
                                (
                                    MirExpr { line: s.line, kind: MirExprKind::ConstInt(0), ty: elem_ty.clone() },
                                    self.lower_expr(&cargs[0].expr),
                                )
                            } else {
                                let bounds = self.load_seq(&[&cargs[0].expr, &cargs[1].expr]);
                                (bounds[0].clone(), bounds[1].clone())
                            };
                            self.flush_pre(&mut out);
                            let var_id = self.alloc_local(var.clone(), elem_ty.clone(), false, false);
                            let end_id = self.alloc_temp(elem_ty.clone());
                            out.push(MirStmt::Assign { dst: var_id, is_decl: true, expr: start_expr });
                            out.push(MirStmt::Assign { dst: end_id, is_decl: true, expr: end_expr });
                            let cond = MirExpr {
                                line: s.line,
                                kind: MirExprKind::BinOp {
                                    check: Check::Runtime,
                                    op: BinOp::Lt,
                                    lhs: Box::new(MirExpr { line: s.line, kind: MirExprKind::Local(var_id), ty: elem_ty.clone() }),
                                    rhs: Box::new(MirExpr { line: s.line, kind: MirExprKind::Local(end_id), ty: elem_ty.clone() }),
                                },
                                ty: Type::Bool,
                            };
                            let step = vec![MirStmt::Assign {
                                dst: var_id,
                                is_decl: false,
                                expr: MirExpr {
                                    line: s.line,
                                    kind: MirExprKind::BinOp {
                                        check: Check::Runtime,
                                        op: BinOp::Add,
                                        lhs: Box::new(MirExpr { line: s.line, kind: MirExprKind::Local(var_id), ty: elem_ty.clone() }),
                                        rhs: Box::new(MirExpr { line: s.line, kind: MirExprKind::ConstInt(1), ty: elem_ty.clone() }),
                                    },
                                    ty: elem_ty,
                                },
                            }];
                            self.loop_depths.push((self.arena_depth, self.scope_depth, self.lock_stack.len()));
                            self.loop_defer_depths.push(self.defer_stack.len());
                            let mb = self.lower_stmts(body);
                            self.loop_defer_depths.pop();
                            self.loop_depths.pop();
                            self.env = saved;
                            out.push(MirStmt::While { cond, step, body: mb });
                            continue;
                        }
                    }
                    if let ExprKind::MethodCall(base, method, args) = &iter.kind {
                        if method == "view" && args.len() == 2 {
                            let vals = self.load_seq(&[base, &args[0].expr, &args[1].expr]);
                            let base_m = vals[0].clone();
                            let start_m = vals[1].clone();
                            let end_m = vals[2].clone();
                            self.flush_pre(&mut out);
                            let base_ty = base_m.ty.clone();
                            let elem_ty = match &base_ty {
                                Type::List(inner) => inner.as_ref().clone(),
                                _ => Type::Unknown,
                            };
                            let base_id = self.alloc_temp(base_ty.clone());
                            let start_id = self.alloc_temp(Type::I64);
                            let end_id = self.alloc_temp(Type::I64);
                            out.push(MirStmt::Assign { dst: base_id, is_decl: true, expr: base_m });
                            out.push(MirStmt::Assign { dst: start_id, is_decl: true, expr: start_m });
                            out.push(MirStmt::Assign { dst: end_id, is_decl: true, expr: end_m });
                            out.push(MirStmt::Expr(MirExpr {
                                line: s.line,
                                kind: MirExprKind::Intrinsic {
                                    name: "view_check".into(),
                                    args: vec![
                                        MirExpr { line: s.line, kind: MirExprKind::Local(base_id), ty: base_ty.clone() },
                                        MirExpr { line: s.line, kind: MirExprKind::Local(start_id), ty: Type::I64 },
                                        MirExpr { line: s.line, kind: MirExprKind::Local(end_id), ty: Type::I64 },
                                    ],
                                },
                                ty: Type::Void,
                            }));
                            let idx_id = self.alloc_temp(Type::I64);
                            out.push(MirStmt::Assign {
                                dst: idx_id,
                                is_decl: true,
                                expr: MirExpr { line: s.line, kind: MirExprKind::Local(start_id), ty: Type::I64 },
                            });
                            let var_id = self.alloc_local(var.clone(), elem_ty.clone(), false, false);
                            let cond = MirExpr {
                                line: s.line,
                                kind: MirExprKind::BinOp {
                                    check: Check::Runtime,
                                    op: BinOp::Lt,
                                    lhs: Box::new(MirExpr { line: s.line, kind: MirExprKind::Local(idx_id), ty: Type::I64 }),
                                    rhs: Box::new(MirExpr { line: s.line, kind: MirExprKind::Local(end_id), ty: Type::I64 }),
                                },
                                ty: Type::Bool,
                            };
                            let step = vec![MirStmt::Assign {
                                dst: idx_id,
                                is_decl: false,
                                expr: MirExpr {
                                    line: s.line,
                                    kind: MirExprKind::BinOp {
                                        check: Check::Runtime,
                                        op: BinOp::Add,
                                        lhs: Box::new(MirExpr { line: s.line, kind: MirExprKind::Local(idx_id), ty: Type::I64 }),
                                        rhs: Box::new(MirExpr { line: s.line, kind: MirExprKind::ConstInt(1), ty: Type::I64 }),
                                    },
                                    ty: Type::I64,
                                },
                            }];
                            self.loop_depths.push((self.arena_depth, self.scope_depth, self.lock_stack.len()));
                            self.loop_defer_depths.push(self.defer_stack.len());
                            let mut mb = vec![MirStmt::Assign {
                                dst: var_id,
                                is_decl: true,
                                expr: MirExpr {
                                    line: s.line,
                                    kind: MirExprKind::SliceGet {
                                        check: Check::Runtime,
                                        slice: Box::new(MirExpr { line: s.line, kind: MirExprKind::Local(base_id), ty: base_ty }),
                                        idx: Box::new(MirExpr { line: s.line, kind: MirExprKind::Local(idx_id), ty: Type::I64 }),
                                    },
                                    ty: elem_ty,
                                },
                            }];
                            mb.extend(self.lower_stmts(body));
                            self.loop_defer_depths.pop();
                            self.loop_depths.pop();
                            self.env = saved;
                            out.push(MirStmt::While { cond, step, body: mb });
                            continue;
                        }
                    }
                    let mut iter_m = self.lower_expr(iter);
                    self.flush_pre(&mut out);
                    if let Type::Set(inner) = &iter_m.ty {
                        let list_ty = Type::List(inner.clone());
                        iter_m = MirExpr {
                            line: s.line,
                            kind: MirExprKind::Intrinsic { name: "set_items".into(), args: vec![iter_m] },
                            ty: list_ty,
                        };
                    }
                    let elem_ty = match &iter_m.ty {
                        Type::List(inner) | Type::Table(inner) => inner.as_ref().clone(),
                        _ => Type::Unknown,
                    };
                    let iter_ty = iter_m.ty.clone();
                    let iter_id = self.alloc_temp(iter_ty.clone());
                    let len_id = self.alloc_temp(Type::I64);
                    let idx_id = self.alloc_temp(Type::I64);
                    out.push(MirStmt::Assign { dst: iter_id, is_decl: true, expr: iter_m });
                    out.push(MirStmt::Assign {
                        dst: len_id,
                        is_decl: true,
                        expr: MirExpr {
                            line: s.line,
                            kind: MirExprKind::SliceLen {
                                slice: Box::new(MirExpr { line: s.line, kind: MirExprKind::Local(iter_id), ty: iter_ty.clone() }),
                            },
                            ty: Type::I64,
                        },
                    });
                    out.push(MirStmt::Assign {
                        dst: idx_id,
                        is_decl: true,
                        expr: MirExpr { line: s.line, kind: MirExprKind::ConstInt(0), ty: Type::I64 },
                    });
                    let var_id = self.alloc_local(var.clone(), elem_ty.clone(), false, false);
                    let cond = MirExpr {
                        line: s.line,
                        kind: MirExprKind::BinOp {
                            check: Check::Runtime,
                            op: BinOp::Lt,
                            lhs: Box::new(MirExpr { line: s.line, kind: MirExprKind::Local(idx_id), ty: Type::I64 }),
                            rhs: Box::new(MirExpr { line: s.line, kind: MirExprKind::Local(len_id), ty: Type::I64 }),
                        },
                        ty: Type::Bool,
                    };
                    let step = vec![MirStmt::Assign {
                        dst: idx_id,
                        is_decl: false,
                        expr: MirExpr {
                            line: s.line,
                            kind: MirExprKind::BinOp {
                                check: Check::Runtime,
                                op: BinOp::Add,
                                lhs: Box::new(MirExpr { line: s.line, kind: MirExprKind::Local(idx_id), ty: Type::I64 }),
                                rhs: Box::new(MirExpr { line: s.line, kind: MirExprKind::ConstInt(1), ty: Type::I64 }),
                            },
                            ty: Type::I64,
                        },
                    }];
                    self.loop_depths.push((self.arena_depth, self.scope_depth, self.lock_stack.len()));
                    self.loop_defer_depths.push(self.defer_stack.len());
                    let mut mb = vec![MirStmt::Assign {
                        dst: var_id,
                        is_decl: true,
                        expr: MirExpr {
                            line: s.line,
                            kind: MirExprKind::SliceGet {
                                check: Check::Runtime,
                                slice: Box::new(MirExpr { line: s.line, kind: MirExprKind::Local(iter_id), ty: iter_ty }),
                                idx: Box::new(MirExpr { line: s.line, kind: MirExprKind::Local(idx_id), ty: Type::I64 }),
                            },
                            ty: elem_ty,
                        },
                    }];
                    mb.extend(self.lower_stmts(body));
                    self.loop_defer_depths.pop();
                    self.loop_depths.pop();
                    self.env = saved;
                    out.push(MirStmt::While { cond, step, body: mb });
                }
                StmtKind::ForRange(var, start, end, inclusive, _, body) => {
                    let saved = self.env.clone();
                    let bounds = self.load_seq(&[start, end]);
                    let start_m = bounds[0].clone();
                    let end_m = bounds[1].clone();
                    self.flush_pre(&mut out);
                    let elem_ty = if start_m.ty.is_int() {
                        start_m.ty.clone()
                    } else if end_m.ty.is_int() {
                        end_m.ty.clone()
                    } else {
                        Type::I64
                    };
                    let var_id = self.alloc_local(var.clone(), elem_ty.clone(), false, false);
                    let end_id = self.alloc_temp(elem_ty.clone());
                    out.push(MirStmt::Assign { dst: var_id, is_decl: true, expr: start_m });
                    out.push(MirStmt::Assign { dst: end_id, is_decl: true, expr: end_m });
                    let (cond, step) = if *inclusive {
                        let cont_id = self.alloc_temp(Type::Bool);
                        out.push(MirStmt::Assign {
                            dst: cont_id,
                            is_decl: true,
                            expr: MirExpr {
                                line: s.line,
                                kind: MirExprKind::BinOp {
                                    check: Check::Runtime,
                                    op: BinOp::Le,
                                    lhs: Box::new(MirExpr { line: s.line, kind: MirExprKind::Local(var_id), ty: elem_ty.clone() }),
                                    rhs: Box::new(MirExpr { line: s.line, kind: MirExprKind::Local(end_id), ty: elem_ty.clone() }),
                                },
                                ty: Type::Bool,
                            },
                        });
                        let cond = MirExpr { line: s.line, kind: MirExprKind::Local(cont_id), ty: Type::Bool };
                        let step = vec![MirStmt::If {
                            cond: MirExpr {
                                line: s.line,
                                kind: MirExprKind::BinOp {
                                    check: Check::Runtime,
                                    op: BinOp::Eq,
                                    lhs: Box::new(MirExpr { line: s.line, kind: MirExprKind::Local(var_id), ty: elem_ty.clone() }),
                                    rhs: Box::new(MirExpr { line: s.line, kind: MirExprKind::Local(end_id), ty: elem_ty.clone() }),
                                },
                                ty: Type::Bool,
                            },
                            then_body: vec![MirStmt::Assign {
                                dst: cont_id,
                                is_decl: false,
                                expr: MirExpr { line: s.line, kind: MirExprKind::ConstBool(false), ty: Type::Bool },
                            }],
                            else_body: vec![MirStmt::Assign {
                                dst: var_id,
                                is_decl: false,
                                expr: MirExpr {
                                    line: s.line,
                                    kind: MirExprKind::BinOp {
                                        check: Check::Runtime,
                                        op: BinOp::Add,
                                        lhs: Box::new(MirExpr { line: s.line, kind: MirExprKind::Local(var_id), ty: elem_ty.clone() }),
                                        rhs: Box::new(MirExpr { line: s.line, kind: MirExprKind::ConstInt(1), ty: elem_ty.clone() }),
                                    },
                                    ty: elem_ty,
                                },
                            }],
                        }];
                        (cond, step)
                    } else {
                        let cond = MirExpr {
                            line: s.line,
                            kind: MirExprKind::BinOp {
                                check: Check::Runtime,
                                op: BinOp::Lt,
                                lhs: Box::new(MirExpr { line: s.line, kind: MirExprKind::Local(var_id), ty: elem_ty.clone() }),
                                rhs: Box::new(MirExpr { line: s.line, kind: MirExprKind::Local(end_id), ty: elem_ty.clone() }),
                            },
                            ty: Type::Bool,
                        };
                        let step = vec![MirStmt::Assign {
                            dst: var_id,
                            is_decl: false,
                            expr: MirExpr {
                                line: s.line,
                                kind: MirExprKind::BinOp {
                                    check: Check::Runtime,
                                    op: BinOp::Add,
                                    lhs: Box::new(MirExpr { line: s.line, kind: MirExprKind::Local(var_id), ty: elem_ty.clone() }),
                                    rhs: Box::new(MirExpr { line: s.line, kind: MirExprKind::ConstInt(1), ty: elem_ty.clone() }),
                                },
                                ty: elem_ty,
                            },
                        }];
                        (cond, step)
                    };
                    self.loop_depths.push((self.arena_depth, self.scope_depth, self.lock_stack.len()));
                    self.loop_defer_depths.push(self.defer_stack.len());
                    let mb = self.lower_stmts(body);
                    self.loop_defer_depths.pop();
                    self.loop_depths.pop();
                    self.env = saved;
                    out.push(MirStmt::While { cond, step, body: mb });
                }
                StmtKind::Break => {
                    let loop_defer_start = self.loop_defer_depths.last().copied().unwrap_or(self.defer_stack.len());
                    self.emit_defers_from(loop_defer_start, &mut out);
                    let (arenas, scopes, locks) = self.loop_depths.last().copied().unwrap_or_default();
                    out.push(MirStmt::Break {
                        unwind_arenas: self.arena_depth.saturating_sub(arenas),
                        unwind_scopes: self.scope_depth.saturating_sub(scopes),
                        unwind_locks: self.loop_unwind_locks(locks),
                    });
                }
                StmtKind::Continue => {
                    let loop_defer_start = self.loop_defer_depths.last().copied().unwrap_or(self.defer_stack.len());
                    self.emit_defers_from(loop_defer_start, &mut out);
                    let (arenas, scopes, locks) = self.loop_depths.last().copied().unwrap_or_default();
                    out.push(MirStmt::Continue {
                        unwind_arenas: self.arena_depth.saturating_sub(arenas),
                        unwind_scopes: self.scope_depth.saturating_sub(scopes),
                        unwind_locks: self.loop_unwind_locks(locks),
                    });
                }
                StmtKind::Match(scrut, arms) => {
                    let ms = self.lower_expr(scrut);
                    self.flush_pre(&mut out);
                    let sty = ms.ty.clone();
                    let mut mir_arms = Vec::with_capacity(arms.len());
                    for arm in arms {
                        let saved = self.env.clone();
                        let pat = match &arm.pattern {
                            Pattern::Wildcard => MirPattern::Wildcard,
                            Pattern::Int(n) => MirPattern::Int(*n),
                            Pattern::Bool(b) => MirPattern::Bool(*b),
                            Pattern::Variant(_, vname, binds) => match &sty {
                                Type::Result(ok_ty, err_ty) => {
                                    if vname == "Ok" {
                                        let bid = binds.first().map(|b| self.alloc_local(b.clone(), ok_ty.as_ref().clone(), false, false));
                                        MirPattern::Ok(bid)
                                    } else {
                                        let bid = binds.first().map(|b| self.alloc_local(b.clone(), err_ty.as_ref().clone(), false, false));
                                        MirPattern::Err(bid)
                                    }
                                }
                                Type::Option(inner_ty) => {
                                    if vname == "Some" {
                                        let bid = binds.first().map(|b| self.alloc_local(b.clone(), inner_ty.as_ref().clone(), false, false));
                                        MirPattern::Some(bid)
                                    } else {
                                        MirPattern::None
                                    }
                                }
                                Type::Enum(ename) => {
                                    let ei = self.enum_index[ename.as_str()];
                                    let edef = self.enums[ename.as_str()];
                                    let (vi, vdef) = edef.variants.iter().enumerate().find(|(_, v)| v.name == *vname).unwrap();
                                    let mut bids = Vec::new();
                                    for (bname, bty) in binds.iter().zip(&vdef.fields) {
                                        bids.push(self.alloc_local(bname.clone(), bty.clone(), false, false));
                                    }
                                    MirPattern::EnumVariant { enum_idx: ei, variant_idx: vi, binds: bids }
                                }
                                _ => MirPattern::Wildcard,
                            },
                        };
                        let abody = self.lower_stmts(&arm.body);
                        self.env = saved;
                        mir_arms.push(MirMatchArm { pattern: pat, body: abody });
                        if matches!(arm.pattern, Pattern::Wildcard) {
                            break;
                        }
                    }
                    out.push(MirStmt::Match { scrutinee: ms, arms: mir_arms });
                }
                StmtKind::Block(body) => {
                    let saved = self.env.clone();
                    out.extend(self.lower_stmts(body));
                    self.env = saved;
                }
                StmtKind::ScopedLet(..) | StmtKind::Handle(..) => unreachable!("unchecked scope reached MIR"),
                StmtKind::Arena(body) => {
                    let saved = self.env.clone();
                    self.arena_depth += 1;
                    let mb = self.lower_stmts(body);
                    self.arena_depth -= 1;
                    self.env = saved;
                    out.push(MirStmt::ArenaScope { body: mb });
                }
                StmtKind::Scope(body) => {
                    let saved = self.env.clone();
                    self.scope_depth += 1;
                    let mb = self.lower_stmts(body);
                    self.scope_depth -= 1;
                    self.env = saved;
                    out.push(MirStmt::TaskScope { body: mb });
                }
                StmtKind::Lock { mutex, binding, is_mut, body } => {
                    let mm = self.lower_expr(mutex);
                    self.flush_pre(&mut out);
                    let inner_ty = match &mm.ty {
                        Type::Mutex(inner) => inner.as_ref().clone(),
                        _ => Type::Unknown,
                    };
                    let outer_ids: std::collections::HashSet<usize> = self.env.values().copied().collect();
                    let saved = self.env.clone();
                    let bind_id = self.alloc_local(binding.clone(), inner_ty, false, false);
                    self.lock_stack.push(bind_id);
                    self.lock_outer_locals.push(outer_ids);
                    let mb = self.lower_stmts(body);
                    self.lock_outer_locals.pop();
                    self.lock_stack.pop();
                    self.env = saved;
                    out.push(MirStmt::LockScope { mutex: mm, binding: bind_id, is_mut: *is_mut, body: mb });
                }
                StmtKind::Spawn(fname, args) => {
                    let refs: Vec<&Expr> = args.iter().map(|a| &a.expr).collect();
                    let margs = self.load_seq(&refs);
                    self.flush_pre(&mut out);
                    out.push(MirStmt::Spawn { func: fname.clone(), args: margs });
                }
                StmtKind::Defer(body) => {
                    let snap_env = self.env.clone();
                    self.defer_stack.last_mut().unwrap().push((body.clone(), snap_env));
                }
                StmtKind::Assert(e) => {
                    let me = self.lower_expr(e);
                    self.flush_pre(&mut out);
                    out.push(MirStmt::Assert { cond: me, line: s.line, text: e.fmt_clean() });
                }
                StmtKind::Return(opt) => {
                    if self.has_active_defers() {
                        let val = match opt {
                            Some(e) => {
                                let mut me = self.lower_expr(e);
                                self.flush_pre(&mut out);
                                if !self.lock_stack.is_empty() {
                                    me = self.maybe_deep_clone(me);
                                }
                                if me.ty == Type::Void {
                                    out.push(MirStmt::Expr(me));
                                    None
                                } else {
                                    let rty = me.ty.clone();
                                    let rtmp = self.alloc_temp(rty.clone());
                                    out.push(MirStmt::Assign { dst: rtmp, is_decl: true, expr: me });
                                    Some(MirExpr { line: s.line, kind: MirExprKind::Local(rtmp), ty: rty })
                                }
                            }
                            None => None,
                        };
                        self.emit_defers_from(0, &mut out);
                        out.push(MirStmt::Return {
                            val,
                            unwind_arenas: self.arena_depth,
                            unwind_scopes: self.scope_depth,
                            unwind_locks: self.active_unwind_locks(),
                        });
                    } else {
                        let val = opt.as_ref().map(|e| {
                            let me = self.lower_expr(e);
                            if !self.lock_stack.is_empty() {
                                self.maybe_deep_clone(me)
                            } else {
                                me
                            }
                        });
                        self.flush_pre(&mut out);
                        out.push(MirStmt::Return {
                            val,
                            unwind_arenas: self.arena_depth,
                            unwind_scopes: self.scope_depth,
                            unwind_locks: self.active_unwind_locks(),
                        });
                    }
                }
                StmtKind::Expr(e) => {
                    let me = self.lower_expr(e);
                    self.flush_pre(&mut out);
                    out.push(MirStmt::Expr(me));
                }
            }
            if ends_block(&out) {
                break;
            }
        }
        let frame = self.defer_stack.pop().unwrap_or_default();
        if !ends_block(&out) && !frame.is_empty() {
            let saved_env = self.env.clone();
            let saved_pre = std::mem::take(&mut self.pending_pre);
            let saved_defers = std::mem::take(&mut self.defer_stack);
            let saved_loop_depths = std::mem::take(&mut self.loop_defer_depths);
            for (defer_stmts, snap_env) in frame.into_iter().rev() {
                self.env = snap_env;
                let lowered = self.lower_stmts(&defer_stmts);
                out.extend(lowered);
            }
            self.env = saved_env;
            self.pending_pre = saved_pre;
            self.defer_stack = saved_defers;
            self.loop_defer_depths = saved_loop_depths;
        }
        out
    }

    fn lower_callback(&mut self, cb: &Expr, elem_ty: &Type) -> MirExpr {
        match &cb.kind {
            ExprKind::Var(fname) if self.funcs.contains_key(fname) => {
                let ret = self.funcs[fname].ret.clone();
                let ty = self.lower_ty(&ret);
                MirExpr {
                    line: cb.line,
                    kind: MirExprKind::FnRef(fname.clone()),
                    ty,
                }
            }
            ExprKind::Lambda(params, body) => {
                let mut free_names = Vec::new();
                let mut bound = std::collections::HashSet::new();
                for p in params {
                    bound.insert(p.clone());
                }
                collect_free_vars(body, &bound, &self.env, &mut free_names);
                let mut captures = Vec::new();
                let mut sub = LowerCtx::new(
                    self.structs,
                    self.enums,
                    self.enum_index,
                    self.funcs,
                    self.type_info,
                    self.tuple_structs,
                    self.tuple_order,
                    self.inv_helpers,
                    self.inv_helper_names,
                    Type::Void,
                    false,
                    self.facts,
                    self.current_func.clone(),
                );
                for cname in &free_names {
                    let outer_id = self.env[cname];
                    let cty = self.locals[outer_id].ty.clone();
                    captures.push((outer_id, cty.clone()));
                    sub.alloc_local(cname.clone(), cty, true, false);
                }
                sub.alloc_local(params[0].clone(), elem_ty.clone(), true, false);
                let body_m = sub.lower_expr(body);
                let pre = std::mem::take(&mut sub.pending_pre);
                let ret_ty = body_m.ty.clone();
                MirExpr {
                    line: cb.line,
                    kind: MirExprKind::Lambda {
                        captures,
                        locals: sub.locals,
                        pre,
                        body: Box::new(body_m),
                    },
                    ty: ret_ty,
                }
            }
            _ => self.lower_expr(cb),
        }
    }

    fn lower_expr(&mut self, expr: &Expr) -> MirExpr {
        let ty = self.lower_ty(self.type_info.expr_type(expr.id));
        match &expr.kind {
            ExprKind::Int(n) => MirExpr {
                line: expr.line,
                kind: MirExprKind::ConstInt(*n),
                ty: if ty.is_int() { ty } else { Type::I64 },
            },
            ExprKind::Float(x) => MirExpr {
                line: expr.line,
                kind: MirExprKind::ConstFloat(*x),
                ty: if ty.is_float() { ty } else { Type::F64 },
            },
            ExprKind::Bool(b) => MirExpr { line: expr.line, kind: MirExprKind::ConstBool(*b), ty: Type::Bool },
            ExprKind::Str(s) | ExprKind::RawStr(s, _) => MirExpr { line: expr.line, kind: MirExprKind::ConstStr(s.clone()), ty: Type::Str },
            ExprKind::Interp(parts) => {
                let refs: Vec<&Expr> = parts
                    .iter()
                    .filter_map(|p| match p {
                        InterpPart::Expr(e) => Some(e),
                        InterpPart::Text(_) => None,
                    })
                    .collect();
                let mut lowered = self.load_seq(&refs).into_iter();
                let mut mparts = Vec::with_capacity(parts.len());
                for p in parts {
                    match p {
                        InterpPart::Text(t) => mparts.push(MirExpr {
                            line: expr.line,
                            kind: MirExprKind::ConstStr(t.clone()),
                            ty: Type::Str,
                        }),
                        InterpPart::Expr(_) => mparts.push(lowered.next().unwrap()),
                    }
                }
                MirExpr { line: expr.line, kind: MirExprKind::Interp(mparts), ty: Type::Str }
            }
            ExprKind::Var(name) => {
                if let Some(&id) = self.env.get(name) {
                    let vty = if ty != Type::Unknown { ty } else { self.locals[id].ty.clone() };
                    return MirExpr { line: expr.line, kind: MirExprKind::Local(id), ty: vty };
                }
                if name == "None" {
                    return MirExpr {
                        line: expr.line,
                        kind: MirExprKind::ConstructWrapper { kind: WrapperKind::None, payload: None },
                        ty,
                    };
                }
                if let Some((ei, vi)) = self.find_unique_variant(name) {
                    return MirExpr {
                        line: expr.line,
                        kind: MirExprKind::ConstructEnum { enum_idx: ei, variant_idx: vi, fields: Vec::new() },
                        ty,
                    };
                }
                if self.funcs.contains_key(name) {
                    return MirExpr { line: expr.line, kind: MirExprKind::FnRef(name.clone()), ty };
                }
                panic!("unbound var in MIR lowering: {name}");
            }
            ExprKind::Field(base, field) => {
                if let ExprKind::Var(ename) = &base.kind {
                    if ename == "Option" && field == "None" {
                        return MirExpr {
                            line: expr.line,
                            kind: MirExprKind::ConstructWrapper { kind: WrapperKind::None, payload: None },
                            ty,
                        };
                    }
                    if !self.env.contains_key(ename) {
                        if let Some(&ei) = self.enum_index.get(ename.as_str()) {
                            let edef = self.enums[ename.as_str()];
                            let (vi, _) = edef.variants.iter().enumerate().find(|(_, v)| v.name == *field).unwrap();
                            return MirExpr {
                                line: expr.line,
                                kind: MirExprKind::ConstructEnum { enum_idx: ei, variant_idx: vi, fields: Vec::new() },
                                ty: Type::Enum(ename.clone()),
                            };
                        }
                    }
                }
                let mb = self.lower_expr(base);
                if matches!(mb.ty, Type::Id(_)) {
                    if field == "index" {
                        return MirExpr { line: expr.line, kind: MirExprKind::IdIndex { id: Box::new(mb) }, ty: Type::I64 };
                    }
                    if field == "gen" {
                        return MirExpr { line: expr.line, kind: MirExprKind::IdGen { id: Box::new(mb) }, ty: Type::I64 };
                    }
                }
                let Type::Struct(sname) = &mb.ty else {
                    let Type::ArenaRef(inner) = &mb.ty else {
                        panic!("field access on non-struct: {:?}", mb.ty)
                    };
                    let Type::Struct(sname) = inner.as_ref() else {
                        panic!("field access on non-struct: {:?}", mb.ty)
                    };
                    let sname = sname.clone();
                    let (field_idx, fty) = self.field_index(&sname, field);
                    return MirExpr {
                        line: expr.line,
                        kind: MirExprKind::FieldGet {
                            base: Box::new(mb),
                            field_idx,
                            field_name: field.clone(),
                        },
                        ty: fty,
                    };
                };
                let sname = sname.clone();
                let (field_idx, fty) = self.field_index(&sname, field);
                MirExpr {
                    line: expr.line,
                    kind: MirExprKind::FieldGet {
                        base: Box::new(mb),
                        field_idx,
                        field_name: field.clone(),
                    },
                    ty: fty,
                }
            }
            ExprKind::Index(base, idx) => {
                let mb = self.lower_expr(base);
                if matches!(self.type_info.text_ops.get(&base.id), Some(crate::check::TextOp::FirstPart)) {
                    return mb;
                }
                let mb = if crate::mir_opt::may_mutate_local(&mb) {
                    self.spill_val(mb)
                } else {
                    mb
                };
                let mark = self.pending_pre.len();
                let mi = self.lower_expr(idx);
                let mb = self.guard_head_for(mb, mark, &mi);
                let check = self.site_check(expr.id, expr.line, ProofOp::SliceGet, Some((64, true)));
                MirExpr {
                    line: expr.line,
                    kind: MirExprKind::SliceGet { check, slice: Box::new(mb), idx: Box::new(mi) },
                    ty,
                }
            }
            ExprKind::Slice(base, start, end) => {
                let mb = self.lower_expr(base);
                let is_str = mb.ty == Type::Str;
                let bty = mb.ty.clone();
                let (base_expr, start_expr, end_expr) = match end {
                    Some(e) => {
                        let base_expr = if crate::mir_opt::may_mutate_local(&mb) {
                            self.spill_val(mb)
                        } else {
                            mb
                        };
                        let m0 = self.pending_pre.len();
                        let s_raw = match start {
                            Some(s) => self.lower_expr(s),
                            None => MirExpr { line: expr.line, kind: MirExprKind::ConstInt(0), ty: Type::I64 },
                        };
                        let base_expr = self.guard_head_for(base_expr, m0, &s_raw);
                        let start_expr = if crate::mir_opt::may_mutate_local(&s_raw) {
                            self.spill_val(s_raw)
                        } else {
                            s_raw
                        };
                        let m1 = self.pending_pre.len();
                        let e_expr = self.lower_expr(e);
                        let (base_expr, start_expr) = if self.pending_pre.len() > m1
                            || crate::mir_opt::may_mutate_local(&e_expr)
                        {
                            let e_tail = self.pending_pre.split_off(m1);
                            let b_spilled = self.spill_val(base_expr);
                            let s_spilled = self.spill_val(start_expr);
                            self.pending_pre.extend(e_tail);
                            (b_spilled, s_spilled)
                        } else {
                            (base_expr, start_expr)
                        };
                        (base_expr, start_expr, e_expr)
                    }
                    None => {
                        let tmp = self.alloc_temp(bty.clone());
                        self.pending_pre.push(MirStmt::Assign { dst: tmp, is_decl: true, expr: mb });
                        let b_local = MirExpr { line: expr.line, kind: MirExprKind::Local(tmp), ty: bty.clone() };
                        let s_expr = match start {
                            Some(s) => self.lower_expr(s),
                            None => MirExpr { line: expr.line, kind: MirExprKind::ConstInt(0), ty: Type::I64 },
                        };
                        let e_expr = MirExpr {
                            line: expr.line,
                            kind: MirExprKind::SliceLen { slice: Box::new(b_local.clone()) },
                            ty: Type::I64,
                        };
                        (b_local, s_expr, e_expr)
                    }
                };
                let name = if is_str { "str_slice" } else { "list_slice" };
                MirExpr {
                    line: expr.line,
                    kind: MirExprKind::Intrinsic { name: name.into(), args: vec![base_expr, start_expr, end_expr] },
                    ty,
                }
            }
            ExprKind::Unary(op, inner) => {
                if *op == UnOp::Neg {
                    if let ExprKind::Int(n) = inner.kind {
                        return MirExpr {
                            line: expr.line,
                            kind: MirExprKind::ConstInt(-n),
                            ty: if ty.is_int() { ty } else { Type::I64 },
                        };
                    }
                }
                let mi = self.lower_expr(inner);
                MirExpr {
                    line: expr.line,
                    kind: MirExprKind::UnaryOp { op: *op, expr: Box::new(mi) },
                    ty,
                }
            }
            ExprKind::Binary(op, l, r) => {
                if ty.is_simd() && matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul) {
                    let ml = self.lower_expr(l);
                    let mark = self.pending_pre.len();
                    let mr = self.lower_expr(r);
                    let ml = self.guard_head_for(ml, mark, &mr);
                    let name = match op {
                        BinOp::Add => "simd_add",
                        BinOp::Sub => "simd_sub",
                        _ => "simd_mul",
                    };
                    return MirExpr {
                        line: expr.line,
                        kind: MirExprKind::Intrinsic { name: name.into(), args: vec![ml, mr] },
                        ty,
                    };
                }
                if matches!(op, BinOp::And | BinOp::Or | BinOp::Implies) {
                    let ml = self.lower_expr(l);
                    let saved_pre = std::mem::take(&mut self.pending_pre);
                    let mr = self.lower_expr(r);
                    let r_stmts = std::mem::replace(&mut self.pending_pre, saved_pre);
                    if !r_stmts.is_empty() {
                        return self.lower_short_circuit_binary(*op, ml, mr, r_stmts, expr.line);
                    }
                    return MirExpr {
                        line: expr.line,
                        kind: MirExprKind::BinOp { check: Check::Runtime, op: *op, lhs: Box::new(ml), rhs: Box::new(mr) },
                        ty: Type::Bool,
                    };
                }
                let ml = self.lower_expr(l);
                let ml = if crate::mir_opt::may_mutate_local(&ml) {
                    self.spill_val(ml)
                } else {
                    ml
                };
                let mark = self.pending_pre.len();
                let mr = self.lower_expr(r);
                let ml = self.guard_head_for(ml, mark, &mr);
                let (ml, mr) = if ml.ty == Type::Str && matches!(op, BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge) {
                    let kind = MirExprKind::Intrinsic { name: "str_compare".into(), args: vec![ml, mr] };
                    (MirExpr { line: expr.line, kind, ty: Type::I64 }, MirExpr { line: expr.line, kind: MirExprKind::ConstInt(0), ty: Type::I64 })
                } else {
                    (ml, mr)
                };
                let check = self.binop_check(expr.id, expr.line, *op, &ty);
                MirExpr {
                    line: expr.line,
                    kind: MirExprKind::BinOp { check, op: *op, lhs: Box::new(ml), rhs: Box::new(mr) },
                    ty,
                }
            }
            ExprKind::StructLit(name, _, given) => self.lower_struct_lit_expr(name, given, expr.line),
            ExprKind::TypeRef(_, _) => MirExpr { line: expr.line, kind: MirExprKind::ConstInt(0), ty: Type::Unknown },
            ExprKind::ListLit(items, repeat) => {
                if repeat.is_some() {
                    let value = self.lower_expr(&items[0]);
                    return MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "array_repeat".into(), args: vec![value] }, ty };
                }
                let refs: Vec<&Expr> = items.iter().collect();
                let mitems = self.load_seq(&refs);
                MirExpr { line: expr.line, kind: MirExprKind::ListLit(mitems), ty }
            }
            ExprKind::TupleLit(items) => {
                let refs: Vec<&Expr> = items.iter().collect();
                let mitems: Vec<MirExpr> = self.load_seq(&refs);
                let tup_ty = if matches!(ty, Type::Struct(_)) {
                    ty
                } else {
                    let elem_tys: Vec<Type> = mitems.iter().map(|m| m.ty.clone()).collect();
                    self.lower_ty(&Type::Tuple(elem_tys))
                };
                let Type::Struct(sname) = tup_ty.clone() else { unreachable!() };
                MirExpr {
                    line: expr.line,
                    kind: MirExprKind::Construct { struct_name: sname, fields: mitems },
                    ty: tup_ty,
                }
            }
            ExprKind::MapLit(entries) => {
                let mut refs: Vec<&Expr> = Vec::with_capacity(entries.len() * 2);
                for (k, v) in entries {
                    refs.push(k);
                    refs.push(v);
                }
                let vals = self.load_seq(&refs);
                let mentries: Vec<(MirExpr, MirExpr)> = vals
                    .chunks_exact(2)
                    .map(|c| (c[0].clone(), c[1].clone()))
                    .collect();
                MirExpr { line: expr.line, kind: MirExprKind::MapLit(mentries), ty }
            }
            ExprKind::Lambda(_, _) => {
                MirExpr { line: expr.line, kind: MirExprKind::ConstInt(0), ty: Type::Unknown }
            }
            ExprKind::Old(inner) => self.lower_expr(inner),
            ExprKind::Quantifier { is_forall, var, start, end, inclusive, body } => {
                let bounds = self.load_seq(&[start, end]);
                let start_m = bounds[0].clone();
                let end_m = bounds[1].clone();
                let elem_ty = if start_m.ty.is_int() {
                    start_m.ty.clone()
                } else if end_m.ty.is_int() {
                    end_m.ty.clone()
                } else {
                    Type::I64
                };
                let res_id = self.alloc_temp(Type::Bool);
                self.pending_pre.push(MirStmt::Assign {
                    dst: res_id,
                    is_decl: true,
                    expr: MirExpr { line: expr.line, kind: MirExprKind::ConstBool(*is_forall), ty: Type::Bool },
                });
                let saved_env = self.env.clone();
                let var_id = self.alloc_local(var.clone(), elem_ty.clone(), false, false);
                let end_id = self.alloc_temp(elem_ty.clone());
                self.pending_pre.push(MirStmt::Assign { dst: var_id, is_decl: true, expr: start_m });
                self.pending_pre.push(MirStmt::Assign { dst: end_id, is_decl: true, expr: end_m });
                let (cond, step) = if *inclusive {
                    let cont_id = self.alloc_temp(Type::Bool);
                    self.pending_pre.push(MirStmt::Assign {
                        dst: cont_id,
                        is_decl: true,
                        expr: MirExpr {
                            line: expr.line,
                            kind: MirExprKind::BinOp {
                                check: Check::Runtime,
                                op: BinOp::Le,
                                lhs: Box::new(MirExpr { line: expr.line, kind: MirExprKind::Local(var_id), ty: elem_ty.clone() }),
                                rhs: Box::new(MirExpr { line: expr.line, kind: MirExprKind::Local(end_id), ty: elem_ty.clone() }),
                            },
                            ty: Type::Bool,
                        },
                    });
                    let cond = MirExpr { line: expr.line, kind: MirExprKind::Local(cont_id), ty: Type::Bool };
                    let step = vec![MirStmt::If {
                        cond: MirExpr {
                            line: expr.line,
                            kind: MirExprKind::BinOp {
                                check: Check::Runtime,
                                op: BinOp::Eq,
                                lhs: Box::new(MirExpr { line: expr.line, kind: MirExprKind::Local(var_id), ty: elem_ty.clone() }),
                                rhs: Box::new(MirExpr { line: expr.line, kind: MirExprKind::Local(end_id), ty: elem_ty.clone() }),
                            },
                            ty: Type::Bool,
                        },
                        then_body: vec![MirStmt::Assign {
                            dst: cont_id,
                            is_decl: false,
                            expr: MirExpr { line: expr.line, kind: MirExprKind::ConstBool(false), ty: Type::Bool },
                        }],
                        else_body: vec![MirStmt::Assign {
                            dst: var_id,
                            is_decl: false,
                            expr: MirExpr {
                                line: expr.line,
                                kind: MirExprKind::BinOp {
                                    check: Check::Runtime,
                                    op: BinOp::Add,
                                    lhs: Box::new(MirExpr { line: expr.line, kind: MirExprKind::Local(var_id), ty: elem_ty.clone() }),
                                    rhs: Box::new(MirExpr { line: expr.line, kind: MirExprKind::ConstInt(1), ty: elem_ty.clone() }),
                                },
                                ty: elem_ty,
                            },
                        }],
                    }];
                    (cond, step)
                } else {
                    let cond = MirExpr {
                        line: expr.line,
                        kind: MirExprKind::BinOp {
                            check: Check::Runtime,
                            op: BinOp::Lt,
                            lhs: Box::new(MirExpr { line: expr.line, kind: MirExprKind::Local(var_id), ty: elem_ty.clone() }),
                            rhs: Box::new(MirExpr { line: expr.line, kind: MirExprKind::Local(end_id), ty: elem_ty.clone() }),
                        },
                        ty: Type::Bool,
                    };
                    let step = vec![MirStmt::Assign {
                        dst: var_id,
                        is_decl: false,
                        expr: MirExpr {
                            line: expr.line,
                            kind: MirExprKind::BinOp {
                                check: Check::Runtime,
                                op: BinOp::Add,
                                lhs: Box::new(MirExpr { line: expr.line, kind: MirExprKind::Local(var_id), ty: elem_ty.clone() }),
                                rhs: Box::new(MirExpr { line: expr.line, kind: MirExprKind::ConstInt(1), ty: elem_ty.clone() }),
                            },
                            ty: elem_ty,
                        },
                    }];
                    (cond, step)
                };
                let saved_pre = std::mem::take(&mut self.pending_pre);
                let bm = self.lower_expr(body);
                let mut mb = std::mem::replace(&mut self.pending_pre, saved_pre);
                let stop_cond = if *is_forall {
                    MirExpr {
                        line: expr.line,
                        kind: MirExprKind::UnaryOp { op: UnOp::Not, expr: Box::new(bm) },
                        ty: Type::Bool,
                    }
                } else {
                    bm
                };
                mb.push(MirStmt::If {
                    cond: stop_cond,
                    then_body: vec![
                        MirStmt::Assign {
                            dst: res_id,
                            is_decl: false,
                            expr: MirExpr { line: expr.line, kind: MirExprKind::ConstBool(!*is_forall), ty: Type::Bool },
                        },
                        MirStmt::Break { unwind_arenas: 0, unwind_scopes: 0, unwind_locks: Vec::new() },
                    ],
                    else_body: Vec::new(),
                });
                self.env = saved_env;
                self.pending_pre.push(MirStmt::While { cond, step, body: mb });
                MirExpr { line: expr.line, kind: MirExprKind::Local(res_id), ty: Type::Bool }
            }
            ExprKind::Try(inner) => {
                let mut mi = self.lower_expr(inner);
                if !self.lock_stack.is_empty()
                    && matches!(&mi.ty, Type::Result(_, err_ty) if self.ty_has_mut_collection(err_ty))
                {
                    mi = self.maybe_deep_clone(mi);
                }
                if self.has_active_defers() {
                    let res_ty = mi.ty.clone();
                    let res_id = self.alloc_temp(res_ty.clone());
                    self.pending_pre.push(MirStmt::Assign { dst: res_id, is_decl: true, expr: mi });
                    let mut err_body = Vec::new();
                    self.emit_defers_from(0, &mut err_body);
                    let is_res = matches!(res_ty, Type::Result(..));
                    if self.in_test {
                        err_body.push(MirStmt::Return {
                            val: Some(MirExpr { line: expr.line, kind: MirExprKind::Local(res_id), ty: res_ty.clone() }),
                            unwind_arenas: self.arena_depth,
                            unwind_scopes: self.scope_depth,
                            unwind_locks: self.active_unwind_locks(),
                        });
                    } else if let Type::Result(_, err_ty) = &res_ty {
                        let err_bind = self.alloc_temp(err_ty.as_ref().clone());
                        let err_ret = MirExpr {
                            line: expr.line,
                            kind: MirExprKind::ConstructWrapper {
                                kind: WrapperKind::Err,
                                payload: Some(Box::new(MirExpr {
                                    line: expr.line,
                                    kind: MirExprKind::Local(err_bind),
                                    ty: err_ty.as_ref().clone(),
                                })),
                            },
                            ty: self.ret_ty.clone(),
                        };
                        err_body.push(MirStmt::Match {
                            scrutinee: MirExpr { line: expr.line, kind: MirExprKind::Local(res_id), ty: res_ty.clone() },
                            arms: vec![
                                MirMatchArm {
                                    pattern: MirPattern::Err(Some(err_bind)),
                                    body: vec![MirStmt::Return {
                                        val: Some(err_ret),
                                        unwind_arenas: self.arena_depth,
                                        unwind_scopes: self.scope_depth,
                                        unwind_locks: self.active_unwind_locks(),
                                    }],
                                },
                                MirMatchArm { pattern: MirPattern::Wildcard, body: Vec::new() },
                            ],
                        });
                    } else {
                        err_body.push(MirStmt::Return {
                            val: Some(MirExpr {
                                line: expr.line,
                                kind: MirExprKind::ConstructWrapper { kind: WrapperKind::None, payload: None },
                                ty: self.ret_ty.clone(),
                            }),
                            unwind_arenas: self.arena_depth,
                            unwind_scopes: self.scope_depth,
                            unwind_locks: self.active_unwind_locks(),
                        });
                    }
                    self.pending_pre.push(MirStmt::If {
                        cond: MirExpr {
                            line: expr.line,
                            kind: MirExprKind::Intrinsic {
                                name: if is_res { "is_err".into() } else { "is_none".into() },
                                args: vec![MirExpr { line: expr.line, kind: MirExprKind::Local(res_id), ty: res_ty.clone() }],
                            },
                            ty: Type::Bool,
                        },
                        then_body: err_body,
                        else_body: Vec::new(),
                    });
                    return MirExpr {
                        line: expr.line,
                        kind: MirExprKind::Try {
                            expr: Box::new(MirExpr { line: expr.line, kind: MirExprKind::Local(res_id), ty: res_ty }),
                            check: Check::Runtime,
                            unwind_arenas: self.arena_depth,
                            unwind_scopes: self.scope_depth,
                            unwind_locks: self.active_unwind_locks(),
                        },
                        ty,
                    };
                }
                MirExpr {
                    line: expr.line,
                    kind: MirExprKind::Try {
                        expr: Box::new(mi),
                        check: Check::Runtime,
                        unwind_arenas: self.arena_depth,
                        unwind_scopes: self.scope_depth,
                        unwind_locks: self.active_unwind_locks(),
                    },
                    ty,
                }
            }
            ExprKind::If(cond, then_e, else_opt) => {
                let mc = self.lower_expr(cond);
                let saved_pre = std::mem::take(&mut self.pending_pre);
                let mt = self.lower_expr(then_e);
                let mut then_pre = std::mem::take(&mut self.pending_pre);
                let me = self.lower_expr(else_opt.as_ref().expect("if expr must have else"));
                let mut else_pre = std::mem::replace(&mut self.pending_pre, saved_pre);
                if then_pre.is_empty() && else_pre.is_empty() {
                    MirExpr {
                        line: expr.line,
                        kind: MirExprKind::If {
                            cond: Box::new(mc),
                            then_expr: Box::new(mt),
                            else_expr: Box::new(me),
                        },
                        ty,
                    }
                } else if ty == Type::Void {
                    then_pre.push(MirStmt::Expr(mt));
                    else_pre.push(MirStmt::Expr(me));
                    self.pending_pre.push(MirStmt::If {
                        cond: mc,
                        then_body: then_pre,
                        else_body: else_pre,
                    });
                    MirExpr { line: expr.line, kind: MirExprKind::ConstInt(0), ty: Type::Void }
                } else {
                    let dst = self.alloc_temp(ty.clone());
                    self.pending_pre.push(MirStmt::Assign {
                        dst,
                        is_decl: true,
                        expr: MirExpr { line: expr.line, kind: MirExprKind::Zero, ty: ty.clone() },
                    });
                    then_pre.push(MirStmt::Assign { dst, is_decl: false, expr: mt });
                    else_pre.push(MirStmt::Assign { dst, is_decl: false, expr: me });
                    self.pending_pre.push(MirStmt::If {
                        cond: mc,
                        then_body: then_pre,
                        else_body: else_pre,
                    });
                    MirExpr { line: expr.line, kind: MirExprKind::Local(dst), ty }
                }
            }
            ExprKind::Match(scrut, arms) => self.lower_match_expr(scrut, arms, ty, expr.line),
            ExprKind::Lock { mutex, binding, is_mut, stmts, value } => {
                self.lower_lock_expr(mutex, binding, *is_mut, stmts, value.as_deref(), ty, expr.line)
            }
            ExprKind::Pipe(lhs, rhs) => {
                let (name, targs, args) = match &rhs.kind {
                    ExprKind::Call(n, ta, a) => (n.clone(), ta.clone(), a.clone()),
                    ExprKind::Var(n) => (n.clone(), Vec::new(), Vec::new()),
                    _ => panic!("invalid pipe target in MIR lowering"),
                };
                if self.type_info.pipe_as_method.contains(&expr.id) {
                    let method_expr = Expr { id: expr.id, kind: ExprKind::MethodCall(lhs.clone(), name, args), line: expr.line };
                    self.lower_expr(&method_expr)
                } else {
                    let mut full_args = Vec::with_capacity(args.len() + 1);
                    full_args.push(CallArg { is_move: false, is_mut: false, expr: (**lhs).clone() });
                    full_args.extend(args);
                    let call_expr = Expr { id: expr.id, kind: ExprKind::Call(name, targs, full_args), line: expr.line };
                    self.lower_expr(&call_expr)
                }
            }
            ExprKind::MethodCall(base, method, args) => self.lower_method_call_expr(expr, base, method, args, ty),
            ExprKind::Call(name, _, args) => self.lower_call_expr(expr, name, args, ty),
        }
    }

    #[inline(never)]
    fn lower_method_call_expr(&mut self, expr: &Expr, base: &Expr, method: &String, args: &[CallArg], ty: Type) -> MirExpr {
                if let Some(&op) = self.type_info.text_ops.get(&expr.id) {
                    return self.text_method(op, base, args, ty, expr.line);
                }
                if let Some(res) = self.type_info.method_targets.get(&expr.id) {
                    let callee = self.funcs[&res.func_name];
                    let mut margs = Vec::with_capacity(args.len() + usize::from(res.has_self));
                    let param_offset = if res.has_self {
                        let p0_mut = callee.params.first().is_some_and(|p| p.is_mut);
                        let receiver = self.lower_call_arg(base, p0_mut, &mut margs);
                        margs.push(receiver);
                        1
                    } else {
                        0
                    };
                    for (a, p) in args.iter().zip(callee.params.iter().skip(param_offset)) {
                        let ma = self.lower_call_arg(&a.expr, p.is_mut, &mut margs);
                        margs.push(ma);
                    }
                    return MirExpr {
                        line: expr.line,
                        kind: MirExprKind::Call { func: res.func_name.clone(), args: margs },
                        ty,
                    };
                }
                if let ExprKind::TypeRef(tname, targs) = &base.kind {
                    if tname == "Mutex" && method == "new" {
                        let raw_val = self.lower_expr(&args[0].expr);
                        let val_m = self.maybe_deep_clone(raw_val);
                        let elem_ty = match &ty {
                            Type::Mutex(inner) if **inner != Type::Unknown => inner.as_ref().clone(),
                            _ => val_m.ty.clone(),
                        };
                        return MirExpr {
                            line: expr.line,
                            kind: MirExprKind::Intrinsic { name: "mutex_new".into(), args: vec![val_m] },
                            ty: Type::Mutex(Box::new(elem_ty)),
                        };
                    }
                    if tname == "Pool" && method == "new" {
                        let cap_m = self.lower_expr(&args[0].expr);
                        let raw_elem = targs.first().cloned().unwrap_or(Type::I64);
                        let elem_ty = self.lower_ty(&raw_elem);
                        return MirExpr {
                            line: expr.line,
                            kind: MirExprKind::PoolNew { cap: Box::new(cap_m), elem_ty: elem_ty.clone() },
                            ty: Type::Pool(Box::new(elem_ty)),
                        };
                    }
                    if tname == "Set" && method == "new" {
                        let raw_elem = targs.first().cloned().unwrap_or(Type::I64);
                        let elem_ty = self.lower_ty(&raw_elem);
                        return MirExpr {
                            line: expr.line,
                            kind: MirExprKind::Intrinsic { name: "set_new".into(), args: Vec::new() },
                            ty: Type::Set(Box::new(elem_ty)),
                        };
                    }
                    if tname == "Table" && method == "new" {
                        let raw_elem = targs.first().cloned().unwrap_or(Type::I64);
                        let elem_ty = self.lower_ty(&raw_elem);
                        return MirExpr {
                            line: expr.line,
                            kind: MirExprKind::Intrinsic { name: "table_new".into(), args: Vec::new() },
                            ty: Type::Table(Box::new(elem_ty)),
                        };
                    }
                }
                if let ExprKind::Var(ename) = &base.kind {
                    if ename == "Mutex" && method == "new" {
                        let raw_val = self.lower_expr(&args[0].expr);
                        let val_m = self.maybe_deep_clone(raw_val);
                        let elem_ty = match &ty {
                            Type::Mutex(inner) if **inner != Type::Unknown => inner.as_ref().clone(),
                            _ => val_m.ty.clone(),
                        };
                        return MirExpr {
                            line: expr.line,
                            kind: MirExprKind::Intrinsic { name: "mutex_new".into(), args: vec![val_m] },
                            ty: Type::Mutex(Box::new(elem_ty)),
                        };
                    }
                    if ename == "Pool" && method == "new" {
                        let cap_m = self.lower_expr(&args[0].expr);
                        let elem_ty = match &ty {
                            Type::Pool(inner) if **inner != Type::Unknown => inner.as_ref().clone(),
                            _ => Type::I64,
                        };
                        return MirExpr {
                            line: expr.line,
                            kind: MirExprKind::PoolNew { cap: Box::new(cap_m), elem_ty: elem_ty.clone() },
                            ty: Type::Pool(Box::new(elem_ty)),
                        };
                    }
                    if ename == "arena" && method == "list" {
                        let cap_m = self.lower_expr(&args[0].expr);
                        let elem_ty = match &ty {
                            Type::List(inner) if **inner != Type::Unknown => inner.as_ref().clone(),
                            _ => Type::I64,
                        };
                        return MirExpr {
                            line: expr.line,
                            kind: MirExprKind::Intrinsic { name: "arena_list".into(), args: vec![cap_m] },
                            ty: Type::List(Box::new(elem_ty)),
                        };
                    }
                    if ename == "arena" && method == "alloc" && args.len() == 1 {
                        let v_m = self.lower_expr(&args[0].expr);
                        let v_ty = match &ty {
                            Type::ArenaRef(inner) if **inner != Type::Unknown => inner.as_ref().clone(),
                            _ => v_m.ty.clone(),
                        };
                        return MirExpr {
                            line: expr.line,
                            kind: MirExprKind::Intrinsic { name: "arena_object".into(), args: vec![v_m] },
                            ty: Type::ArenaRef(Box::new(v_ty)),
                        };
                    }
                    if ename == "arena" && (method == "slice" || method == "alloc") {
                        let av = self.load_seq(&[&args[0].expr, &args[1].expr]);
                        let len_m = av[0].clone();
                        let init_m = av[1].clone();
                        let elem_ty = match &ty {
                            Type::List(inner) if **inner != Type::Unknown => inner.as_ref().clone(),
                            _ => init_m.ty.clone(),
                        };
                        return MirExpr {
                            line: expr.line,
                            kind: MirExprKind::SliceAlloc {
                                len: Box::new(len_m),
                                init: Box::new(init_m),
                                elem_ty: elem_ty.clone(),
                            },
                            ty: Type::List(Box::new(elem_ty)),
                        };
                    }
                    if ename == "Map" && method == "new" {
                        return MirExpr {
                            line: expr.line,
                            kind: MirExprKind::Intrinsic { name: "map_new".into(), args: Vec::new() },
                            ty,
                        };
                    }
                    if ename == "Set" && method == "new" {
                        return MirExpr {
                            line: expr.line,
                            kind: MirExprKind::Intrinsic { name: "set_new".into(), args: Vec::new() },
                            ty,
                        };
                    }
                    if ename == "Table" && method == "new" && !self.structs.contains_key("Table") {
                        return MirExpr {
                            line: expr.line,
                            kind: MirExprKind::Intrinsic { name: "table_new".into(), args: Vec::new() },
                            ty,
                        };
                    }
                    if ename == "StrBuf" && method == "new" {
                        let cap_m = self.lower_expr(&args[0].expr);
                        return MirExpr {
                            line: expr.line,
                            kind: MirExprKind::Intrinsic { name: "strbuf_new".into(), args: vec![cap_m] },
                            ty: Type::StrBuf,
                        };
                    }
                    if ename == "Result" {
                        let kind = if method == "Ok" { WrapperKind::Ok } else { WrapperKind::Err };
                        let payload = args.first().map(|a| Box::new(self.lower_expr(&a.expr)));
                        return MirExpr { line: expr.line, kind: MirExprKind::ConstructWrapper { kind, payload }, ty };
                    }
                    if ename == "Option" {
                        let (kind, payload) = if method == "Some" {
                            (WrapperKind::Some, Some(Box::new(self.lower_expr(&args[0].expr))))
                        } else {
                            (WrapperKind::None, None)
                        };
                        return MirExpr { line: expr.line, kind: MirExprKind::ConstructWrapper { kind, payload }, ty };
                    }
                    if !self.env.contains_key(ename) {
                        if let Some(&ei) = self.enum_index.get(ename.as_str()) {
                            let edef = self.enums[ename.as_str()];
                            let (vi, _) = edef.variants.iter().enumerate().find(|(_, v)| v.name == *method).unwrap();
                            let refs: Vec<&Expr> = args.iter().map(|a| &a.expr).collect();
                            let fields = self.load_seq(&refs);
                            return MirExpr {
                                line: expr.line,
                                kind: MirExprKind::ConstructEnum { enum_idx: ei, variant_idx: vi, fields },
                                ty: Type::Enum(ename.clone()),
                            };
                        }
                    }
                }
                if let Some(_kind) = match &base.kind {
                    ExprKind::Var(n) => SimdKind::from_name(n),
                    ExprKind::TypeRef(n, _) => SimdKind::from_name(n),
                    _ => None,
                } && !matches!(&base.kind, ExprKind::Var(n) if self.env.contains_key(n))
                {
                    match method.as_str() {
                        "splat" => {
                            let v = self.lower_expr(&args[0].expr);
                            return MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "simd_splat".into(), args: vec![v] }, ty };
                        }
                        "load" => {
                            let (name, mut margs) = if let ExprKind::MethodCall(owner, wm, va) = &args[0].expr.kind
                                && (wm == "view" || wm == "slice")
                                && va.len() == 2
                            {
                                let b = self.lower_expr(owner);
                                let l = self.lower_expr(&va[0].expr);
                                let h = self.lower_expr(&va[1].expr);
                                ("simd_load_window", vec![b, l, h])
                            } else {
                                let b = self.lower_expr(&args[0].expr);
                                ("simd_load", vec![b])
                            };
                            let offset = self.lower_expr(&args[1].expr);
                            margs.push(offset);
                            return MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: name.into(), args: margs }, ty };
                        }
                        _ => {}
                    }
                }
                let mb = self.lower_expr(base);
                let bty = mb.ty.clone();
                match (&bty, method.as_str()) {
                    (Type::Simd(_), "store") => {
                        let mark = self.pending_pre.len();
                        let (name, mut margs) = if let ExprKind::MethodCall(owner, wm, va) = &args[0].expr.kind
                            && (wm == "view" || wm == "slice")
                            && va.len() == 2
                        {
                            let b = self.lower_expr(owner);
                            let l = self.lower_expr(&va[0].expr);
                            let h = self.lower_expr(&va[1].expr);
                            ("simd_store_window", vec![b, l, h])
                        } else {
                            let b = self.lower_expr(&args[0].expr);
                            ("simd_store", vec![b])
                        };
                        let v = self.guard_head(mb, mark);
                        let mut all = vec![v];
                        all.append(&mut margs);
                        let offset = self.lower_expr(&args[1].expr);
                        all.push(offset);
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: name.into(), args: all }, ty: Type::Void }
                    }
                    (Type::Simd(_), "extract") => {
                        let (v, av) = self.seq_after(mb, &[&args[0].expr]);
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "simd_extract".into(), args: vec![v, av[0].clone()] }, ty }
                    }
                    (Type::Simd(_), "min" | "max" | "eq" | "lt") => {
                        let (v, av) = self.seq_after(mb, &[&args[0].expr]);
                        let name = match method.as_str() {
                            "min" => "simd_min",
                            "max" => "simd_max",
                            "eq" => "simd_eq",
                            _ => "simd_lt",
                        };
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: name.into(), args: vec![v, av[0].clone()] }, ty }
                    }
                    (Type::Mask(_), "movemask" | "any" | "all") => {
                        let name = match method.as_str() {
                            "movemask" => "simd_movemask",
                            "any" => "simd_any",
                            _ => "simd_all",
                        };
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: name.into(), args: vec![mb] }, ty }
                    }
                    (Type::Pool(_), "insert") => {
                        let (mb, av) = self.seq_after(mb, &[&args[0].expr]);
                        let mut v = av[0].clone();
                        if !self.lock_stack.is_empty()
                            && (Self::root_local_of_expr(&mb).is_some_and(|id| self.is_outer_local(id))
                                || self.expr_uses_outer_local(&v))
                        {
                            v = self.maybe_deep_clone(v);
                        }
                        MirExpr { line: expr.line, kind: MirExprKind::PoolInsert { pool: Box::new(mb), val: Box::new(v) }, ty }
                    }
                    (Type::Pool(_), "get") => {
                        let (mb, av) = self.seq_after(mb, &[&args[0].expr]);
                        let id = av[0].clone();
                        MirExpr { line: expr.line, kind: MirExprKind::PoolGet { pool: Box::new(mb), id: Box::new(id) }, ty }
                    }
                    (Type::Pool(_), "set") => {
                        let (mb, av) = self.seq_after(mb, &[&args[0].expr, &args[1].expr]);
                        let id = av[0].clone();
                        let mut v = av[1].clone();
                        if !self.lock_stack.is_empty()
                            && (Self::root_local_of_expr(&mb).is_some_and(|id| self.is_outer_local(id))
                                || self.expr_uses_outer_local(&v))
                        {
                            v = self.maybe_deep_clone(v);
                        }
                        MirExpr { line: expr.line, kind: MirExprKind::PoolSet { pool: Box::new(mb), id: Box::new(id), val: Box::new(v) }, ty: Type::Bool }
                    }
                    (Type::Pool(_), "remove") => {
                        let (mb, av) = self.seq_after(mb, &[&args[0].expr]);
                        let id = av[0].clone();
                        MirExpr { line: expr.line, kind: MirExprKind::PoolRemove { pool: Box::new(mb), id: Box::new(id) }, ty }
                    }
                    (Type::Pool(_), "len") => {
                        MirExpr { line: expr.line, kind: MirExprKind::PoolLen { pool: Box::new(mb) }, ty: Type::I64 }
                    }
                    (Type::Pool(_), "cap") => {
                        MirExpr { line: expr.line, kind: MirExprKind::PoolCap { pool: Box::new(mb) }, ty: Type::I64 }
                    }
                    (Type::Pool(_), "is_empty") => MirExpr {
                        line: expr.line,
                        kind: MirExprKind::BinOp {
                            op: BinOp::Eq,
                            check: Check::Runtime,
                            lhs: Box::new(MirExpr { line: expr.line, kind: MirExprKind::PoolLen { pool: Box::new(mb) }, ty: Type::I64 }),
                            rhs: Box::new(MirExpr { line: expr.line, kind: MirExprKind::ConstInt(0), ty: Type::I64 }),
                        },
                        ty: Type::Bool,
                    },
                    (Type::Array(..), "len") => MirExpr {
                        line: expr.line, kind: MirExprKind::Intrinsic { name: "array_len".into(), args: vec![mb] }, ty,
                    },
                    (t, _) if t.is_view() => {
                        let refs: Vec<_> = args.iter().map(|a| &a.expr).collect();
                        let text = *t == Type::StrView;
                        let (mb, vals) = self.seq_after(mb, &refs);
                        let name = match (text, method.as_str()) {
                            (true, "slice" | "split_once" | "to_owned") => format!("text_view_{method}"),
                            _ => format!("view_{method}"),
                        };
                        let args = std::iter::once(mb).chain(vals).collect();
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name, args }, ty }
                    }
                    (_, "len") => MirExpr { line: expr.line, kind: MirExprKind::SliceLen { slice: Box::new(mb) }, ty: Type::I64 },
                    (_, "is_empty") => MirExpr {
                        line: expr.line,
                        kind: MirExprKind::BinOp {
                            op: BinOp::Eq,
                            check: Check::Runtime,
                            lhs: Box::new(MirExpr { line: expr.line, kind: MirExprKind::SliceLen { slice: Box::new(mb) }, ty: Type::I64 }),
                            rhs: Box::new(MirExpr { line: expr.line, kind: MirExprKind::ConstInt(0), ty: Type::I64 }),
                        },
                        ty: Type::Bool,
                    },
                    (Type::Result(_, _), "is_ok") => MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "is_ok".into(), args: vec![mb] }, ty: Type::Bool },
                    (Type::Result(_, _), "is_err") => MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "is_err".into(), args: vec![mb] }, ty: Type::Bool },
                    (Type::Option(_), "is_some") => MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "is_some".into(), args: vec![mb] }, ty: Type::Bool },
                    (Type::Option(_), "is_none") => MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "is_none".into(), args: vec![mb] }, ty: Type::Bool },
                    (Type::Option(inner), "unwrap_or") => {
                        let val_ty = self.lower_ty(inner);
                        let dst = self.alloc_temp(val_ty.clone());
                        let bind_id = self.alloc_temp(val_ty.clone());
                        self.pending_pre.push(MirStmt::Assign {
                            dst,
                            is_decl: true,
                            expr: MirExpr { line: expr.line, kind: MirExprKind::Zero, ty: val_ty.clone() },
                        });
                        let saved_pre = std::mem::take(&mut self.pending_pre);
                        let def_m = self.lower_expr(&args[0].expr);
                        let mut none_body = std::mem::replace(&mut self.pending_pre, saved_pre);
                        none_body.push(MirStmt::Assign { dst, is_decl: false, expr: def_m });
                        self.pending_pre.push(MirStmt::Match {
                            scrutinee: mb,
                            arms: vec![
                                MirMatchArm {
                                    pattern: MirPattern::Some(Some(bind_id)),
                                    body: vec![MirStmt::Assign {
                                        dst,
                                        is_decl: false,
                                        expr: MirExpr { line: expr.line, kind: MirExprKind::Local(bind_id), ty: val_ty.clone() },
                                    }],
                                },
                                MirMatchArm { pattern: MirPattern::None, body: none_body },
                            ],
                        });
                        MirExpr { line: expr.line, kind: MirExprKind::Local(dst), ty: val_ty }
                    }
                    (Type::Result(ok, _), "unwrap_or") => {
                        let val_ty = self.lower_ty(ok);
                        let dst = self.alloc_temp(val_ty.clone());
                        let bind_id = self.alloc_temp(val_ty.clone());
                        self.pending_pre.push(MirStmt::Assign {
                            dst,
                            is_decl: true,
                            expr: MirExpr { line: expr.line, kind: MirExprKind::Zero, ty: val_ty.clone() },
                        });
                        let saved_pre = std::mem::take(&mut self.pending_pre);
                        let def_m = self.lower_expr(&args[0].expr);
                        let mut err_body = std::mem::replace(&mut self.pending_pre, saved_pre);
                        err_body.push(MirStmt::Assign { dst, is_decl: false, expr: def_m });
                        self.pending_pre.push(MirStmt::Match {
                            scrutinee: mb,
                            arms: vec![
                                MirMatchArm {
                                    pattern: MirPattern::Ok(Some(bind_id)),
                                    body: vec![MirStmt::Assign {
                                        dst,
                                        is_decl: false,
                                        expr: MirExpr { line: expr.line, kind: MirExprKind::Local(bind_id), ty: val_ty.clone() },
                                    }],
                                },
                                MirMatchArm { pattern: MirPattern::Err(None), body: err_body },
                            ],
                        });
                        MirExpr { line: expr.line, kind: MirExprKind::Local(dst), ty: val_ty }
                    }
                    (Type::StrBuf, "push") => {
                        let (mb, av) = self.seq_after(mb, &[&args[0].expr]);
                        let s = av[0].clone();
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "strbuf_push".into(), args: vec![mb, s] }, ty: Type::Void }
                    }
                    (Type::StrBuf, "push_i64") => {
                        let (mb, av) = self.seq_after(mb, &[&args[0].expr]);
                        let n = av[0].clone();
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "strbuf_push_i64".into(), args: vec![mb, n] }, ty: Type::Void }
                    }
                    (Type::StrBuf, "push_byte") => {
                        let (mb, av) = self.seq_after(mb, &[&args[0].expr]);
                        let b = av[0].clone();
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "strbuf_push_byte".into(), args: vec![mb, b] }, ty: Type::Void }
                    }
                    (Type::StrBuf, "to_str") => {
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "strbuf_to_str".into(), args: vec![mb] }, ty: Type::Str }
                    }
                    (Type::Map(_, _), "set" | "insert" | "add") => {
                        let (mb, av) = self.seq_after(mb, &[&args[0].expr, &args[1].expr]);
                        let key = av[0].clone();
                        let mut value = av[1].clone();
                        if method != "add"
                            && !self.lock_stack.is_empty()
                            && (Self::root_local_of_expr(&mb).is_some_and(|id| self.is_outer_local(id))
                                || self.expr_uses_outer_local(&value))
                        {
                            value = self.maybe_deep_clone(value);
                        }
                        let name = if method == "add" { "map_add".into() } else { "map_set".into() };
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name, args: vec![mb, key, value] }, ty: Type::Void }
                    }
                    (Type::Map(_, _), "reserve") => {
                        let (mb, av) = self.seq_after(mb, &[&args[0].expr]);
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "map_reserve".into(), args: vec![mb, av[0].clone()] }, ty }
                    }
                    (Type::Map(_, _), "capacity") => MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "map_capacity".into(), args: vec![mb] }, ty },
                    (Type::Map(_, _), "get") => {
                        let (mb, av) = self.seq_after(mb, &[&args[0].expr]);
                        let k = av[0].clone();
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "map_get".into(), args: vec![mb, k] }, ty }
                    }
                    (Type::Map(_, _), "contains" | "contains_key") => {
                        let (mb, av) = self.seq_after(mb, &[&args[0].expr]);
                        let k = av[0].clone();
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "map_contains".into(), args: vec![mb, k] }, ty: Type::Bool }
                    }
                    (Type::Map(_, _), "remove") => {
                        let (mb, av) = self.seq_after(mb, &[&args[0].expr]);
                        let k = av[0].clone();
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "map_remove".into(), args: vec![mb, k] }, ty: Type::Void }
                    }
                    (Type::Map(_, _), "keys") => MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "map_keys".into(), args: vec![mb] }, ty },
                    (Type::Map(_, _), "values") => MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "map_values".into(), args: vec![mb] }, ty },
                    (Type::Map(_, _), "copy") => MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "map_copy".into(), args: vec![mb] }, ty },
                    (Type::Set(_), "insert") => {
                        let (mb, av) = self.seq_after(mb, &[&args[0].expr]);
                        let k = av[0].clone();
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "set_insert".into(), args: vec![mb, k] }, ty: Type::Bool }
                    }
                    (Type::Set(_), "contains") => {
                        let (mb, av) = self.seq_after(mb, &[&args[0].expr]);
                        let k = av[0].clone();
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "set_contains".into(), args: vec![mb, k] }, ty: Type::Bool }
                    }
                    (Type::Set(_), "remove") => {
                        let (mb, av) = self.seq_after(mb, &[&args[0].expr]);
                        let k = av[0].clone();
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "set_remove".into(), args: vec![mb, k] }, ty: Type::Bool }
                    }
                    (Type::Set(_), "items") => MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "set_items".into(), args: vec![mb] }, ty },
                    (Type::Set(_), "copy") => MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "set_copy".into(), args: vec![mb] }, ty },
                    (Type::Table(_), "add") => {
                        let (mb, av) = self.seq_after(mb, &[&args[0].expr]);
                        let mut v = av[0].clone();
                        if !self.lock_stack.is_empty()
                            && (Self::root_local_of_expr(&mb).is_some_and(|id| self.is_outer_local(id))
                                || self.expr_uses_outer_local(&v))
                        {
                            v = self.maybe_deep_clone(v);
                        }
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "table_add".into(), args: vec![mb, v] }, ty }
                    }
                    (Type::Table(_), "copy") => MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "table_copy".into(), args: vec![mb] }, ty },
                    (Type::Idx(_), "raw") => MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "idx_raw".into(), args: vec![mb] }, ty: Type::U32 },
                    (Type::List(_), "copy") => MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "list_copy".into(), args: vec![mb] }, ty },
                    (Type::List(elem), "extend") => {
                        if !self.growing_elements.contains(elem) {
                            self.growing_elements.push(elem.as_ref().clone());
                        }
                        let (mb, av) = self.seq_after(mb, &[&args[0].expr]);
                        let mut other = av[0].clone();
                        if !self.lock_stack.is_empty()
                            && (Self::root_local_of_expr(&mb).is_some_and(|id| self.is_outer_local(id))
                                || self.expr_uses_outer_local(&other))
                        {
                            other = self.maybe_deep_clone(other);
                        }
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "list_extend".into(), args: vec![mb, other] }, ty: Type::Void }
                    }
                    (Type::List(elem), "push") => {
                        if !self.growing_elements.contains(elem) {
                            self.growing_elements.push(elem.as_ref().clone());
                        }
                        let (mb, av) = self.seq_after(mb, &[&args[0].expr]);
                        let mut v = av[0].clone();
                        if !self.lock_stack.is_empty()
                            && (Self::root_local_of_expr(&mb).is_some_and(|id| self.is_outer_local(id))
                                || self.expr_uses_outer_local(&v))
                        {
                            v = self.maybe_deep_clone(v);
                        }
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "list_push".into(), args: vec![mb, v] }, ty: Type::Void }
                    }
                    (Type::List(elem), "pop") => {
                        if !self.growing_elements.contains(elem) {
                            self.growing_elements.push(elem.as_ref().clone());
                        }
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "list_pop".into(), args: vec![mb] }, ty }
                    }
                    (Type::List(_), "join") => {
                        let (mb, av) = self.seq_after(mb, &[&args[0].expr]);
                        let sep = av[0].clone();
                        MirExpr {
                            line: expr.line,
                            kind: MirExprKind::Call {
                                func: crate::check::internal("join"),
                                args: vec![
                                    MirCallArg { expr: mb, mut_place: None },
                                    MirCallArg { expr: sep, mut_place: None },
                                ],
                            },
                            ty: Type::Str,
                        }
                    }
                    (Type::List(elem), "map") => {
                        let mark = self.pending_pre.len();
                        let cb = self.lower_callback(&args[0].expr, elem);
                        let mb = self.guard_head(mb, mark);
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "list_map".into(), args: vec![mb, cb] }, ty }
                    }
                    (Type::List(elem), "filter") => {
                        let mark = self.pending_pre.len();
                        let cb = self.lower_callback(&args[0].expr, elem);
                        let mb = self.guard_head(mb, mark);
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "list_filter".into(), args: vec![mb, cb] }, ty }
                    }
                    (Type::List(elem), "any") => {
                        let mark = self.pending_pre.len();
                        let cb = self.lower_callback(&args[0].expr, elem);
                        let mb = self.guard_head(mb, mark);
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "list_any".into(), args: vec![mb, cb] }, ty: Type::Bool }
                    }
                    (Type::List(_), "sum") => self.lower_list_sum(expr.line, mb),
                    (Type::Bytes, "slice") => {
                        let (mb, av) = self.seq_after(mb, &[&args[0].expr, &args[1].expr]);
                        let s = av[0].clone();
                        let e = av[1].clone();
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "bytes_slice".into(), args: vec![mb, s, e] }, ty: Type::Bytes }
                    }
                    (Type::Bytes, "find_byte") => {
                        let refs: Vec<&Expr> = args.iter().map(|a| &a.expr).collect();
                        let (mb, av) = self.seq_after(mb, &refs);
                        let mut margs = vec![mb];
                        margs.extend(av);
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "find_byte".into(), args: margs }, ty: Type::I64 }
                    }
                    (Type::U32 | Type::U64 | Type::I32 | Type::I64 | Type::F32 | Type::F64, "to_le_bytes") => {
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "to_le_bytes".into(), args: vec![mb] }, ty: Type::List(Box::new(Type::U8)) }
                    }
                    (Type::F32, "to_bits") => {
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "f32_to_bits".into(), args: vec![mb] }, ty: Type::U32 }
                    }
                    (Type::F64, "to_bits") => {
                        MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "f64_to_bits".into(), args: vec![mb] }, ty: Type::U64 }
                    }
                    _ => panic!("unhandled method `{method}` on {:?}", bty),
                }
    }

    fn lower_list_sum(&mut self, line: usize, xs: MirExpr) -> MirExpr {
        let list_ty = xs.ty.clone();
        let list_id = self.alloc_temp(list_ty.clone());
        self.pending_pre.push(MirStmt::Assign { dst: list_id, is_decl: true, expr: xs });
        let acc_id = self.alloc_temp(Type::I64);
        self.pending_pre.push(MirStmt::Assign {
            dst: acc_id,
            is_decl: true,
            expr: MirExpr { line, kind: MirExprKind::ConstInt(0), ty: Type::I64 },
        });
        let idx_id = self.alloc_temp(Type::I64);
        self.pending_pre.push(MirStmt::Assign {
            dst: idx_id,
            is_decl: true,
            expr: MirExpr { line, kind: MirExprKind::ConstInt(0), ty: Type::I64 },
        });
        let len_id = self.alloc_temp(Type::I64);
        self.pending_pre.push(MirStmt::Assign {
            dst: len_id,
            is_decl: true,
            expr: MirExpr {
                line,
                kind: MirExprKind::SliceLen {
                    slice: Box::new(MirExpr { line, kind: MirExprKind::Local(list_id), ty: list_ty.clone() }),
                },
                ty: Type::I64,
            },
        });
        let cond = MirExpr {
            line,
            kind: MirExprKind::BinOp {
                check: Check::Runtime,
                op: BinOp::Lt,
                lhs: Box::new(MirExpr { line, kind: MirExprKind::Local(idx_id), ty: Type::I64 }),
                rhs: Box::new(MirExpr { line, kind: MirExprKind::Local(len_id), ty: Type::I64 }),
            },
            ty: Type::Bool,
        };
        let step = vec![MirStmt::Assign {
            dst: idx_id,
            is_decl: false,
            expr: MirExpr {
                line,
                kind: MirExprKind::BinOp {
                    check: Check::Runtime,
                    op: BinOp::Add,
                    lhs: Box::new(MirExpr { line, kind: MirExprKind::Local(idx_id), ty: Type::I64 }),
                    rhs: Box::new(MirExpr { line, kind: MirExprKind::ConstInt(1), ty: Type::I64 }),
                },
                ty: Type::I64,
            },
        }];
        let body = vec![MirStmt::Assign {
            dst: acc_id,
            is_decl: false,
            expr: MirExpr {
                line,
                kind: MirExprKind::BinOp {
                    check: Check::Runtime,
                    op: BinOp::Add,
                    lhs: Box::new(MirExpr { line, kind: MirExprKind::Local(acc_id), ty: Type::I64 }),
                    rhs: Box::new(MirExpr {
                        line,
                        kind: MirExprKind::SliceGet {
                            check: Check::Runtime,
                            slice: Box::new(MirExpr { line, kind: MirExprKind::Local(list_id), ty: list_ty }),
                            idx: Box::new(MirExpr { line, kind: MirExprKind::Local(idx_id), ty: Type::I64 }),
                        },
                        ty: Type::I64,
                    }),
                },
                ty: Type::I64,
            },
        }];
        self.pending_pre.push(MirStmt::While { cond, step, body });
        MirExpr { line, kind: MirExprKind::Local(acc_id), ty: Type::I64 }
    }

    #[inline(never)]
    fn lower_call_expr(&mut self, expr: &Expr, name: &String, args: &[CallArg], ty: Type) -> MirExpr {
                if let Some(target) = self.type_info.call_targets.get(&expr.id) {
                    if let Some(callee) = self.funcs.get(target) {
                        if callee.extern_c.is_some() {
                            let refs: Vec<&Expr> = args.iter().map(|a| &a.expr).collect();
                            let eargs = self.load_seq(&refs);
                            let margs = eargs
                                .into_iter()
                                .map(|e| MirCallArg { expr: e, mut_place: None })
                                .collect();
                            return MirExpr {
                                line: expr.line,
                                kind: MirExprKind::Call { func: target.clone(), args: margs },
                                ty,
                            };
                        }
                    }
                }
                match name.as_str() {
                "bytes_view" | "str_view" => MirExpr {
                    line: expr.line,
                    kind: MirExprKind::Intrinsic { name: name.clone(), args: vec![self.lower_expr(&args[0].expr)] },
                    ty,
                },
                "Ok" => MirExpr {
                    line: expr.line,
                    kind: MirExprKind::ConstructWrapper {
                        kind: WrapperKind::Ok,
                        payload: args.first().map(|a| Box::new(self.lower_expr(&a.expr))),
                    },
                    ty,
                },
                "Err" => MirExpr {
                    line: expr.line,
                    kind: MirExprKind::ConstructWrapper {
                        kind: WrapperKind::Err,
                        payload: Some(Box::new(self.lower_expr(&args[0].expr))),
                    },
                    ty,
                },
                "Some" => MirExpr {
                    line: expr.line,
                    kind: MirExprKind::ConstructWrapper {
                        kind: WrapperKind::Some,
                        payload: Some(Box::new(self.lower_expr(&args[0].expr))),
                    },
                    ty,
                },
                "None" => MirExpr {
                    line: expr.line,
                    kind: MirExprKind::ConstructWrapper { kind: WrapperKind::None, payload: None },
                    ty,
                },
                "i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64" | "f32" | "f64" => {
                    let target = match name.as_str() {
                        "i8" => Type::I8,
                        "i16" => Type::I16,
                        "i32" => Type::I32,
                        "i64" => Type::I64,
                        "u8" => Type::U8,
                        "u16" => Type::U16,
                        "u32" => Type::U32,
                        "u64" => Type::U64,
                        "f32" => Type::F32,
                        _ => Type::F64,
                    };
                    let inner = self.lower_expr(&args[0].expr);
                    if inner.ty == target {
                        inner
                    } else {
                        MirExpr {
                            line: expr.line,
                            kind: MirExprKind::Cast { expr: Box::new(inner), to: target.clone() },
                            ty: target,
                        }
                    }
                }
                "len" => {
                    let a0 = self.lower_expr(&args[0].expr);
                    MirExpr { line: expr.line, kind: MirExprKind::SliceLen { slice: Box::new(a0) }, ty: Type::I64 }
                }
                "f32_from_bits" => {
                    let a0 = self.lower_expr(&args[0].expr);
                    MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "f32_from_bits".into(), args: vec![a0] }, ty: Type::F32 }
                }
                "f64_from_bits" => {
                    let a0 = self.lower_expr(&args[0].expr);
                    MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "f64_from_bits".into(), args: vec![a0] }, ty: Type::F64 }
                }
                "list" => {
                    let refs: Vec<&Expr> = args.iter().map(|a| &a.expr).collect();
                    let items = self.load_seq(&refs);
                    MirExpr { line: expr.line, kind: MirExprKind::ListLit(items), ty }
                }
                "map" => {
                    let xs = self.lower_expr(&args[0].expr);
                    let elem = match &xs.ty {
                        Type::List(e) => e.as_ref().clone(),
                        _ => Type::I64,
                    };
                    let mark = self.pending_pre.len();
                    let cb = self.lower_callback(&args[1].expr, &elem);
                    let xs = self.guard_head(xs, mark);
                    MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "list_map".into(), args: vec![xs, cb] }, ty }
                }
                "filter" => {
                    let xs = self.lower_expr(&args[0].expr);
                    let elem = match &xs.ty {
                        Type::List(e) => e.as_ref().clone(),
                        _ => Type::I64,
                    };
                    let mark = self.pending_pre.len();
                    let cb = self.lower_callback(&args[1].expr, &elem);
                    let xs = self.guard_head(xs, mark);
                    MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "list_filter".into(), args: vec![xs, cb] }, ty }
                }
                "any" => {
                    let xs = self.lower_expr(&args[0].expr);
                    let elem = match &xs.ty {
                        Type::List(e) => e.as_ref().clone(),
                        _ => Type::I64,
                    };
                    let mark = self.pending_pre.len();
                    let cb = self.lower_callback(&args[1].expr, &elem);
                    let xs = self.guard_head(xs, mark);
                    MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "list_any".into(), args: vec![xs, cb] }, ty: Type::Bool }
                }
                "sum" => {
                    let xs = self.lower_expr(&args[0].expr);
                    self.lower_list_sum(expr.line, xs)
                }
                "parallel_map" => {
                    let xs = self.lower_expr(&args[0].expr);
                    let elem = match &xs.ty {
                        Type::List(e) => e.as_ref().clone(),
                        _ => Type::I64,
                    };
                    let mark = self.pending_pre.len();
                    let cb = self.lower_callback(&args[1].expr, &elem);
                    let xs = self.guard_head(xs, mark);
                    MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "parallel_map".into(), args: vec![xs, cb] }, ty }
                }
                "parallel_map_with" => {
                    let xs = self.lower_expr(&args[0].expr);
                    let elem = match &xs.ty {
                        Type::List(e) => e.as_ref().clone(),
                        _ => Type::I64,
                    };
                    let mark = self.pending_pre.len();
                    let workers = self.lower_expr(&args[1].expr);
                    let cb = self.lower_callback(&args[2].expr, &elem);
                    let xs = self.guard_head(xs, mark);
                    MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "parallel_map_with".into(), args: vec![xs, workers, cb] }, ty }
                }
                "parallel_sum" => {
                    let n = self.lower_expr(&args[0].expr);
                    let mark = self.pending_pre.len();
                    let cb = self.lower_callback(&args[1].expr, &Type::I64);
                    let n = self.guard_head(n, mark);
                    MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "parallel_sum".into(), args: vec![n, cb] }, ty: Type::I64 }
                }
                "slice" => {
                    let refs: Vec<&Expr> = args.iter().map(|a| &a.expr).collect();
                    let margs = self.load_seq(&refs);
                    MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "bytes_slice".into(), args: margs }, ty: Type::Bytes }
                }
                "bytes_eq" => {
                    let ab = self.load_seq(&[&args[0].expr, &args[1].expr]);
                    let l = ab[0].clone();
                    let r = ab[1].clone();
                    MirExpr { line: expr.line, kind: MirExprKind::BinOp { check: Check::Runtime, op: BinOp::Eq, lhs: Box::new(l), rhs: Box::new(r) }, ty: Type::Bool }
                }
                "str_eq" => {
                    let ab = self.load_seq(&[&args[0].expr, &args[1].expr]);
                    let l = ab[0].clone();
                    let r = ab[1].clone();
                    MirExpr { line: expr.line, kind: MirExprKind::BinOp { check: Check::Runtime, op: BinOp::Eq, lhs: Box::new(l), rhs: Box::new(r) }, ty: Type::Bool }
                }
                "abs_f64" => {
                    let x = self.lower_expr(&args[0].expr);
                    MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "abs".into(), args: vec![x] }, ty: Type::F64 }
                }
                "fma" => {
                    let m = self.load_seq(&[&args[0].expr, &args[1].expr, &args[2].expr]);
                    let name = if matches!(ty, Type::Simd(_)) { "simd_fma" } else { "fma" };
                    MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: name.into(), args: m }, ty }
                }
                "min_f64" => {
                    let ab = self.load_seq(&[&args[0].expr, &args[1].expr]);
                    let (a, b) = (ab[0].clone(), ab[1].clone());
                    MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "min".into(), args: vec![a, b] }, ty: Type::F64 }
                }
                "max_f64" => {
                    let ab = self.load_seq(&[&args[0].expr, &args[1].expr]);
                    let (a, b) = (ab[0].clone(), ab[1].clone());
                    MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "max".into(), args: vec![a, b] }, ty: Type::F64 }
                }
                "str_len" => {
                    let s = self.lower_expr(&args[0].expr);
                    MirExpr { line: expr.line, kind: MirExprKind::SliceLen { slice: Box::new(s) }, ty: Type::I64 }
                }
                "http_respond" if args.len() == 4 => {
                    let refs: Vec<&Expr> = args.iter().map(|a| &a.expr).collect();
                    let margs = self.load_seq(&refs);
                    MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "http_respond_text".into(), args: margs }, ty }
                }
                "tcp_read" if args.len() == 2 => {
                    let refs: Vec<&Expr> = args.iter().map(|a| &a.expr).collect();
                    let margs = self.load_seq(&refs);
                    MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "tcp_read_bytes".into(), args: margs }, ty }
                }
                "tcp_write" if args.len() == 2 => {
                    let refs: Vec<&Expr> = args.iter().map(|a| &a.expr).collect();
                    let margs: Vec<MirExpr> = self.load_seq(&refs);
                    let iname = if margs[1].ty == Type::Str { "tcp_write" } else { "tcp_write_bytes" };
                    MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: iname.into(), args: margs }, ty }
                }
                "mutex_new" => {
                    let raw_val = self.lower_expr(&args[0].expr);
                    let val_m = self.maybe_deep_clone(raw_val);
                    MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "mutex_new".into(), args: vec![val_m] }, ty }
                }
                "chan_new" => {
                    let refs: Vec<&Expr> = args.iter().map(|a| &a.expr).collect();
                    let margs = self.load_seq(&refs);
                    MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: "chan".into(), args: margs }, ty }
                }
                _ => {
                    if let Some(callee) = self.type_info.call_targets.get(&expr.id).and_then(|target| self.funcs.get(target)) {
                        let mut margs = Vec::with_capacity(args.len());
                        let mut has_outer_mut = false;
                        for (a, p) in args.iter().zip(&callee.params) {
                            let ma = self.lower_call_arg(&a.expr, p.is_mut, &mut margs);
                            if !self.lock_stack.is_empty() {
                                if let Some(ref place) = ma.mut_place {
                                    if self.is_outer_local(Self::root_local_of_place(place)) {
                                        has_outer_mut = true;
                                    }
                                }
                            }
                            margs.push(ma);
                        }
                        if has_outer_mut {
                            for ma in &mut margs {
                                if ma.mut_place.is_none() {
                                    let inner = std::mem::replace(
                                        &mut ma.expr,
                                        MirExpr { line: expr.line, kind: MirExprKind::Zero, ty: Type::Void },
                                    );
                                    ma.expr = self.maybe_deep_clone(inner);
                                }
                            }
                        }
                        return MirExpr { line: expr.line, kind: MirExprKind::Call { func: name.clone(), args: margs }, ty };
                    }
                    let refs: Vec<&Expr> = args.iter().map(|a| &a.expr).collect();
                    let lvals = self.load_seq(&refs);
                    if let Some((ei, vi)) = self.find_unique_variant(name) {
                        return MirExpr {
                            line: expr.line,
                            kind: MirExprKind::ConstructEnum { enum_idx: ei, variant_idx: vi, fields: lvals },
                            ty,
                        };
                    }
                    MirExpr { line: expr.line, kind: MirExprKind::Intrinsic { name: name.clone(), args: lvals }, ty }
                }
            }
    }

    #[inline(never)]
    fn lower_lock_expr(
        &mut self,
        mutex: &Expr,
        binding: &str,
        is_mut: bool,
        stmts: &[Stmt],
        value: Option<&Expr>,
        ty: Type,
        line: usize,
    ) -> MirExpr {
        let mm = self.lower_expr(mutex);
        let inner_ty = match &mm.ty {
            Type::Mutex(inner) => inner.as_ref().clone(),
            _ => Type::Unknown,
        };
        let dst = if ty == Type::Void {
            None
        } else {
            let d = self.alloc_temp(ty.clone());
            self.pending_pre.push(MirStmt::Assign {
                dst: d,
                is_decl: true,
                expr: MirExpr { line, kind: MirExprKind::Zero, ty: ty.clone() },
            });
            Some(d)
        };
        let outer_ids: std::collections::HashSet<usize> = self.env.values().copied().collect();
        let saved_env = self.env.clone();
        let saved_pre = std::mem::take(&mut self.pending_pre);
        let bind_id = self.alloc_local(binding.to_string(), inner_ty, false, false);
        self.lock_stack.push(bind_id);
        self.lock_outer_locals.push(outer_ids);
        let mut body = Vec::new();
        let has_defer = stmts.iter().any(|s| matches!(s.kind, StmtKind::Defer(_)));
        if has_defer {
            self.defer_stack.push(Vec::new());
            for s in stmts {
                if let StmtKind::Defer(dbody) = &s.kind {
                    let snap = self.env.clone();
                    self.defer_stack.last_mut().unwrap().push((dbody.clone(), snap));
                } else {
                    let chunk = self.lower_stmts(std::slice::from_ref(s));
                    body.extend(chunk);
                    if ends_block(&body) {
                        break;
                    }
                }
            }
            if !ends_block(&body) {
                if let Some(v) = value {
                    let raw_v = self.lower_expr(v);
                    let mv = self.maybe_deep_clone(raw_v);
                    self.flush_pre(&mut body);
                    if let Some(d) = dst {
                        body.push(MirStmt::Assign { dst: d, is_decl: false, expr: mv });
                    } else {
                        body.push(MirStmt::Expr(mv));
                    }
                }
            }
            let frame = self.defer_stack.pop().unwrap_or_default();
            if !ends_block(&body) && !frame.is_empty() {
                let snap_saved = self.env.clone();
                let pre_saved = std::mem::take(&mut self.pending_pre);
                let defers_saved = std::mem::take(&mut self.defer_stack);
                let loops_saved = std::mem::take(&mut self.loop_defer_depths);
                for (d_stmts, snap) in frame.into_iter().rev() {
                    self.env = snap;
                    let lowered = self.lower_stmts(&d_stmts);
                    body.extend(lowered);
                }
                self.loop_defer_depths = loops_saved;
                self.defer_stack = defers_saved;
                self.pending_pre = pre_saved;
                self.env = snap_saved;
            }
        } else {
            if !stmts.is_empty() {
                body = self.lower_stmts(stmts);
            }
            if !ends_block(&body) {
                if let Some(v) = value {
                    let raw_v = self.lower_expr(v);
                    let mv = self.maybe_deep_clone(raw_v);
                    self.flush_pre(&mut body);
                    if let Some(d) = dst {
                        body.push(MirStmt::Assign { dst: d, is_decl: false, expr: mv });
                    } else {
                        body.push(MirStmt::Expr(mv));
                    }
                }
            }
        }
        self.lock_outer_locals.pop();
        self.lock_stack.pop();
        self.pending_pre = saved_pre;
        self.env = saved_env;
        self.pending_pre.push(MirStmt::LockScope { mutex: mm, binding: bind_id, is_mut, body });
        match dst {
            Some(d) => MirExpr { line, kind: MirExprKind::Local(d), ty },
            None => MirExpr { line, kind: MirExprKind::Zero, ty: Type::Void },
        }
    }

    #[inline(never)]
    fn lower_short_circuit_binary(&mut self, op: BinOp, ml: MirExpr, mr: MirExpr, mut r_stmts: Vec<MirStmt>, line: usize) -> MirExpr {
        let tmp = self.alloc_temp(Type::Bool);
        if op == BinOp::Implies {
            let lhs_tmp = self.alloc_temp(Type::Bool);
            let lhs_ty = ml.ty.clone();
            self.pending_pre.push(MirStmt::Assign { dst: lhs_tmp, is_decl: true, expr: ml });
            self.pending_pre.push(MirStmt::Assign {
                dst: tmp,
                is_decl: true,
                expr: MirExpr { line, kind: MirExprKind::ConstBool(true), ty: Type::Bool },
            });
            r_stmts.push(MirStmt::Assign { dst: tmp, is_decl: false, expr: mr });
            self.pending_pre.push(MirStmt::If {
                cond: MirExpr { line, kind: MirExprKind::Local(lhs_tmp), ty: lhs_ty },
                then_body: r_stmts,
                else_body: Vec::new(),
            });
            return MirExpr { line, kind: MirExprKind::Local(tmp), ty: Type::Bool };
        }
        self.pending_pre.push(MirStmt::Assign { dst: tmp, is_decl: true, expr: ml });
        r_stmts.push(MirStmt::Assign { dst: tmp, is_decl: false, expr: mr });
        let guard = if op == BinOp::And {
            MirExpr { line, kind: MirExprKind::Local(tmp), ty: Type::Bool }
        } else {
            MirExpr {
                line,
                kind: MirExprKind::UnaryOp {
                    op: UnOp::Not,
                    expr: Box::new(MirExpr { line, kind: MirExprKind::Local(tmp), ty: Type::Bool }),
                },
                ty: Type::Bool,
            }
        };
        self.pending_pre.push(MirStmt::If {
            cond: guard,
            then_body: r_stmts,
            else_body: Vec::new(),
        });
        MirExpr { line, kind: MirExprKind::Local(tmp), ty: Type::Bool }
    }

    #[inline(never)]
    fn lower_struct_lit_expr(&mut self, name: &String, given: &[(String, Expr)], line: usize) -> MirExpr {
        let sd = self.structs[name.as_str()];
        let order_differs = given.len() != sd.fields.len()
            || given.iter().zip(sd.fields.iter()).any(|((k, _), fd)| k != &fd.name);
        let mark = self.pending_pre.len();
        let given_exprs: Vec<&Expr> = given.iter().map(|(_, fe)| fe).collect();
        let mut given_vals = self.load_seq(&given_exprs);
        if order_differs || self.pending_pre.len() > mark {
            let mut spilled = Vec::with_capacity(given_vals.len());
            for v in given_vals {
                spilled.push(self.spill_val(v));
            }
            given_vals = spilled;
        }
        let mut by_name: HashMap<&str, MirExpr> = HashMap::with_capacity(given.len());
        for ((k, _), v) in given.iter().zip(given_vals.into_iter()) {
            by_name.insert(k.as_str(), v);
        }
        let mut ordered = Vec::with_capacity(sd.fields.len());
        for fd in &sd.fields {
            let v = match by_name.remove(fd.name.as_str()) {
                Some(val) => val,
                None if sd.has_default_zero_field(&fd.name) => MirExpr {
                    line,
                    kind: MirExprKind::ConstInt(0),
                    ty: Type::I64,
                },
                None => panic!("missing struct field `{}` in `{}`", fd.name, sd.name),
            };
            ordered.push(v);
        }
        let constructed = MirExpr {
            line,
            kind: MirExprKind::Construct { struct_name: name.clone(), fields: ordered },
            ty: Type::Struct(name.clone()),
        };
        if !sd.invariants.is_empty() {
            let tmp = self.alloc_temp(Type::Struct(name.clone()));
            self.pending_pre.push(MirStmt::Assign { dst: tmp, is_decl: true, expr: constructed });
            let mut checks = Vec::new();
            self.emit_struct_invariant_asserts(sd, tmp, &mut checks);
            self.pending_pre.extend(checks);
            MirExpr { line, kind: MirExprKind::Local(tmp), ty: Type::Struct(name.clone()) }
        } else {
            constructed
        }
    }

    fn lower_match_expr(&mut self, scrut: &Expr, arms: &[MatchExprArm], ty: Type, line: usize) -> MirExpr {
        let ms = self.lower_expr(scrut);
        let sty = ms.ty.clone();
        let dst = if ty == Type::Void {
            None
        } else {
            let d = self.alloc_temp(ty.clone());
            self.pending_pre.push(MirStmt::Assign {
                dst: d,
                is_decl: true,
                expr: MirExpr { line, kind: MirExprKind::Zero, ty: ty.clone() },
            });
            Some(d)
        };
        let mut mir_arms = Vec::with_capacity(arms.len());
        for arm in arms {
            let saved_env = self.env.clone();
            let saved_pre = std::mem::take(&mut self.pending_pre);
            let pat = match &arm.pattern {
                Pattern::Wildcard => MirPattern::Wildcard,
                Pattern::Int(n) => MirPattern::Int(*n),
                Pattern::Bool(b) => MirPattern::Bool(*b),
                Pattern::Variant(_, vname, binds) => match &sty {
                    Type::Result(ok_ty, err_ty) => {
                        if vname == "Ok" {
                            let bid = binds.first().map(|b| self.alloc_local(b.clone(), ok_ty.as_ref().clone(), false, false));
                            MirPattern::Ok(bid)
                        } else {
                            let bid = binds.first().map(|b| self.alloc_local(b.clone(), err_ty.as_ref().clone(), false, false));
                            MirPattern::Err(bid)
                        }
                    }
                    Type::Option(inner_ty) => {
                        if vname == "Some" {
                            let bid = binds.first().map(|b| self.alloc_local(b.clone(), inner_ty.as_ref().clone(), false, false));
                            MirPattern::Some(bid)
                        } else {
                            MirPattern::None
                        }
                    }
                    Type::Enum(ename) => {
                        let ei = self.enum_index[ename.as_str()];
                        let edef = self.enums[ename.as_str()];
                        let (vi, vdef) = edef.variants.iter().enumerate().find(|(_, v)| v.name == *vname).unwrap();
                        let mut bids = Vec::new();
                        for (bname, bty) in binds.iter().zip(&vdef.fields) {
                            bids.push(self.alloc_local(bname.clone(), bty.clone(), false, false));
                        }
                        MirPattern::EnumVariant { enum_idx: ei, variant_idx: vi, binds: bids }
                    }
                    _ => MirPattern::Wildcard,
                },
            };
            let mut abody = Vec::new();
            let has_arm_stmts = !arm.stmts.is_empty();
            if has_arm_stmts {
                let has_defer = arm.stmts.iter().any(|s| matches!(s.kind, StmtKind::Defer(_)));
                if has_defer {
                    self.defer_stack.push(Vec::new());
                    for s in &arm.stmts {
                        if let StmtKind::Defer(dbody) = &s.kind {
                            let snap = self.env.clone();
                            self.defer_stack.last_mut().unwrap().push((dbody.clone(), snap));
                        } else {
                            let chunk = self.lower_stmts(std::slice::from_ref(s));
                            abody.extend(chunk);
                            if ends_block(&abody) {
                                break;
                            }
                        }
                    }
                    if !ends_block(&abody) {
                        if let Some(v) = &arm.value {
                            let mv = self.lower_expr(v);
                            self.flush_pre(&mut abody);
                            if let Some(d) = dst {
                                abody.push(MirStmt::Assign { dst: d, is_decl: false, expr: mv });
                            } else {
                                abody.push(MirStmt::Expr(mv));
                            }
                        }
                    }
                    let frame = self.defer_stack.pop().unwrap_or_default();
                    if !ends_block(&abody) && !frame.is_empty() {
                        let snap_saved = self.env.clone();
                        let pre_saved = std::mem::take(&mut self.pending_pre);
                        let defers_saved = std::mem::take(&mut self.defer_stack);
                        let loops_saved = std::mem::take(&mut self.loop_defer_depths);
                        for (d_stmts, snap) in frame.into_iter().rev() {
                            self.env = snap;
                            let lowered = self.lower_stmts(&d_stmts);
                            abody.extend(lowered);
                        }
                        self.env = snap_saved;
                        self.pending_pre = pre_saved;
                        self.defer_stack = defers_saved;
                        self.loop_defer_depths = loops_saved;
                    }
                } else {
                    abody = self.lower_stmts(&arm.stmts);
                    if !ends_block(&abody) {
                        if let Some(v) = &arm.value {
                            let mv = self.lower_expr(v);
                            self.flush_pre(&mut abody);
                            if let Some(d) = dst {
                                abody.push(MirStmt::Assign { dst: d, is_decl: false, expr: mv });
                            } else {
                                abody.push(MirStmt::Expr(mv));
                            }
                        }
                    }
                }
            } else if let Some(v) = &arm.value {
                let mv = self.lower_expr(v);
                self.flush_pre(&mut abody);
                if let Some(d) = dst {
                    abody.push(MirStmt::Assign { dst: d, is_decl: false, expr: mv });
                } else {
                    abody.push(MirStmt::Expr(mv));
                }
            }
            self.pending_pre = saved_pre;
            self.env = saved_env;
            mir_arms.push(MirMatchArm { pattern: pat, body: abody });
            if matches!(arm.pattern, Pattern::Wildcard) {
                break;
            }
        }
        self.pending_pre.push(MirStmt::Match { scrutinee: ms, arms: mir_arms });
        match dst {
            Some(d) => MirExpr { line, kind: MirExprKind::Local(d), ty },
            None => MirExpr { line, kind: MirExprKind::ConstInt(0), ty: Type::Void },
        }
    }
}

fn ast_expr_has_try(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Try(_) => true,
        ExprKind::Field(b, _) | ExprKind::Unary(_, b) | ExprKind::Lambda(_, b) | ExprKind::Old(b) => ast_expr_has_try(b),
        ExprKind::Quantifier { start, end, body, .. } => {
            ast_expr_has_try(start) || ast_expr_has_try(end) || ast_expr_has_try(body)
        }
        ExprKind::Index(a, b) | ExprKind::Binary(_, a, b) | ExprKind::Pipe(a, b) => {
            ast_expr_has_try(a) || ast_expr_has_try(b)
        }
        ExprKind::Slice(base, start, end) => {
            ast_expr_has_try(base)
                || start.as_deref().is_some_and(ast_expr_has_try)
                || end.as_deref().is_some_and(ast_expr_has_try)
        }
        ExprKind::If(c, t, e) => {
            ast_expr_has_try(c) || ast_expr_has_try(t) || e.as_deref().is_some_and(ast_expr_has_try)
        }
        ExprKind::Match(scrut, arms) => {
            ast_expr_has_try(scrut)
                || arms.iter().any(|a| {
                    a.value.as_deref().is_some_and(ast_expr_has_try)
                })
        }
        ExprKind::Lock { mutex, value, .. } => {
            ast_expr_has_try(mutex) || value.as_deref().is_some_and(ast_expr_has_try)
        }
        ExprKind::MethodCall(b, _, args) => {
            ast_expr_has_try(b) || args.iter().any(|a| ast_expr_has_try(&a.expr))
        }
        ExprKind::ListLit(items, _) | ExprKind::TupleLit(items) => items.iter().any(ast_expr_has_try),
        ExprKind::MapLit(entries) => entries.iter().any(|(k, v)| ast_expr_has_try(k) || ast_expr_has_try(v)),
        ExprKind::Interp(parts) => parts.iter().any(|p| matches!(p, InterpPart::Expr(e) if ast_expr_has_try(e))),
        ExprKind::StructLit(_, _, fs) => fs.iter().any(|(_, v)| ast_expr_has_try(v)),
        ExprKind::Call(_, _, args) => args.iter().any(|a| ast_expr_has_try(&a.expr)),
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::RawStr(_, _)
        | ExprKind::Var(_)
        | ExprKind::TypeRef(_, _) => false,
    }
}

fn collect_free_vars_stmts(
    stmts: &[Stmt],
    bound: &mut std::collections::HashSet<String>,
    avail: &HashMap<String, usize>,
    out: &mut Vec<String>,
) {
    for stmt in stmts {
        match &stmt.kind {
            StmtKind::ScopedLet(..) | StmtKind::Handle(..) => unreachable!("unchecked scope reached MIR"),
            StmtKind::Let(name, _, _, rhs) => {
                collect_free_vars(rhs, bound, avail, out);
                bound.insert(name.clone());
            }
            StmtKind::LetTuple(binds, _, rhs) => {
                collect_free_vars(rhs, bound, avail, out);
                for b in binds {
                    if b.name != "_" {
                        bound.insert(b.name.clone());
                    }
                }
            }
            StmtKind::Assign(name, rhs) => {
                if !bound.contains(name) && avail.contains_key(name) && !out.contains(name) {
                    out.push(name.clone());
                }
                collect_free_vars(rhs, bound, avail, out);
            }
            StmtKind::FieldAssign(base, _, rhs) => {
                collect_free_vars(base, bound, avail, out);
                collect_free_vars(rhs, bound, avail, out);
            }
            StmtKind::IndexAssign(base, idx, rhs) => {
                collect_free_vars(base, bound, avail, out);
                collect_free_vars(idx, bound, avail, out);
                collect_free_vars(rhs, bound, avail, out);
            }
            StmtKind::CompoundAssign(target, _, rhs) => {
                match target {
                    CompoundTarget::Var(name) => {
                        if !bound.contains(name) && avail.contains_key(name) && !out.contains(name) {
                            out.push(name.clone());
                        }
                    }
                    CompoundTarget::Field(base, _) => collect_free_vars(base, bound, avail, out),
                    CompoundTarget::Index(base, idx) => {
                        collect_free_vars(base, bound, avail, out);
                        collect_free_vars(idx, bound, avail, out);
                    }
                }
                collect_free_vars(rhs, bound, avail, out);
            }
            StmtKind::If(c, t, e) => {
                collect_free_vars(c, bound, avail, out);
                let mut tb = bound.clone();
                collect_free_vars_stmts(t, &mut tb, avail, out);
                let mut eb = bound.clone();
                collect_free_vars_stmts(e, &mut eb, avail, out);
            }
            StmtKind::While(c, _, body) => {
                collect_free_vars(c, bound, avail, out);
                let mut bb = bound.clone();
                collect_free_vars_stmts(body, &mut bb, avail, out);
            }
            StmtKind::WhileLet { pat, expr, body } => {
                collect_free_vars(expr, bound, avail, out);
                let mut bb = bound.clone();
                if let Pattern::Variant(_, _, binds) = pat {
                    for b in binds {
                        bb.insert(b.clone());
                    }
                }
                collect_free_vars_stmts(body, &mut bb, avail, out);
            }
            StmtKind::For(var, iter, invs, body) => {
                collect_free_vars(iter, bound, avail, out);
                for inv in invs {
                    collect_free_vars(inv, bound, avail, out);
                }
                let mut bb = bound.clone();
                bb.insert(var.clone());
                collect_free_vars_stmts(body, &mut bb, avail, out);
            }
            StmtKind::ForRange(var, s, e, _, _, body) => {
                collect_free_vars(s, bound, avail, out);
                collect_free_vars(e, bound, avail, out);
                let mut bb = bound.clone();
                bb.insert(var.clone());
                collect_free_vars_stmts(body, &mut bb, avail, out);
            }
            StmtKind::Match(scrut, arms) => {
                collect_free_vars(scrut, bound, avail, out);
                for arm in arms {
                    let mut ab = bound.clone();
                    if let Pattern::Variant(_, _, binds) = &arm.pattern {
                        for b in binds {
                            ab.insert(b.clone());
                        }
                    }
                    collect_free_vars_stmts(&arm.body, &mut ab, avail, out);
                }
            }
            StmtKind::Arena(body) | StmtKind::Scope(body) | StmtKind::Defer(body) | StmtKind::Block(body) => {
                let mut bb = bound.clone();
                collect_free_vars_stmts(body, &mut bb, avail, out);
            }
            StmtKind::Lock { mutex, binding, body, .. } => {
                collect_free_vars(mutex, bound, avail, out);
                let mut bb = bound.clone();
                bb.insert(binding.clone());
                collect_free_vars_stmts(body, &mut bb, avail, out);
            }
            StmtKind::Spawn(_, args) => {
                for a in args {
                    collect_free_vars(&a.expr, bound, avail, out);
                }
            }
            StmtKind::Return(Some(e)) | StmtKind::Expr(e) | StmtKind::Assert(e) => {
                collect_free_vars(e, bound, avail, out);
            }
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
        }
    }
}

fn collect_free_vars(
    expr: &Expr,
    bound: &std::collections::HashSet<String>,
    avail: &HashMap<String, usize>,
    out: &mut Vec<String>,
) {
    match &expr.kind {
        ExprKind::Var(n) => {
            if !bound.contains(n) && avail.contains_key(n) && !out.contains(n) {
                out.push(n.clone());
            }
        }
        ExprKind::Field(b, _) | ExprKind::Unary(_, b) | ExprKind::Try(b) | ExprKind::Old(b) => {
            collect_free_vars(b, bound, avail, out)
        }
        ExprKind::Quantifier { var, start, end, body, .. } => {
            collect_free_vars(start, bound, avail, out);
            collect_free_vars(end, bound, avail, out);
            let mut inner_bound = bound.clone();
            inner_bound.insert(var.clone());
            collect_free_vars(body, &inner_bound, avail, out);
        }
        ExprKind::Index(a, b) | ExprKind::Binary(_, a, b) | ExprKind::Pipe(a, b) => {
            collect_free_vars(a, bound, avail, out);
            collect_free_vars(b, bound, avail, out);
        }
        ExprKind::Slice(base, start, end) => {
            collect_free_vars(base, bound, avail, out);
            if let Some(s) = start {
                collect_free_vars(s, bound, avail, out);
            }
            if let Some(e) = end {
                collect_free_vars(e, bound, avail, out);
            }
        }
        ExprKind::If(c, t, e) => {
            collect_free_vars(c, bound, avail, out);
            collect_free_vars(t, bound, avail, out);
            if let Some(el) = e {
                collect_free_vars(el, bound, avail, out);
            }
        }
        ExprKind::Match(scrut, arms) => {
            collect_free_vars(scrut, bound, avail, out);
            for arm in arms {
                let mut inner_bound = bound.clone();
                if let Pattern::Variant(_, _, binds) = &arm.pattern {
                    for b in binds {
                        inner_bound.insert(b.clone());
                    }
                }
                collect_free_vars_stmts(&arm.stmts, &mut inner_bound, avail, out);
                if let Some(v) = &arm.value {
                    collect_free_vars(v, &inner_bound, avail, out);
                }
            }
        }
        ExprKind::Lock { mutex, binding, stmts, value, .. } => {
            collect_free_vars(mutex, bound, avail, out);
            let mut inner_bound = bound.clone();
            inner_bound.insert(binding.clone());
            collect_free_vars_stmts(stmts, &mut inner_bound, avail, out);
            if let Some(v) = value {
                collect_free_vars(v, &inner_bound, avail, out);
            }
        }
        ExprKind::MethodCall(b, _, args) => {
            collect_free_vars(b, bound, avail, out);
            for a in args {
                collect_free_vars(&a.expr, bound, avail, out);
            }
        }
        ExprKind::ListLit(items, _) | ExprKind::TupleLit(items) => {
            for it in items {
                collect_free_vars(it, bound, avail, out);
            }
        }
        ExprKind::MapLit(entries) => {
            for (k, v) in entries {
                collect_free_vars(k, bound, avail, out);
                collect_free_vars(v, bound, avail, out);
            }
        }
        ExprKind::Interp(parts) => {
            for p in parts {
                if let InterpPart::Expr(e) = p {
                    collect_free_vars(e, bound, avail, out);
                }
            }
        }
        ExprKind::Lambda(ps, body) => {
            let mut b2 = bound.clone();
            for p in ps {
                b2.insert(p.clone());
            }
            collect_free_vars(body, &b2, avail, out);
        }
        ExprKind::StructLit(_, _, fs) => {
            for (_, v) in fs {
                collect_free_vars(v, bound, avail, out);
            }
        }
        ExprKind::Call(_, _, args) => {
            for a in args {
                collect_free_vars(&a.expr, bound, avail, out);
            }
        }
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::RawStr(_, _)
        | ExprKind::TypeRef(_, _) => {}
    }
}

fn lower_func(
    name: String,
    f: &FuncDef,
    structs: &HashMap<&str, &StructDef>,
    enums: &HashMap<&str, &EnumDef>,
    enum_index: &HashMap<&str, usize>,
    funcs: &HashMap<String, &FuncDef>,
    type_info: &TypeInfo,
    tuple_structs: &mut HashMap<String, MirStruct>,
    tuple_order: &mut Vec<String>,
    inv_helpers: &mut Vec<MirFunc>,
    inv_helper_names: &mut HashMap<String, String>,
    facts: &ProofFacts,
) -> MirFunc {
    let mut ctx = LowerCtx::new(
        structs,
        enums,
        enum_index,
        funcs,
        type_info,
        tuple_structs,
        tuple_order,
        inv_helpers,
        inv_helper_names,
        f.ret.clone(),
        false,
        facts,
        name.clone(),
    );
    let mut params = Vec::with_capacity(f.params.len());
    for p in &f.params {
        let pty = ctx.lower_ty(&p.ty);
        let local = ctx.alloc_local(p.name.clone(), pty.clone(), true, p.is_mut);
        params.push(MirParam {
            access: p.access,
            local,
            name: p.name.clone(),
            is_mut: p.is_mut,
            ty: pty,
        });
    }
    let mut body = Vec::new();
    for (p, mp) in f.params.iter().zip(&params) {
        let mut visited = HashSet::new();
        if ctx.type_has_struct_invariant(&p.ty, &mut visited) {
            ctx.emit_value_invariant_asserts(&p.ty, mp.local, f.line, &mut body);
        }
    }
    for req in &f.requires {
        let cond = ctx.lower_expr(req);
        ctx.flush_pre(&mut body);
        body.push(MirStmt::Assert {
            cond,
            line: req.line,
            text: format!("requires {}", req.fmt_clean()),
        });
    }
    body.extend(ctx.lower_stmts(&f.body));
    MirFunc {
        source_file: f.source_file.clone(),
        line: f.line,
        name,
        is_priv: f.is_priv,
        extern_c: f.extern_c.clone(),
        params,
        ret: ctx.ret_ty,
        locals: ctx.locals,
        growing_elements: ctx.growing_elements,
        body,
        needs: f.needs.clone(),
    }
}

#[allow(clippy::too_many_arguments)]
fn lower_struct_json_inv_func(
    name: String,
    sd: &StructDef,
    structs: &HashMap<&str, &StructDef>,
    enums: &HashMap<&str, &EnumDef>,
    enum_index: &HashMap<&str, usize>,
    funcs: &HashMap<String, &FuncDef>,
    type_info: &TypeInfo,
    tuple_structs: &mut HashMap<String, MirStruct>,
    tuple_order: &mut Vec<String>,
    inv_helpers: &mut Vec<MirFunc>,
    inv_helper_names: &mut HashMap<String, String>,
    facts: &ProofFacts,
) -> MirFunc {
    let sty = Type::Struct(sd.name.clone());
    let mut ctx = LowerCtx::new(
        structs,
        enums,
        enum_index,
        funcs,
        type_info,
        tuple_structs,
        tuple_order,
        inv_helpers,
        inv_helper_names,
        Type::Bool,
        false,
        facts,
        name.clone(),
    );
    let param_local = ctx.alloc_local("v".into(), sty.clone(), true, false);
    ctx.active_invariants.push(sd.name.clone());
    let mut body = Vec::new();
    for (fidx, fd) in sd.fields.iter().enumerate() {
        let fty = ctx.lower_ty(&fd.ty);
        let floc = ctx.alloc_temp(fty.clone());
        body.push(MirStmt::Assign {
            dst: floc,
            is_decl: true,
            expr: MirExpr {
                line: fd.line,
                kind: MirExprKind::FieldGet {
                    base: Box::new(MirExpr {
                        line: fd.line,
                        kind: MirExprKind::Local(param_local),
                        ty: sty.clone(),
                    }),
                    field_idx: fidx,
                    field_name: fd.name.clone(),
                },
                ty: fty,
            },
        });
        ctx.env.insert(fd.name.clone(), floc);
    }
    if !sd.fields.iter().any(|fd| fd.name == "self") {
        ctx.env.insert("self".into(), param_local);
    }
    for inv in &sd.invariants {
        let cond = ctx.lower_expr(inv);
        ctx.flush_pre(&mut body);
        body.push(MirStmt::If {
            cond: MirExpr {
                line: inv.line,
                kind: MirExprKind::UnaryOp {
                    op: UnOp::Not,
                    expr: Box::new(cond),
                },
                ty: Type::Bool,
            },
            then_body: vec![MirStmt::Return {
                val: Some(MirExpr {
                    line: inv.line,
                    kind: MirExprKind::ConstBool(false),
                    ty: Type::Bool,
                }),
                unwind_arenas: 0,
                unwind_locks: Vec::new(),
                unwind_scopes: 0,
            }],
            else_body: Vec::new(),
        });
    }
    body.push(MirStmt::Return {
        val: Some(MirExpr {
            line: sd.line,
            kind: MirExprKind::ConstBool(true),
            ty: Type::Bool,
        }),
        unwind_arenas: 0,
        unwind_locks: Vec::new(),
        unwind_scopes: 0,
    });
    ctx.active_invariants.pop();
    MirFunc {
        source_file: None,
        line: sd.line,
        name,
        is_priv: true,
        extern_c: None,
        params: vec![MirParam {
            access: ParamAccess::Legacy,
            local: param_local,
            name: "v".into(),
            is_mut: false,
            ty: sty,
        }],
        ret: Type::Bool,
        locals: ctx.locals,
        growing_elements: ctx.growing_elements,
        body,
        needs: Vec::new(),
    }
}

fn lower_json_default(
    expr: &Expr,
    ty: &Type,
    enums: &[EnumDef],
    enum_index: &HashMap<&str, usize>,
) -> Option<MirJsonDefault> {
    match &expr.kind {
        ExprKind::Int(n) => {
            if ty.is_float() {
                Some(MirJsonDefault::Float(*n as f64))
            } else {
                Some(MirJsonDefault::Int(*n))
            }
        }
        ExprKind::Float(x) => Some(MirJsonDefault::Float(*x)),
        ExprKind::Bool(b) => Some(MirJsonDefault::Bool(*b)),
        ExprKind::Str(s) | ExprKind::RawStr(s, _) => Some(MirJsonDefault::Str(s.clone())),
        ExprKind::Unary(UnOp::Neg, inner) => match &inner.kind {
            ExprKind::Int(n) => {
                if ty.is_float() {
                    Some(MirJsonDefault::Float(-(*n as f64)))
                } else {
                    Some(MirJsonDefault::Int(-*n))
                }
            }
            ExprKind::Float(x) => Some(MirJsonDefault::Float(-*x)),
            _ => None,
        },
        ExprKind::Field(base, vname) => {
            if let ExprKind::Var(ename) = &base.kind {
                let &ei = enum_index.get(ename.as_str())?;
                let vi = enums[ei].variants.iter().position(|v| v.name == *vname)?;
                return Some(MirJsonDefault::Enum(ei, vi));
            }
            None
        }
        ExprKind::Var(name) => {
            if name == "None" {
                return Some(MirJsonDefault::None);
            }
            if let Type::Enum(ename) = ty {
                let &ei = enum_index.get(ename.as_str())?;
                let vi = enums[ei].variants.iter().position(|v| v.name == *name)?;
                return Some(MirJsonDefault::Enum(ei, vi));
            }
            None
        }
        ExprKind::Call(name, _, args) if name == "Some" && args.len() == 1 => {
            if let Type::Option(inner) = ty {
                let val = lower_json_default(&args[0].expr, inner, enums, enum_index)?;
                return Some(MirJsonDefault::Some(Box::new(val)));
            }
            None
        }
        ExprKind::ListLit(items, _) => {
            let Type::List(inner) = ty else { return None };
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(lower_json_default(item, inner, enums, enum_index)?);
            }
            Some(MirJsonDefault::List(out))
        }
        ExprKind::MapLit(entries) => {
            let Type::Map(_, vty) = ty else { return None };
            let mut out = Vec::with_capacity(entries.len());
            for (k, v) in entries {
                let key = match &k.kind {
                    ExprKind::Str(s) | ExprKind::RawStr(s, _) => s.clone(),
                    _ => return None,
                };
                out.push((key, lower_json_default(v, vty, enums, enum_index)?));
            }
            Some(MirJsonDefault::Map(out))
        }
        _ => None,
    }
}

pub fn lower_program(prog: &Program, type_info: &TypeInfo) -> MirProgram {
    lower_program_with_facts(prog, type_info, &ProofFacts::empty())
}

pub fn lower_program_with_facts(prog: &Program, type_info: &TypeInfo, facts: &ProofFacts) -> MirProgram {
    let structs_map: HashMap<&str, &StructDef> = prog.structs.iter().map(|s| (s.name.as_str(), s)).collect();
    let enums_map: HashMap<&str, &EnumDef> = prog.enums.iter().map(|e| (e.name.as_str(), e)).collect();
    let enum_index: HashMap<&str, usize> = prog.enums.iter().enumerate().map(|(i, e)| (e.name.as_str(), i)).collect();

    let mut all_func_defs: Vec<(String, &FuncDef)> = prog.funcs.iter().map(|f| (f.name.clone(), f)).collect();
    for imp in &prog.impls {
        for m in &imp.methods {
            all_func_defs.push((format!("{}__{}", imp.struct_name, m.name), m));
        }
    }
    let funcs_map: HashMap<String, &FuncDef> = all_func_defs.iter().map(|(n, f)| (n.clone(), *f)).collect();

    let mut tuple_structs: HashMap<String, MirStruct> = HashMap::new();
    let mut tuple_order: Vec<String> = Vec::new();
    let mut inv_helpers: Vec<MirFunc> = Vec::new();
    let mut inv_helper_names: HashMap<String, String> = HashMap::new();
    let mut json_inv_names: HashSet<String> = HashSet::new();
    let mut json_inv_targets: Vec<(String, &StructDef)> = Vec::new();

    let mut structs: Vec<MirStruct> = prog
        .structs
        .iter()
        .map(|s| {
            let fields: Vec<(String, Type)> = s
                .fields
                .iter()
                .map(|f| (f.name.clone(), lower_tuple_type(&f.ty, &mut tuple_structs, &mut tuple_order)))
                .collect();
            let field_json: Vec<MirFieldJson> = s
                .fields
                .iter()
                .zip(fields.iter())
                .map(|(f, (_, lowered_ty))| {
                    let wire_name = f
                        .json
                        .as_ref()
                        .and_then(|j| j.rename.clone())
                        .unwrap_or_else(|| f.name.clone());
                    let default = f
                        .json
                        .as_ref()
                        .and_then(|j| j.default.as_ref())
                        .and_then(|e| lower_json_default(e, lowered_ty, &prog.enums, &enum_index));
                    MirFieldJson { wire_name, default }
                })
                .collect();
            let json_inv_fn = if s.invariants.is_empty() {
                None
            } else {
                let base = format!("__mg_json_inv_{}", s.name);
                let mut cand = base.clone();
                let mut suffix = 0usize;
                while funcs_map.contains_key(&cand) || json_inv_names.contains(&cand) {
                    cand = format!("{base}_{suffix}");
                    suffix += 1;
                }
                json_inv_names.insert(cand.clone());
                json_inv_targets.push((cand.clone(), s));
                Some(cand)
            };
            MirStruct {
                name: s.name.clone(),
                linear: s.linear,
                value: s.value,
                fields,
                field_json,
                json_inv_fn,
            }
        })
        .collect();

    let enums: Vec<MirEnum> = prog
        .enums
        .iter()
        .map(|e| MirEnum {
            name: e.name.clone(),
            json_case: e.json_case.unwrap_or(EnumJsonCase::Exact),
            variants: e
                .variants
                .iter()
                .map(|v| {
                    (
                        v.name.clone(),
                        v.fields
                            .iter()
                            .map(|t| lower_tuple_type(t, &mut tuple_structs, &mut tuple_order))
                            .collect(),
                    )
                })
                .collect(),
        })
        .collect();

    let mut funcs: Vec<MirFunc> = all_func_defs
        .iter()
        .map(|(name, f)| {
            lower_func(
                name.clone(),
                f,
                &structs_map,
                &enums_map,
                &enum_index,
                &funcs_map,
                type_info,
                &mut tuple_structs,
                &mut tuple_order,
                &mut inv_helpers,
                &mut inv_helper_names,
                facts,
            )
        })
        .collect();

    let tests: Vec<MirTest> = prog
        .tests
        .iter()
        .map(|t| {
            let mut ctx = LowerCtx::new(
                &structs_map,
                &enums_map,
                &enum_index,
                &funcs_map,
                type_info,
                &mut tuple_structs,
                &mut tuple_order,
                &mut inv_helpers,
                &mut inv_helper_names,
                Type::Void,
                true,
                facts,
                t.name.clone(),
            );
            let mut body = Vec::new();
            let fake_clock_ms = t
                .providers
                .iter()
                .find(|p| p.name == "fake_clock")
                .and_then(|p| p.args.first())
                .map(|start| {
                    body.push(MirStmt::Expr(MirExpr {
                        line: t.line,
                        kind: MirExprKind::Intrinsic {
                            name: "advance_clock".into(),
                            args: vec![ctx.lower_expr(start)],
                        },
                        ty: Type::Void,
                    }));
                    0
                });
            if let Some(seed_expr) = t
                .providers
                .iter()
                .find(|p| p.name == "rand")
                .and_then(|p| p.args.first())
            {
                body.push(MirStmt::Expr(MirExpr {
                    line: t.line,
                    kind: MirExprKind::Intrinsic {
                        name: "set_rand_seed".into(),
                        args: vec![ctx.lower_expr(seed_expr)],
                    },
                    ty: Type::Void,
                }));
            }
            body.extend(ctx.lower_stmts(&t.body));
            MirTest {
                line: t.line,
                name: t.name.clone(),
                fake_clock_ms,
                locals: ctx.locals,
                #[cfg(test)]
                growing_elements: ctx.growing_elements,
                body,
            }
        })
        .collect();

    let fuzzes: Vec<MirFuzz> = prog
        .fuzzes
        .iter()
        .map(|fz| {
            let mut ctx = LowerCtx::new(
                &structs_map,
                &enums_map,
                &enum_index,
                &funcs_map,
                type_info,
                &mut tuple_structs,
                &mut tuple_order,
                &mut inv_helpers,
                &mut inv_helper_names,
                Type::Void,
                false,
                facts,
                fz.name.clone(),
            );
            let mut params = Vec::with_capacity(fz.params.len());
            for p in &fz.params {
                let pty = ctx.lower_ty(&p.ty);
                let local = ctx.alloc_local(p.name.clone(), pty.clone(), true, false);
                params.push(MirFuzzParam {
                    local,
                    name: p.name.clone(),
                    ty: pty,
                    range: p.range.map(|(lo, hi)| (lo as i64, hi as i64)),
                });
            }
            let body = ctx.lower_stmts(&fz.body);
            MirFuzz {
                line: fz.line,
                name: fz.name.clone(),
                params,
                locals: ctx.locals,
                body,
            }
        })
        .collect();

    for (inv_name, sd) in json_inv_targets {
        funcs.push(lower_struct_json_inv_func(
            inv_name,
            sd,
            &structs_map,
            &enums_map,
            &enum_index,
            &funcs_map,
            type_info,
            &mut tuple_structs,
            &mut tuple_order,
            &mut inv_helpers,
            &mut inv_helper_names,
            facts,
        ));
    }

    for name in tuple_order {
        if let Some(sd) = tuple_structs.remove(&name) {
            structs.push(sd);
        }
    }

    funcs.extend(inv_helpers);

    MirProgram { uses_systems: type_info.uses_systems, structs, enums, funcs, tests, fuzzes }
}

#[cfg(test)]
mod eval_order_tests {
    use std::sync::Arc;

    fn run_tests(src: &str) {
        let tokens = crate::lexer::lex(src).expect("lex succeeds");
        let mut prog = crate::parser::Parser::new(tokens).parse_program().expect("parse succeeds");
        let expr_count = crate::ast::assign_expr_ids(&mut prog);
        let (diags, type_info, concrete) = crate::check::check_program(&prog, expr_count);
        assert!(diags.is_empty(), "unexpected diagnostics: {diags:?}");
        let mir_prog = crate::mir::lower_program(&concrete, &type_info);
        let bm = Arc::new(crate::vm::compile_vm(&mir_prog));
        assert!(!bm.tests.is_empty());
        for t in &bm.tests {
            match crate::vm::exec_test(&bm, t, 5000) {
                crate::vm::TestOutcome::Pass => {}
                crate::vm::TestOutcome::Fail(e) => panic!("test `{}` failed: {e}", t.name),
                crate::vm::TestOutcome::Timeout(ms) => panic!("test `{}` timed out after {ms}ms", t.name),
            }
        }
    }

    #[test]
    fn indexed_read_captures_base_before_match_index() {
        let src = r#"
fn replace(mut xs: [i64]) -> i64 {
    xs = [22]
    return 0
}

fn read_before_replace() -> i64 {
    let mut xs = [10]
    return xs[match Some(1) {
        Some(_) => replace(mut xs),
        None => 0,
    }]
}

test "indexed read uses the original base" {
    assert read_before_replace() == 10
}
"#;
        run_tests(src);
    }

    #[test]
    fn mutable_call_args_resolve_indices_once_in_order() {
        let src = r#"
fn next(mut i: i64) -> i64 {
    i += 1
    return i
}

fn change(mut x: i64) {
    x = 42
}

fn set(mut x: i64, value: i64) {
    x = value
}

fn set_from_earlier(value: i64, mut x: i64) {
    x = value
}

test "mutable argument index runs once" {
    let mut i = 0
    let mut xs = [0, 0, 0]
    change(mut xs[match Some(1) {
        Some(_) => next(mut i),
        None => 0,
    }])
    assert i == 1
    assert xs[1] == 42
}

test "mutable argument keeps its index across a later match" {
    let mut i = 0
    let mut xs = [0, 0]
    set(mut xs[i], match Some(1) {
        Some(_) => next(mut i) * 42,
        None => 0,
    })
    assert i == 1
    assert xs[0] == 42
    assert xs[1] == 0
}

test "earlier value argument is evaluated before mutable index" {
    let mut i = 0
    let mut xs = [42, 42]
    set_from_earlier(i, mut xs[match Some(1) {
        Some(_) => next(mut i),
        None => 0,
    }])
    assert i == 1
    assert xs[1] == 0
}

test "nested mutable indices are captured from left to right" {
    let mut i = 0
    let mut xs = [[0, 0], [0, 0]]
    change(mut xs[i][match Some(1) {
        Some(_) => next(mut i),
        None => 0,
    }])
    assert i == 1
    assert xs[0][1] == 42
    assert xs[1][1] == 0
}
"#;
        run_tests(src);
    }

    #[test]
    fn mutable_method_args_and_receiver_resolve_indices_once_in_order() {
        let src = r#"
struct Setter {
    value: i64
}

impl Setter {
    fn set(self, mut x: i64, value: i64) {
        x = self.value + value
    }

    fn update(mut self, value: i64) {
        self.value = value
    }
}

fn next(mut i: i64) -> i64 {
    i += 1
    return i
}

test "method argument index runs once" {
    let setter = Setter(value: 42)
    let mut i = 0
    let mut xs = [0, 0, 0]
    setter.set(mut xs[match Some(1) {
        Some(_) => next(mut i),
        None => 0,
    }], 0)
    assert i == 1
    assert xs[1] == 42
}

test "method argument keeps its index across a later match" {
    let setter = Setter(value: 41)
    let mut i = 0
    let mut xs = [0, 0]
    setter.set(mut xs[i], match Some(1) {
        Some(_) => next(mut i),
        None => 0,
    })
    assert i == 1
    assert xs[0] == 42
    assert xs[1] == 0
}

test "mutable receiver index runs once before a later match" {
    let mut i = 0
    let mut setters = [Setter(value: 0), Setter(value: 0), Setter(value: 0)]
    setters[match Some(1) {
        Some(_) => next(mut i),
        None => 0,
    }].update(match Some(1) {
        Some(_) => next(mut i) * 21,
        None => 0,
    })
    assert i == 2
    assert setters[1].value == 42
    assert setters[2].value == 0
}
"#;
        run_tests(src);
    }

    #[test]
    fn call_args_evaluate_before_match_arg_side_effects() {
        let src = r#"
fn bump(mut log: [i64], v: i64) -> i64 {
    log.push(v)
    return v
}

fn both(a: i64, b: i64) -> i64 {
    return a + b
}

test "call args left to right with match arg" {
    let mut log: [i64] = []
    let r = both(bump(log, 1), match 0 {
        0 => bump(log, 2),
        _ => bump(log, 3),
    })
    assert r == 3
    assert log.len() == 2
    assert log[0] == 1
    assert log[1] == 2
}
"#;
        run_tests(src);
    }

    #[test]
    fn struct_lit_fields_evaluate_in_written_order() {
        let src = r#"
struct Pair {
    a: i64
    b: i64
}

fn bump(mut log: [i64], v: i64) -> i64 {
    log.push(v)
    return v
}

test "struct literal written order differs from declaration order" {
    let mut log: [i64] = []
    let p = Pair(b: bump(log, 1), a: bump(log, 2))
    assert p.b == 1
    assert p.a == 2
    assert log.len() == 2
    assert log[0] == 1
    assert log[1] == 2
}
"#;
        run_tests(src);
    }

    #[test]
    fn binary_and_or_keep_short_circuiting_with_match_rhs() {
        let src = r#"
fn bump(mut log: [i64], v: i64) -> bool {
    log.push(v)
    return true
}

fn bump_int(mut log: [i64], v: i64) -> i64 {
    log.push(v)
    return v
}

test "and short circuits before match rhs" {
    let mut log: [i64] = []
    let r = false and match 0 {
        0 => bump(log, 1),
        _ => bump(log, 2),
    }
    assert r == false
    assert log.len() == 0
}

test "or and binop left to right" {
    let mut log: [i64] = []
    let r = 1 + match 0 {
        0 => bump_int(log, 1),
        _ => 0,
    }
    assert r == 2
    assert log.len() == 1
    assert log[0] == 1
}
"#;
        run_tests(src);
    }

    #[test]
    fn list_tuple_map_index_evaluate_left_to_right() {
        let src = r#"
fn bump(mut log: [i64], v: i64) -> i64 {
    log.push(v)
    return v
}

test "list literal elements ordered" {
    let mut log: [i64] = []
    let xs = [bump(log, 1), match 0 {
        0 => bump(log, 2),
        _ => bump(log, 3),
    }]
    assert xs.len() == 2
    assert log[0] == 1
    assert log[1] == 2
}

test "index base before index side effect" {
    let mut log: [i64] = []
    let base = [bump(log, 1), match 0 {
        0 => bump(log, 2),
        _ => bump(log, 3),
    }]
    let i = [0, 1]
    let v = base[match 0 {
        0 => 1,
        _ => 0,
    }]
    assert v == 2
    assert log[0] == 1
    assert log[1] == 2
    assert i[1] == 1
}

fn tick(mut i: i64, mut log: [i64], tag: i64) -> i64 {
    i += 1
    log.push(tag)
    return i
}

test "local read before mutating match rhs" {
    let mut i = 0
    let mut log: [i64] = []
    let r = i * 10 + match Some(42) {
        Some(_) => tick(mut i, log, 1)
        None => 0
    }
    assert r == 1
    assert i == 1
    assert log.len() == 1
}

test "index assign evaluates index before mutating match rhs" {
    let mut i = 0
    let xs = [0, 0, 0]
    let mut log: [i64] = []
    xs[tick(mut i, log, 1)] = match Some(1) {
        Some(_) => tick(mut i, log, 2) * 10
        None => 0
    }
    assert xs[1] == 20
    assert xs[2] == 0
    assert log[0] == 1
    assert log[1] == 2
}
"#;
        run_tests(src);
    }

    #[test]
    fn recursive_enum_and_struct_invariants_lower_without_overflow() {
        let src = r#"
struct Pos { x: i64; invariant x > 0 }
enum Tree { Leaf(Pos); Branch([Tree]) }
struct Node { val: Pos; kids: [Edge] }
enum Edge { Go(Node); Empty }

fn total(t: Tree) -> i64 {
    match t {
        Tree.Leaf(p) => { return p.x }
        Tree.Branch(xs) => {
            let mut acc = 0
            for item in xs { acc = acc + total(item) }
            return acc
        }
    }
}

fn count_nodes(n: Node) -> i64 {
    let mut c = n.val.x
    for e in n.kids {
        match e {
            Edge.Go(child) => { c = c + count_nodes(child) }
            Edge.Empty => {}
        }
    }
    return c
}

test "recursive enum and mutually recursive struct invariants run" {
    let t = Tree.Branch([Tree.Leaf(Pos(x: 3)), Tree.Branch([Tree.Leaf(Pos(x: 4)), Tree.Branch([])])])
    assert total(t) == 7
    let n = Node(val: Pos(x: 5), kids: [Edge.Go(Node(val: Pos(x: 2), kids: [Edge.Empty])), Edge.Empty])
    assert count_nodes(n) == 7
}
"#;
        run_tests(src);
    }

    #[test]
    fn recursive_invariant_helper_names_never_collide_with_user_functions() {
        let src = r#"
fn __magic_inv_check_0() -> i64 { return 8 }
struct Pos { x: i64; invariant x > 0 }
struct NodeA { val: Pos; kids: [EdgeA] }
enum EdgeA { Go(NodeA); Empty }
struct NodeB { val: Pos; kids: [EdgeB] }
enum EdgeB { Go(NodeB); Empty }

fn read_a(n: NodeA) -> i64 { return n.val.x }
fn read_b(n: NodeB) -> i64 { return n.val.x }

test "multiple recursive types with occupied helper suffix 0 stay distinct" {
    assert __magic_inv_check_0() == 8
    let a = NodeA(val: Pos(x: 3), kids: [EdgeA.Empty])
    let b = NodeB(val: Pos(x: 4), kids: [EdgeB.Empty])
    assert read_a(a) + read_b(b) == 7
}
"#;
        run_tests(src);
    }

    #[test]
    fn while_condition_re_evaluates_spilled_mutating_operands_every_iteration() {
        let src = r#"
fn step(mut n: i64) -> bool {
    n = n + 1
    return n < 2
}

test "while condition with equality and logical ops re-evaluates mutating calls" {
    let mut n = 0
    let mut visits = 0
    while step(mut n) == true {
        visits = visits + 1
        if visits == 3 { assert false }
    }
    assert n == 2
    assert visits == 1

    let mut m = 0
    let mut v2 = 0
    while step(mut m) and true {
        v2 = v2 + 1
        if v2 == 3 { assert false }
    }
    assert m == 2
    assert v2 == 1
}
"#;
        run_tests(src);
    }
}
