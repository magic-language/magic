use super::*;
use std::collections::{HashMap, HashSet};

const MAX_VAL_DEPTH: usize = 6;
const MAX_FRESH_CHAIN: usize = 12;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum PathSeg {
    Field(String),
    Elem,
    Variant(String, usize),
    Any,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Loc {
    Param(usize, Vec<PathSeg>),
    Fresh(Vec<usize>),
    Lock(usize),
    SharedParam,
    StringView,
    View(Box<Loc>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum AliasKey {
    Loc(Loc),
    Var(usize),
}

fn extend_fresh_chain(chain: &[usize], call_id: Option<usize>) -> Vec<usize> {
    let Some(call_id) = call_id else {
        return chain.to_vec();
    };
    if chain.contains(&call_id) {
        return chain.to_vec();
    }
    let max_prev_tail = MAX_FRESH_CHAIN - 4;
    if chain.len() >= 4 && chain[2] == 0 {
        let mut next = vec![chain[0], chain[1], 0];
        let tail_start = if chain.len() > 3 + max_prev_tail {
            chain.len() - max_prev_tail
        } else {
            3
        };
        next.extend_from_slice(&chain[tail_start..]);
        next.push(call_id);
        return next;
    }
    let mut next = chain.to_vec();
    if next.len() >= MAX_FRESH_CHAIN {
        let tail_start = next.len() - max_prev_tail;
        let mut folded = vec![next[0], next[1], 0];
        folded.extend_from_slice(&next[tail_start..]);
        folded.push(call_id);
        return folded;
    }
    next.push(call_id);
    next
}

fn append_param_seg(loc: &Loc, seg: PathSeg) -> Loc {
    match loc {
        Loc::Param(i, path) => {
            if path.last() == Some(&PathSeg::Any) {
                return loc.clone();
            }
            let mut next = path.clone();
            if next.len() >= MAX_VAL_DEPTH {
                next.push(PathSeg::Any);
            } else {
                next.push(seg);
            }
            Loc::Param(*i, next)
        }
        _ => loc.clone(),
    }
}

fn paths_overlap(a: &[PathSeg], b: &[PathSeg]) -> bool {
    for (sa, sb) in a.iter().zip(b.iter()) {
        if *sa == PathSeg::Any || *sb == PathSeg::Any {
            return true;
        }
        if sa != sb {
            return false;
        }
    }
    true
}

fn keys_overlap(a: &HashSet<AliasKey>, b: &HashSet<AliasKey>) -> bool {
    if !a.is_disjoint(b) {
        return true;
    }
    for ka in a {
        if let AliasKey::Loc(Loc::Param(ia, _)) = ka {
            for kb in b {
                if let AliasKey::Loc(Loc::Param(ib, _)) = kb {
                    if ia == ib {
                        return true;
                    }
                }
            }
        }
    }
    false
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct AbsVal {
    locs: HashSet<Loc>,
    fields: HashMap<String, AbsVal>,
}

impl AbsVal {
    fn single(loc: Loc) -> Self {
        let mut locs = HashSet::new();
        locs.insert(loc);
        Self {
            locs,
            fields: HashMap::new(),
        }
    }

    fn is_empty(&self) -> bool {
        self.locs.is_empty() && self.fields.values().all(AbsVal::is_empty)
    }

    fn cap_depth(&mut self, remaining: usize) {
        if remaining == 0 {
            if !self.fields.is_empty() {
                let mut flat = HashSet::new();
                for v in self.fields.values() {
                    v.collect_locs(&mut flat);
                }
                self.fields.clear();
                for loc in flat {
                    self.locs.insert(append_param_seg(&loc, PathSeg::Any));
                }
            }
            return;
        }
        for v in self.fields.values_mut() {
            v.cap_depth(remaining - 1);
        }
    }

    fn join(&mut self, other: &AbsVal) -> bool {
        self.join_depth(other, MAX_VAL_DEPTH)
    }

    fn join_depth(&mut self, other: &AbsVal, remaining: usize) -> bool {
        let mut changed = false;
        if remaining == 0 {
            let mut flat = HashSet::new();
            other.collect_locs(&mut flat);
            for loc in flat {
                let collapsed = append_param_seg(&loc, PathSeg::Any);
                if self.locs.insert(collapsed) {
                    changed = true;
                }
            }
            if !self.fields.is_empty() {
                self.cap_depth(0);
                changed = true;
            }
            return changed;
        }
        for loc in &other.locs {
            if self.locs.insert(loc.clone()) {
                changed = true;
            }
        }
        for (k, v) in &other.fields {
            if v.is_empty() {
                continue;
            }
            let entry = self.fields.entry(k.clone()).or_default();
            if entry.join_depth(v, remaining - 1) {
                changed = true;
            }
        }
        changed
    }

    fn collect_locs(&self, out: &mut HashSet<Loc>) {
        out.extend(self.locs.iter().cloned());
        for v in self.fields.values() {
            v.collect_locs(out);
        }
    }

    fn all_locs(&self) -> HashSet<Loc> {
        let mut out = HashSet::new();
        self.collect_locs(&mut out);
        out
    }

    fn project_field(&self, field: &str) -> AbsVal {
        let mut out = self.fields.get(field).cloned().unwrap_or_default();
        for loc in &self.locs {
            out.locs.insert(append_param_seg(loc, PathSeg::Field(field.to_string())));
        }
        out
    }

    fn wrap(self, variant: &str) -> AbsVal {
        if self.is_empty() {
            return self;
        }
        AbsVal { locs: HashSet::new(), fields: HashMap::from([(format!("__v:{variant}:0"), self)]) }
    }

    fn project_variant(&self, variant: &str, idx: usize) -> AbsVal {
        let vkey = format!("__v:{variant}:{idx}");
        let mut out = self.fields.get(&vkey).cloned().unwrap_or_default();
        for loc in &self.locs {
            out.locs.insert(append_param_seg(loc, PathSeg::Variant(variant.to_string(), idx)));
        }
        out
    }

    fn set_field_path(&mut self, path: &[&str], mut val: AbsVal) {
        if path.is_empty() {
            val.cap_depth(MAX_VAL_DEPTH);
            *self = val;
            return;
        }
        let head = path[0];
        if path.len() == 1 {
            val.cap_depth(MAX_VAL_DEPTH.saturating_sub(1));
            self.fields.insert(head.to_string(), val);
            return;
        }
        self.fields
            .entry(head.to_string())
            .or_default()
            .set_field_path(&path[1..], val);
        self.cap_depth(MAX_VAL_DEPTH);
    }

    fn join_field_path(&mut self, path: &[&str], val: &AbsVal) {
        if path.is_empty() {
            self.join(val);
            return;
        }
        let head = path[0];
        self.fields
            .entry(head.to_string())
            .or_default()
            .join_field_path(&path[1..], val);
        self.cap_depth(MAX_VAL_DEPTH);
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct FuncSummary {
    writes: HashSet<Loc>,
    mut_places: HashSet<usize>,
    ret: AbsVal,
    published: AbsVal,
    mut_rebind: Vec<Option<AbsVal>>,
    param_stores: HashMap<Loc, AbsVal>,
    fresh_stores: HashMap<Vec<usize>, AbsVal>,
    fresh_can_store: HashMap<Vec<usize>, bool>,
}

impl FuncSummary {
    fn join(&mut self, other: &FuncSummary) -> bool {
        let count = self.writes.len() + self.mut_places.len();
        self.writes.extend(other.writes.iter().cloned());
        self.mut_places.extend(&other.mut_places);
        let mut changed = self.ret.join(&other.ret);
        changed |= self.published.join(&other.published);
        changed |= self.writes.len() + self.mut_places.len() != count;
        if self.mut_rebind.len() < other.mut_rebind.len() {
            self.mut_rebind.resize(other.mut_rebind.len(), None);
            changed = true;
        }
        for (i, opt) in other.mut_rebind.iter().enumerate() {
            if let Some(ov) = opt {
                match &mut self.mut_rebind[i] {
                    Some(sv) => {
                        if sv.join(ov) {
                            changed = true;
                        }
                    }
                    None => {
                        if !ov.is_empty() {
                            self.mut_rebind[i] = Some(ov.clone());
                            changed = true;
                        }
                    }
                }
            }
        }
        for (k, v) in &other.param_stores {
            if v.is_empty() {
                continue;
            }
            if self.param_stores.entry(k.clone()).or_default().join(v) {
                changed = true;
            }
        }
        for (slot, v) in &other.fresh_stores {
            if v.is_empty() {
                continue;
            }
            if self.fresh_stores.entry(slot.clone()).or_default().join(v) {
                changed = true;
            }
        }
        for (slot, &cs) in &other.fresh_can_store {
            let entry = self.fresh_can_store.entry(slot.clone()).or_insert(false);
            if cs && !*entry {
                *entry = true;
                changed = true;
            }
        }
        changed
    }

    fn is_strong_rebind(&self, param_idx: usize) -> bool {
        let Some(Some(val)) = self.mut_rebind.get(param_idx) else {
            return false;
        };
        if val.is_empty() {
            return false;
        }
        !val.all_locs().iter().any(|loc| {
            matches!(loc, Loc::Param(i, path) if *i == param_idx && path.is_empty())
        })
    }
}

struct AliasProg<'a> {
    type_info: &'a TypeInfo,
    structs: HashMap<String, &'a StructDef>,
    enums: HashMap<String, &'a EnumDef>,
    funcs: HashMap<String, &'a FuncDef>,
    display_names: HashMap<String, String>,
    single_call_names: HashSet<String>,
}

fn count_calls_in_expr(expr: &Expr, counts: &mut HashMap<String, usize>) {
    match &expr.kind {
        ExprKind::Var(name) => {
            *counts.entry(name.clone()).or_insert(0) += 1;
        }
        ExprKind::Call(name, _, args) => {
            *counts.entry(name.clone()).or_insert(0) += 1;
            if let Some(short) = name.rsplit("__").next() {
                if short != name {
                    *counts.entry(short.to_string()).or_insert(0) += 1;
                }
            }
            for a in args {
                count_calls_in_expr(&a.expr, counts);
            }
        }
        ExprKind::MethodCall(base, method, args) => {
            *counts.entry(method.clone()).or_insert(0) += 1;
            count_calls_in_expr(base, counts);
            for a in args {
                count_calls_in_expr(&a.expr, counts);
            }
        }
        ExprKind::Pipe(lhs, rhs) => {
            count_calls_in_expr(lhs, counts);
            count_calls_in_expr(rhs, counts);
        }
        ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) => {
            count_calls_in_expr(a, counts);
            count_calls_in_expr(b, counts);
        }
        ExprKind::Unary(_, e)
        | ExprKind::Field(e, _)
        | ExprKind::Try(e)
        | ExprKind::Old(e) => count_calls_in_expr(e, counts),
        ExprKind::Slice(b, s, e) => {
            count_calls_in_expr(b, counts);
            if let Some(x) = s {
                count_calls_in_expr(x, counts);
            }
            if let Some(x) = e {
                count_calls_in_expr(x, counts);
            }
        }
        ExprKind::ListLit(xs, _) | ExprKind::TupleLit(xs) => {
            for x in xs {
                count_calls_in_expr(x, counts);
            }
        }
        ExprKind::Interp(parts) => {
            for p in parts {
                if let InterpPart::Expr(e) = p {
                    count_calls_in_expr(e, counts);
                }
            }
        }
        ExprKind::MapLit(ps) => {
            for (k, v) in ps {
                count_calls_in_expr(k, counts);
                count_calls_in_expr(v, counts);
            }
        }
        ExprKind::StructLit(_, _, fs) => {
            for (_, v) in fs {
                count_calls_in_expr(v, counts);
            }
        }
        ExprKind::If(c, t, e) => {
            count_calls_in_expr(c, counts);
            count_calls_in_expr(t, counts);
            if let Some(x) = e {
                count_calls_in_expr(x, counts);
            }
        }
        ExprKind::Match(s, arms) => {
            count_calls_in_expr(s, counts);
            for arm in arms {
                count_calls_in_stmts(&arm.stmts, counts);
                if let Some(v) = &arm.value {
                    count_calls_in_expr(v, counts);
                }
            }
        }
        ExprKind::Lock { mutex, stmts, value, .. } => {
            count_calls_in_expr(mutex, counts);
            count_calls_in_stmts(stmts, counts);
            if let Some(v) = value {
                count_calls_in_expr(v, counts);
            }
        }
        ExprKind::Lambda(_, body) => count_calls_in_expr(body, counts),
        ExprKind::Quantifier { start, end, body, .. } => {
            count_calls_in_expr(start, counts);
            count_calls_in_expr(end, counts);
            count_calls_in_expr(body, counts);
        }
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::RawStr(_, _)
        | ExprKind::TypeRef(_, _) => {}
    }
}

fn count_calls_in_stmts(stmts: &[Stmt], counts: &mut HashMap<String, usize>) {
    for s in stmts {
        match &s.kind {
            StmtKind::Let(_, _, _, e) | StmtKind::ScopedLet(_, _, _, e)
            | StmtKind::LetTuple(_, _, e)
            | StmtKind::Assign(_, e)
            | StmtKind::Expr(e)
            | StmtKind::Assert(e) => count_calls_in_expr(e, counts),
            StmtKind::FieldAssign(b, _, r) => {
                count_calls_in_expr(b, counts);
                count_calls_in_expr(r, counts);
            }
            StmtKind::IndexAssign(b, i, r) => {
                count_calls_in_expr(b, counts);
                count_calls_in_expr(i, counts);
                count_calls_in_expr(r, counts);
            }
            StmtKind::CompoundAssign(t, _, r) => {
                match t {
                    CompoundTarget::Var(_) => {}
                    CompoundTarget::Field(b, _) => count_calls_in_expr(b, counts),
                    CompoundTarget::Index(b, i) => {
                        count_calls_in_expr(b, counts);
                        count_calls_in_expr(i, counts);
                    }
                }
                count_calls_in_expr(r, counts);
            }
            StmtKind::Return(opt) => {
                if let Some(e) = opt {
                    count_calls_in_expr(e, counts);
                }
            }
            StmtKind::If(c, t, e) => {
                count_calls_in_expr(c, counts);
                count_calls_in_stmts(t, counts);
                count_calls_in_stmts(e, counts);
            }
            StmtKind::While(c, invs, b) => {
                count_calls_in_expr(c, counts);
                for inv in invs {
                    count_calls_in_expr(inv, counts);
                }
                count_calls_in_stmts(b, counts);
            }
            StmtKind::WhileLet { expr, body, .. } => {
                count_calls_in_expr(expr, counts);
                count_calls_in_stmts(body, counts);
            }
            StmtKind::For(_, it, invs, b) => {
                count_calls_in_expr(it, counts);
                for inv in invs {
                    count_calls_in_expr(inv, counts);
                }
                count_calls_in_stmts(b, counts);
            }
            StmtKind::ForRange(_, st, en, _, invs, b) => {
                count_calls_in_expr(st, counts);
                count_calls_in_expr(en, counts);
                for inv in invs {
                    count_calls_in_expr(inv, counts);
                }
                count_calls_in_stmts(b, counts);
            }
            StmtKind::Match(s, arms) => {
                count_calls_in_expr(s, counts);
                for arm in arms {
                    count_calls_in_stmts(&arm.body, counts);
                }
            }
            StmtKind::Handle(_, provider, body) => {
                count_calls_in_expr(provider, counts);
                count_calls_in_stmts(body, counts);
            }
            StmtKind::Arena(b) | StmtKind::Scope(b) | StmtKind::Defer(b) | StmtKind::Block(b) => {
                count_calls_in_stmts(b, counts);
            }
            StmtKind::Lock { mutex, body, .. } => {
                count_calls_in_expr(mutex, counts);
                count_calls_in_stmts(body, counts);
            }
            StmtKind::Spawn(name, args) => {
                *counts.entry(name.clone()).or_insert(0) += 1;
                for a in args {
                    count_calls_in_expr(&a.expr, counts);
                }
            }
            StmtKind::Break | StmtKind::Continue => {}
        }
    }
}

impl<'a> AliasProg<'a> {
    fn new(prog: &'a Program, type_info: &'a TypeInfo) -> Self {
        let mut structs = HashMap::new();
        for sd in &prog.structs {
            structs.insert(sd.name.clone(), sd);
        }
        let mut enums = HashMap::new();
        for ed in &prog.enums {
            enums.insert(ed.name.clone(), ed);
        }
        let mut funcs = HashMap::new();
        let mut display_names = HashMap::new();
        let mut call_counts: HashMap<String, usize> = HashMap::new();
        for f in &prog.funcs {
            funcs.insert(f.name.clone(), f);
            display_names.insert(f.name.clone(), type_info.source_labels.get(&f.name).cloned().unwrap_or_else(|| demangle_module_name(&f.name).to_string()));
            count_calls_in_stmts(&f.body, &mut call_counts);
        }
        for imp in &prog.impls {
            let base = demangle_module_name(&imp.struct_name);
            for m in &imp.methods {
                let key = format!("{}__{}", imp.struct_name, m.name);
                funcs.insert(key.clone(), m);
                let label = type_info.source_labels.get(&key).cloned().unwrap_or_else(|| format!("{base}.{}", m.name));
                display_names.insert(key, label);
                count_calls_in_stmts(&m.body, &mut call_counts);
            }
        }
        for t in &prog.tests {
            count_calls_in_stmts(&t.body, &mut call_counts);
        }
        let single_call_names: HashSet<String> = call_counts
            .into_iter()
            .filter_map(|(k, c)| if c == 1 { Some(k) } else { None })
            .collect();
        Self {
            type_info,
            structs,
            enums,
            funcs,
            display_names,
            single_call_names,
        }
    }

    fn has_shared_rec(&self, ty: &Type, visited: &mut HashSet<String>) -> bool {
        match ty {
            Type::List(_)
            | Type::Map(_, _)
            | Type::Set(_)
            | Type::Pool(_)
            | Type::Table(_)
            | Type::StrBuf
            | Type::BytesView
            | Type::StrView
            | Type::Mutex(_) => true,
            Type::Option(inner) => self.has_shared_rec(inner, visited),
            Type::Result(ok, err) => self.has_shared_rec(ok, visited) || self.has_shared_rec(err, visited),
            Type::Tuple(elems) => elems.iter().any(|t| self.has_shared_rec(t, visited)),
            Type::Struct(name) => {
                if !visited.insert(format!("S:{name}")) {
                    return false;
                }
                self.structs
                    .get(name)
                    .is_some_and(|sd| sd.fields.iter().any(|f| self.has_shared_rec(&f.ty, visited)))
            }
            Type::Enum(name) => {
                if !visited.insert(format!("E:{name}")) {
                    return false;
                }
                self.enums.get(name).is_some_and(|ed| {
                    ed.variants
                        .iter()
                        .any(|v| v.fields.iter().any(|ft| self.has_shared_rec(ft, visited)))
                })
            }
            _ => false,
        }
    }

    fn has_shared(&self, ty: &Type) -> bool {
        self.has_shared_rec(ty, &mut HashSet::new())
    }

    fn can_store_shared_rec(&self, ty: &Type, visited: &mut HashSet<String>) -> bool {
        match ty {
            Type::Unknown => true,
            Type::List(elem) | Type::Set(elem) | Type::Pool(elem) | Type::Table(elem) => {
                **elem == Type::Unknown || self.has_shared(elem)
            }
            Type::Map(_, val) => **val == Type::Unknown || self.has_shared(val),
            Type::Option(inner) | Type::Mutex(inner) => self.can_store_shared_rec(inner, visited),
            Type::Result(ok, err) => {
                self.can_store_shared_rec(ok, visited) || self.can_store_shared_rec(err, visited)
            }
            Type::Tuple(elems) => elems.iter().any(|t| self.can_store_shared_rec(t, visited)),
            Type::Struct(name) => {
                if !visited.insert(format!("S:{name}")) {
                    return false;
                }
                self.structs
                    .get(name)
                    .is_some_and(|sd| sd.fields.iter().any(|f| self.can_store_shared_rec(&f.ty, visited)))
            }
            Type::Enum(name) => {
                if !visited.insert(format!("E:{name}")) {
                    return false;
                }
                self.enums.get(name).is_some_and(|ed| {
                    ed.variants
                        .iter()
                        .any(|v| v.fields.iter().any(|ft| self.can_store_shared_rec(ft, visited)))
                })
            }
            _ => false,
        }
    }

    fn can_store_shared(&self, ty: &Type) -> bool {
        self.can_store_shared_rec(ty, &mut HashSet::new())
    }

    fn elem_type_of<'b>(&self, ty: &'b Type) -> Option<&'b Type> {
        match ty {
            Type::List(e) | Type::Set(e) | Type::Pool(e) | Type::Table(e) => Some(e),
            Type::Map(_, v) => Some(v),
            _ => None,
        }
    }

    fn build_param_val(
        &self,
        param_idx: usize,
        path: Vec<PathSeg>,
        ty: &Type,
        include_shared_param: bool,
        loc_can_store: &mut HashMap<Loc, bool>,
    ) -> AbsVal {
        if !self.has_shared(ty) {
            return AbsVal::default();
        }
        if path.len() < MAX_VAL_DEPTH {
            match ty {
                Type::Tuple(elems) => {
                    let mut out = AbsVal::default();
                    for (idx, ety) in elems.iter().enumerate() {
                        if self.has_shared(ety) {
                            let mut sub_path = path.clone();
                            let key = idx.to_string();
                            sub_path.push(PathSeg::Field(key.clone()));
                            let sub = self.build_param_val(
                                param_idx,
                                sub_path,
                                ety,
                                include_shared_param,
                                loc_can_store,
                            );
                            out.fields.insert(key, sub);
                        }
                    }
                    return out;
                }
                Type::Struct(sname) => {
                    if let Some(sd) = self.structs.get(sname) {
                        let mut out = AbsVal::default();
                        for f in &sd.fields {
                            if self.has_shared(&f.ty) {
                                let mut sub_path = path.clone();
                                sub_path.push(PathSeg::Field(f.name.clone()));
                                let sub = self.build_param_val(
                                    param_idx,
                                    sub_path,
                                    &f.ty,
                                    include_shared_param,
                                    loc_can_store,
                                );
                                out.fields.insert(f.name.clone(), sub);
                            }
                        }
                        return out;
                    }
                }
                _ => {}
            }
        }
        let mut final_path = path;
        if final_path.len() >= MAX_VAL_DEPTH && matches!(ty, Type::Tuple(_) | Type::Struct(_)) {
            final_path.push(PathSeg::Any);
        }
        let loc = Loc::Param(param_idx, final_path);
        loc_can_store.insert(loc.clone(), self.can_store_shared(ty));
        let mut val = AbsVal::single(loc);
        if include_shared_param {
            val.locs.insert(Loc::SharedParam);
        }
        val
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flow {
    Fallthrough,
    Jump,
}

#[derive(Clone, Debug, Default)]
struct Env {
    bindings: HashMap<String, usize>,
    values: HashMap<usize, AbsVal>,
}

#[derive(Clone)]
struct DeferEntry {
    bindings: HashMap<String, usize>,
    body: Vec<Stmt>,
}

struct LoopFrame {
    defer_depth: usize,
    backedges: Vec<HashMap<usize, AbsVal>>,
    exits: Vec<HashMap<usize, AbsVal>>,
}

struct Analyzer<'a> {
    ap: &'a AliasProg<'a>,
    summaries: &'a HashMap<String, FuncSummary>,
    func_label: &'a str,
    param_vars: Vec<(usize, usize, bool)>,
    readonly: HashSet<usize>,
    exclusive: HashSet<usize>,
    line: usize,
    emit_diags: bool,
    diags: &'a mut Vec<Diagnostic>,
    heap_edges: HashMap<Loc, AbsVal>,
    loc_can_store: HashMap<Loc, bool>,
    ret_val: AbsVal,
    published: AbsVal,
    writes: HashSet<Loc>,
    mut_places: HashSet<usize>,
    lock_origins: HashMap<usize, AbsVal>,
    lock_slots: HashMap<usize, usize>,
    exit_mut_params: Vec<Option<AbsVal>>,
    loops: Vec<LoopFrame>,
    defer_scopes: Vec<Vec<DeferEntry>>,
    next_var: usize,
    frozen: Vec<HashSet<AliasKey>>,
}

impl<'a> Analyzer<'a> {
    fn bind_new(&mut self, env: &mut Env, name: String, val: AbsVal) {
        let vid = self.next_var;
        self.next_var += 1;
        env.bindings.insert(name, vid);
        env.values.insert(vid, val);
    }

    fn env_get(env: &Env, name: &str) -> AbsVal {
        env.bindings
            .get(name)
            .and_then(|vid| env.values.get(vid))
            .cloned()
            .unwrap_or_default()
    }

    fn env_set(env: &mut Env, name: &str, val: AbsVal) {
        if let Some(&vid) = env.bindings.get(name) {
            env.values.insert(vid, val);
        }
    }

    fn env_get_mut<'b>(env: &'b mut Env, name: &str) -> Option<&'b mut AbsVal> {
        let vid = *env.bindings.get(name)?;
        env.values.get_mut(&vid)
    }

    fn heap_size(&self) -> usize {
        fn count_val(v: &AbsVal) -> usize {
            v.locs.len() + v.fields.values().map(count_val).sum::<usize>()
        }
        self.heap_edges.values().map(count_val).sum()
    }

    fn expand_locs(&self, initial: HashSet<Loc>) -> HashSet<Loc> {
        let mut out = initial;
        let mut queue: Vec<Loc> = out.iter().cloned().collect();
        while let Some(loc) = queue.pop() {
            if let Some(child) = self.heap_edges.get(&loc) {
                let mut child_locs = HashSet::new();
                child.collect_locs(&mut child_locs);
                for cl in child_locs {
                    if out.insert(cl.clone()) {
                        queue.push(cl);
                    }
                }
            }
            if let Loc::Param(idx, path) = &loc {
                for (hloc, child) in &self.heap_edges {
                    if let Loc::Param(hidx, hpath) = hloc {
                        if hidx == idx && (self.emit_diags || paths_overlap(path, hpath)) {
                            let mut child_locs = HashSet::new();
                            child.collect_locs(&mut child_locs);
                            for cl in child_locs {
                                if out.insert(cl.clone()) {
                                    queue.push(cl);
                                }
                            }
                        }
                    }
                }
            }
        }
        out
    }

    fn expand_val_locs(&self, val: &AbsVal) -> HashSet<Loc> {
        self.expand_locs(val.all_locs())
    }

    fn project_index(&self, base_val: &AbsVal, result_ty: &Type) -> AbsVal {
        if *result_ty != Type::Unknown && !self.ap.has_shared(result_ty) {
            return AbsVal::default();
        }
        let mut out = AbsVal::default();
        let base_locs = base_val.all_locs();
        for loc in &base_locs {
            if let Some(elem_val) = self.heap_edges.get(loc) {
                out.join(elem_val);
            }
            if let Loc::Param(idx, path) = loc {
                for (hloc, elem_val) in &self.heap_edges {
                    if let Loc::Param(hidx, hpath) = hloc {
                        if hidx == idx && hpath != path && (self.emit_diags || paths_overlap(path, hpath)) {
                            out.join(elem_val);
                        }
                    }
                }
                out.locs.insert(append_param_seg(loc, PathSeg::Elem));
            } else if matches!(loc, Loc::SharedParam | Loc::Lock(_)) {
                out.locs.insert(loc.clone());
            }
        }
        out.cap_depth(MAX_VAL_DEPTH);
        out
    }

    fn readonly_origin(&self, locations: impl IntoIterator<Item = Loc>) -> bool {
        locations.into_iter().any(|loc| matches!(loc, Loc::Param(index, _) if self.readonly.contains(&index)))
    }

    fn readonly_error(&mut self, code: &'static str, message: &str) {
        if self.emit_diags && !self.diags.iter().any(|d| d.code == code && d.line == self.line && d.func == self.func_label) {
            err(self.diags, code, self.line, self.func_label, message);
        }
    }

    fn check_escape(&mut self, value: &AbsVal) {
        if !self.readonly.is_empty() && self.readonly_origin(self.expand_val_locs(value)) {
            self.readonly_error("readonly_escape", "readonly storage cannot escape through a return or into caller-reachable state");
        }
    }

    fn publish(&mut self, value: &AbsVal) {
        self.check_escape(value);
        let mut expanded = value.clone();
        expanded.locs.extend(self.expand_val_locs(value));
        self.published.join(&expanded);
    }

    fn store_into_direct(&mut self, target_val: &AbsVal, incoming: &AbsVal) {
        if incoming.is_empty() {
            return;
        }
        let targets = target_val.all_locs();
        if targets.iter().any(|loc| matches!(loc, Loc::Param(..) | Loc::Lock(_))) {
            self.check_escape(incoming);
        }
        for loc in targets {
            if self.loc_can_store.get(&loc).copied().unwrap_or(true) {
                self.heap_edges.entry(loc).or_default().join(incoming);
            }
        }
    }

    fn store_into_direct_field(&mut self, target_val: &AbsVal, path: &[&str], incoming: &AbsVal) {
        if incoming.is_empty() {
            return;
        }
        let targets = target_val.all_locs();
        if targets.iter().any(|loc| matches!(loc, Loc::Param(..) | Loc::Lock(_))) {
            self.check_escape(incoming);
        }
        for loc in targets {
            if self.loc_can_store.get(&loc).copied().unwrap_or(true) {
                self.heap_edges
                    .entry(loc)
                    .or_default()
                    .join_field_path(path, incoming);
            }
        }
    }

    fn store_into_reachable(&mut self, target_val: &AbsVal, incoming: &AbsVal) {
        if incoming.is_empty() {
            return;
        }
        let reachable = self.expand_val_locs(target_val);
        if reachable.iter().any(|loc| matches!(loc, Loc::Param(..) | Loc::Lock(_))) {
            self.check_escape(incoming);
        }
        for loc in reachable {
            if self.loc_can_store.get(&loc).copied().unwrap_or(true) {
                self.heap_edges.entry(loc).or_default().join(incoming);
            }
        }
    }

    fn reject_frozen(&mut self, keys: &HashSet<AliasKey>) {
        if self.frozen.iter().any(|borrow| keys_overlap(borrow, keys)) {
            let line = self.line;
            if !self.diags.iter().any(|d| d.line == line && d.func == self.func_label && d.code == "cannot_mutate_viewed") {
                err(self.diags, "cannot_mutate_viewed", line, self.func_label,
                    "cannot change backing storage while a lexical byte or text view is live");
            }
        }
    }

    fn record_write(&mut self, value: &AbsVal) {
        if !self.frozen.is_empty() {
            let keys = value.locs.iter().cloned().map(AliasKey::Loc).collect();
            self.reject_frozen(&keys);
        }
        let mut pending: Vec<_> = value.locs.iter().cloned().collect();
        let mut locks = HashSet::new();
        while let Some(loc) = pending.pop() {
            match loc {
                Loc::Param(index, _) => {
                    if self.readonly.contains(&index) {
                        self.readonly_error("readonly_mutation", "cannot change storage borrowed through a readonly parameter");
                    }
                    self.writes.insert(loc);
                }
                Loc::Lock(id) if locks.insert(id) => {
                    if let Some(origins) = self.lock_origins.get(&id) {
                        pending.extend(origins.locs.iter().cloned());
                    }
                }
                _ => {}
            }
        }
    }

    fn is_mut_param_slot(&self, name: &str, env: &Env) -> bool {
        env.bindings.get(name).is_some_and(|slot| self.param_vars.iter().any(|&(_, id, mutable)| id == *slot && mutable))
    }

    fn record_slot_write(&mut self, name: &str, env: &Env) {
        if let Some(id) = env.bindings.get(name) {
            if !self.frozen.is_empty() {
                self.reject_frozen(&HashSet::from([AliasKey::Var(*id)]));
            }
            if self.readonly.contains(id) {
                self.readonly_error("readonly_mutation", "cannot change a readonly parameter");
            }
            self.mut_places.extend(self.param_vars.iter()
                .filter_map(|&(index, slot, mutable)| (slot == *id && mutable).then_some(index)));
            if let Some(lock) = self.lock_slots.get(id) {
                self.record_write(&AbsVal::single(Loc::Lock(*lock)));
            }
        }
    }

    fn bind_lock(&mut self, mutex: &Expr, binding: &str, origins: AbsVal, env: &mut Env) -> usize {
        let handle = Loc::Lock(mutex.id);
        let value = if let Type::Mutex(inner) = self.ap.type_info.expr_type(mutex.id)
            && self.ap.has_shared(inner)
        {
            self.loc_can_store.insert(handle.clone(), self.ap.can_store_shared(inner));
            AbsVal::single(handle)
        } else {
            AbsVal::default()
        };
        self.lock_origins.insert(mutex.id, origins);
        let slot = self.next_var;
        self.lock_slots.insert(slot, mutex.id);
        self.bind_new(env, binding.to_owned(), value);
        slot
    }

    fn end_lock(&mut self, mutex: &Expr, slot: usize) {
        self.lock_origins.remove(&mutex.id);
        self.lock_slots.remove(&slot);
    }

    fn record_place_write(&mut self, place: &Expr, env: &Env, pre_root: Option<&AbsVal>) {
        match &place.kind {
            ExprKind::Var(name) => self.record_slot_write(name, env),
            ExprKind::Field(base, _) => self.record_place_write(base, env, pre_root),
            ExprKind::Index(base, _) => {
                self.record_write(&self.eval_place_val(base, env));
                if let Some(root) = pre_root {
                    self.record_write(&self.eval_place_val_with_root(base, root));
                }
            }
            _ => {}
        }
    }

    fn record_exit_mut_params(&mut self, env: &Env) {
        for &(idx, vid, is_mut) in &self.param_vars {
            if !is_mut {
                continue;
            }
            if let Some(val) = env.values.get(&vid) {
                if !val.is_empty() {
                    match &mut self.exit_mut_params[idx] {
                        Some(existing) => {
                            existing.join(val);
                        }
                        None => {
                            self.exit_mut_params[idx] = Some(val.clone());
                        }
                    }
                }
            }
        }
    }

    fn run_defer_entries(&mut self, entries: &[DeferEntry], env: &mut Env) {
        for entry in entries.iter().rev() {
            let saved_bindings = std::mem::replace(&mut env.bindings, entry.bindings.clone());
            let _ = self.eval_scoped_block(&entry.body, env);
            env.bindings = saved_bindings;
        }
    }

    fn unwind_defers_from(&mut self, min_depth: usize, env: &mut Env) {
        let len = self.defer_scopes.len();
        if min_depth >= len {
            return;
        }
        for idx in (min_depth..len).rev() {
            let entries = self.defer_scopes[idx].clone();
            if entries.is_empty() {
                continue;
            }
            let tail = self.defer_scopes.split_off(idx);
            self.run_defer_entries(&entries, env);
            self.defer_scopes.extend(tail);
        }
    }

    fn split_place_chain<'b>(expr: &'b Expr) -> Option<(&'b str, Vec<&'b str>, bool)> {
        let mut fields = Vec::new();
        let mut cur = expr;
        let mut has_index = false;
        loop {
            match &cur.kind {
                ExprKind::Var(name) => {
                    fields.reverse();
                    return Some((name.as_str(), fields, has_index));
                }
                ExprKind::Field(base, field) => {
                    if !has_index {
                        fields.push(field.as_str());
                    }
                    cur = base;
                }
                ExprKind::Index(base, _) => {
                    has_index = true;
                    fields.clear();
                    cur = base;
                }
                _ => return None,
            }
        }
    }

    fn eval_indexed_field_base<'b>(
        &mut self,
        expr: &'b Expr,
        env: &mut Env,
    ) -> (AbsVal, Option<(AbsVal, Vec<&'b str>)>) {
        match &expr.kind {
            ExprKind::Index(container, idx) => {
                let cval = self.eval_expr(container, env);
                let _ = self.eval_expr(idx, env);
                let ety = self.ap.type_info.expr_type(expr.id).clone();
                let elem = self.project_index(&cval, &ety);
                (elem, Some((cval, Vec::new())))
            }
            ExprKind::Field(inner, f) => {
                let (ival, indexed) = self.eval_indexed_field_base(inner, env);
                let ty = self.ap.type_info.expr_type(expr.id).clone();
                let fval = if self.ap.has_shared(&ty) {
                    ival.project_field(f)
                } else {
                    AbsVal::default()
                };
                let updated = indexed.map(|(cval, mut path)| {
                    path.push(f.as_str());
                    (cval, path)
                });
                (fval, updated)
            }
            _ => (self.eval_expr(expr, env), None),
        }
    }

    fn eval_place_val(&self, expr: &Expr, env: &Env) -> AbsVal {
        match &expr.kind {
            ExprKind::Var(name) => Self::env_get(env, name),
            ExprKind::Field(base, field) => self.eval_place_val(base, env).project_field(field),
            ExprKind::Index(base, _) => {
                let bval = self.eval_place_val(base, env);
                let ety = self.ap.type_info.expr_type(expr.id);
                let mut out = self.project_index(&bval, ety);
                if out.is_empty() || !self.ap.has_shared(ety) {
                    out.join(&bval);
                }
                out
            }
            _ => AbsVal::default(),
        }
    }

    fn eval_place_val_with_root(&self, expr: &Expr, root_val: &AbsVal) -> AbsVal {
        match &expr.kind {
            ExprKind::Var(_) => root_val.clone(),
            ExprKind::Field(base, field) => self.eval_place_val_with_root(base, root_val).project_field(field),
            ExprKind::Index(base, _) => {
                let bval = self.eval_place_val_with_root(base, root_val);
                let ety = self.ap.type_info.expr_type(expr.id);
                let mut out = self.project_index(&bval, ety);
                if out.is_empty() || !self.ap.has_shared(ety) {
                    out.join(&bval);
                }
                out
            }
            _ => AbsVal::default(),
        }
    }

    fn mut_arg_keys_from_root(&self, expr: &Expr, root_val: &AbsVal) -> HashSet<AliasKey> {
        let mut keys = HashSet::new();
        if root_val.is_empty() {
            return keys;
        }
        let mut cur = expr;
        while let ExprKind::Field(base, _) = &cur.kind {
            cur = base;
        }
        let container_val = if let ExprKind::Index(container, _) = &cur.kind {
            self.eval_place_val_with_root(container, root_val)
        } else {
            AbsVal::default()
        };
        if !container_val.is_empty() {
            for loc in container_val.all_locs() {
                keys.insert(AliasKey::Loc(loc));
            }
        }
        let ety = self.ap.type_info.expr_type(expr.id);
        if !self.ap.has_shared(ety) && !container_val.is_empty() {
            return keys;
        }
        let place_val = self.eval_place_val_with_root(expr, root_val);
        for loc in self.expand_val_locs(&place_val) {
            keys.insert(AliasKey::Loc(loc));
        }
        keys
    }

    fn eval_indexed_field_post<'b>(
        &self,
        expr: &'b Expr,
        env: &Env,
    ) -> Option<(AbsVal, Vec<&'b str>)> {
        match &expr.kind {
            ExprKind::Index(container, _) => Some((self.eval_place_val(container, env), Vec::new())),
            ExprKind::Field(inner, f) => {
                let (cval, mut path) = self.eval_indexed_field_post(inner, env)?;
                path.push(f.as_str());
                Some((cval, path))
            }
            _ => None,
        }
    }

    fn eval_indexed_scalar_container(&self, expr: &Expr, env: &Env) -> AbsVal {
        let mut cur = expr;
        while let ExprKind::Field(base, _) = &cur.kind {
            cur = base;
        }
        if let ExprKind::Index(container, _) = &cur.kind {
            return self.eval_place_val(container, env);
        }
        AbsVal::default()
    }

    fn mut_arg_keys(&self, expr: &Expr, env: &Env) -> HashSet<AliasKey> {
        let mut keys = HashSet::new();
        if let Some(root) = root_var_name(expr) {
            if let Some(&vid) = env.bindings.get(root) {
                keys.insert(AliasKey::Var(vid));
            }
        }
        let container_val = self.eval_indexed_scalar_container(expr, env);
        if !container_val.is_empty() {
            for loc in container_val.all_locs() {
                keys.insert(AliasKey::Loc(loc));
            }
        }
        let ety = self.ap.type_info.expr_type(expr.id);
        if !self.ap.has_shared(ety) && !container_val.is_empty() {
            return keys;
        }
        let place_val = self.eval_place_val(expr, env);
        for loc in self.expand_val_locs(&place_val) {
            keys.insert(AliasKey::Loc(loc));
        }
        keys
    }

    fn read_arg_keys(&self, expr: &Expr, arg_val: &AbsVal, env: &Env) -> HashSet<AliasKey> {
        let ety = self.ap.type_info.expr_type(expr.id);
        if !self.ap.has_shared(ety) {
            return HashSet::new();
        }
        let mut combined = arg_val.clone();
        if root_var_name(expr).is_some() {
            combined.join(&self.eval_place_val(expr, env));
        }
        let mut keys: HashSet<AliasKey> = self
            .expand_val_locs(&combined)
            .into_iter()
            .map(AliasKey::Loc)
            .collect();
        if !keys.is_empty() {
            if let Some(root) = root_var_name(expr) {
                if !matches!(expr.kind, ExprKind::Field(..)) {
                    if let Some(&vid) = env.bindings.get(root) {
                        keys.insert(AliasKey::Var(vid));
                    }
                }
            }
        }
        keys
    }

    fn exclusive_overlap(&self, a: &HashSet<Loc>, b: &HashSet<Loc>) -> bool {
        fn backing(loc: &Loc) -> &Loc {
            match loc {
                Loc::View(owner) => owner,
                _ => loc,
            }
        }

        a.iter().any(|left| b.iter().any(|right| match (backing(left), backing(right)) {
            (Loc::SharedParam, _) | (_, Loc::SharedParam) => false,
            (Loc::Param(i, _), Loc::Param(j, _)) => i == j || (!self.exclusive.contains(i) && !self.exclusive.contains(j)),
            (Loc::Lock(_), Loc::Param(..) | Loc::Lock(_)) | (Loc::Param(..), Loc::Lock(_)) => true,
            (l, r) => l == r,
        }))
    }

    fn check_call_aliases(
        &mut self,
        callee_display: &str,
        params: &[Param],
        actual_exprs: &[(&Expr, bool)],
        actual_vals: &[AbsVal],
        pre_mut_keys: &[HashSet<AliasKey>],
        pre_mut_roots: &[AbsVal],
        env: &Env,
    ) {
        if !self.emit_diags {
            return;
        }
        if params.iter().any(|param| param.access == ParamAccess::NoaliasReadonly || param.access == ParamAccess::NoaliasMut) {
            let locations: Vec<_> = actual_exprs.iter().zip(actual_vals).enumerate().map(|(index, ((expr, _), val))| {
                let mut locations = self.expand_val_locs(val);
                if params.get(index).is_some_and(|p| p.is_mut) {
                    locations.extend(self.expand_val_locs(&self.eval_place_val(expr, env)));
                    if let Some(root) = pre_mut_roots.get(index) {
                        locations.extend(self.expand_val_locs(&self.eval_place_val_with_root(expr, root)));
                    }
                }
                locations
            }).collect();
            for (i, param) in params.iter().enumerate() {
                if param.access != ParamAccess::NoaliasReadonly && param.access != ParamAccess::NoaliasMut {
                    continue;
                }
                let Some(locs) = locations.get(i) else { continue };
                if locations.iter().enumerate().any(|(j, other)| j != i && self.exclusive_overlap(locs, other)) {
                    err(self.diags, "noalias_overlap", actual_exprs[i].0.line, self.func_label,
                        format!("pass disjoint storage to `{}` and the other arguments of `{callee_display}`", param.name));
                    return;
                }
            }
        }
        let mut mut_roots: HashSet<AliasKey> = HashSet::new();
        let mut mut_alias_roots: HashSet<AliasKey> = HashSet::new();
        let mut read_alias_roots: HashSet<AliasKey> = HashSet::new();
        for (i, &(expr, _is_mut_call)) in actual_exprs.iter().enumerate() {
            let Some(param) = params.get(i) else { continue };
            if param.is_mut {
                let mut keys = self.mut_arg_keys(expr, env);
                if let Some(pre) = pre_mut_keys.get(i) {
                    keys.extend(pre.iter().cloned());
                }
                if let Some(pre_root) = pre_mut_roots.get(i) {
                    keys.extend(self.mut_arg_keys_from_root(expr, pre_root));
                }
                let aliasable = self.ap.has_shared(&param.ty) || indexed_storage(expr);
                let root = root_var_name(expr).unwrap_or("value");
                if keys_overlap(&mut_roots, &keys) {
                    err(
                        self.diags,
                        "mut_alias",
                        expr.line,
                        self.func_label,
                        format!("cannot pass `{root}` to multiple `mut` parameters of `{callee_display}` simultaneously (including through an alias)"),
                    );
                } else if aliasable && keys_overlap(&read_alias_roots, &keys) {
                    err(
                        self.diags,
                        "mut_alias",
                        expr.line,
                        self.func_label,
                        format!("cannot pass `{root}` to `mut` parameter `{}` of `{callee_display}` while also reading it in another argument", param.name),
                    );
                }
                mut_roots.extend(keys.iter().cloned());
                if aliasable {
                    mut_alias_roots.extend(keys);
                }
            } else {
                let keys = self.read_arg_keys(expr, &actual_vals[i], env);
                if keys_overlap(&mut_alias_roots, &keys) {
                    let name = root_var_name(expr).map_or("an argument".into(), |r| format!("`{r}`"));
                    err(
                        self.diags,
                        "mut_alias",
                        expr.line,
                        self.func_label,
                        format!("cannot pass {name} to `{callee_display}` while it is also borrowed mutably"),
                    );
                }
                read_alias_roots.extend(keys);
            }
        }
    }

    fn subst_loc(
        &mut self,
        loc: &Loc,
        arg_vals: &[AbsVal],
        call_tag: Option<usize>,
        summary: &FuncSummary,
    ) -> AbsVal {
        match loc {
            Loc::Param(i, path) => {
                let mut cur = arg_vals.get(*i).cloned().unwrap_or_default();
                for seg in path {
                    cur = match seg {
                        PathSeg::Field(f) => cur.project_field(f),
                        PathSeg::Elem => self.project_index(&cur, &Type::Unknown),
                        PathSeg::Variant(v, idx) => cur.project_variant(v, *idx),
                        PathSeg::Any => {
                            let mut out_locs = HashSet::new();
                            for l in self.expand_val_locs(&cur) {
                                if matches!(l, Loc::Param(..)) {
                                    out_locs.insert(append_param_seg(&l, PathSeg::Any));
                                } else {
                                    out_locs.insert(l);
                                }
                            }
                            AbsVal {
                                locs: out_locs,
                                fields: HashMap::new(),
                            }
                        }
                    };
                }
                cur
            }
            Loc::Fresh(chain) => {
                let cf = Loc::Fresh(extend_fresh_chain(chain, call_tag));
                let cs = summary.fresh_can_store.get(chain).copied().unwrap_or(true);
                self.loc_can_store.insert(cf.clone(), cs);
                AbsVal::single(cf)
            }
            Loc::Lock(id) => {
                let cf = Loc::Fresh(extend_fresh_chain(&[0, *id], call_tag));
                self.loc_can_store.insert(cf.clone(), true);
                AbsVal::single(cf)
            }
            Loc::View(owner) => {
                let owners = self.subst_loc(owner, arg_vals, call_tag, summary).all_locs();
                AbsVal {
                    locs: owners.into_iter().map(|loc| Loc::View(Box::new(loc))).collect(),
                    ..AbsVal::default()
                }
            }
            Loc::StringView => AbsVal::single(Loc::StringView),
            Loc::SharedParam => {
                let cf = Loc::Fresh(extend_fresh_chain(&[0], call_tag));
                self.loc_can_store.insert(cf.clone(), true);
                AbsVal::single(cf)
            }
        }
    }

    fn subst_val(
        &mut self,
        val: &AbsVal,
        arg_vals: &[AbsVal],
        call_tag: Option<usize>,
        summary: &FuncSummary,
    ) -> AbsVal {
        let mut out = AbsVal::default();
        for loc in &val.locs {
            let sub = self.subst_loc(loc, arg_vals, call_tag, summary);
            out.join(&sub);
        }
        for (k, v) in &val.fields {
            let sub = self.subst_val(v, arg_vals, call_tag, summary);
            if !sub.is_empty() {
                out.fields.entry(k.clone()).or_default().join(&sub);
            }
        }
        out.cap_depth(MAX_VAL_DEPTH);
        out
    }

    fn write_mut_rebind(
        &mut self,
        expr: &Expr,
        new_val: &AbsVal,
        strong: bool,
        pre_root: &AbsVal,
        env: &mut Env,
    ) {
        if new_val.is_empty() {
            return;
        }
        if let Some((root, path, has_index)) = Self::split_place_chain(expr) {
            if has_index {
                let base_val = Self::env_get(env, root);
                self.store_into_reachable(&base_val, new_val);
                if !pre_root.is_empty() {
                    self.store_into_reachable(pre_root, new_val);
                }
            } else if let Some(st) = Self::env_get_mut(env, root) {
                if strong && path.is_empty() {
                    *st = new_val.clone();
                } else {
                    st.join_field_path(&path, new_val);
                }
            }
        }
    }

    fn apply_resolved_call(
        &mut self,
        call_id: usize,
        target: &str,
        actual_exprs: &[(&Expr, bool)],
        actual_vals: &[AbsVal],
        pre_mut_keys: &[HashSet<AliasKey>],
        pre_mut_roots: &[AbsVal],
        ret_ty: &Type,
        env: &mut Env,
    ) -> AbsVal {
        let Some(&callee) = self.ap.funcs.get(target) else {
            return self.alloc_fresh(call_id, ret_ty);
        };
        let display = self
            .ap
            .display_names
            .get(target)
            .map(String::as_str)
            .unwrap_or(target);
        self.check_call_aliases(display, &callee.params, actual_exprs, actual_vals, pre_mut_keys, pre_mut_roots, env);

        let mut call_vals: Vec<AbsVal> = actual_vals.to_vec();
        for (i, &(expr, is_mut_call)) in actual_exprs.iter().enumerate() {
            if callee.params.get(i).is_some_and(|p| p.is_mut) || is_mut_call {
                if let Some(slot) = call_vals.get_mut(i) {
                    if self.readonly_origin(slot.locs.iter().cloned()) {
                        self.readonly_error("readonly_mutation", "cannot pass readonly storage as a mutable argument");
                    }
                    slot.join(&self.eval_place_val(expr, env));
                    if let Some(pre_root) = pre_mut_roots.get(i) {
                        if !pre_root.is_empty() {
                            slot.join(&self.eval_place_val_with_root(expr, pre_root));
                        }
                    }
                }
            }
        }

        for (i, (expr, pass_mut)) in actual_exprs.iter().enumerate() {
            if !self.frozen.is_empty()
                && (*pass_mut || callee.params.get(i).is_some_and(|param| param.is_mut || param.is_move))
            {
                let mut keys = self.mut_arg_keys(expr, env);
                if let Some(pre) = pre_mut_keys.get(i) {
                    keys.extend(pre.iter().cloned());
                }
                self.reject_frozen(&keys);
            }
        }

        if callee.extern_c.is_some() {
            let mut combined = AbsVal::default();
            for v in &call_vals {
                self.publish(v);
                combined.join(v);
            }
            let fresh = self.alloc_fresh(call_id, ret_ty);
            combined.join(&fresh);
            for (i, (expr, _)) in actual_exprs.iter().enumerate() {
                if callee.params.get(i).is_some_and(|p| p.is_mut) {
                    let pre_root = pre_mut_roots.get(i).cloned().unwrap_or_default();
                    self.write_mut_rebind(expr, &combined, false, &pre_root, env);
                }
            }
            return if self.ap.has_shared(ret_ty) { combined } else { AbsVal::default() };
        }

        let summary = self.summaries.get(target).cloned().unwrap_or_default();
        let short_target = target.rsplit("__").next().unwrap_or(target);
        let call_tag = if self.ap.single_call_names.contains(target)
            && self.ap.single_call_names.contains(short_target)
        {
            None
        } else {
            Some(call_id)
        };

        loop {
            let heap_before = self.heap_size();
            for (param_loc, sval) in &summary.param_stores {
                let target_val = self.subst_loc(param_loc, &call_vals, call_tag, &summary);
                let incoming = self.subst_val(sval, &call_vals, call_tag, &summary);
                self.store_into_reachable(&target_val, &incoming);
            }
            for (slot, sval) in &summary.fresh_stores {
                let cf = Loc::Fresh(extend_fresh_chain(slot, call_tag));
                let cs = summary.fresh_can_store.get(slot).copied().unwrap_or(true);
                self.loc_can_store.insert(cf.clone(), cs);
                let incoming = self.subst_val(sval, &call_vals, call_tag, &summary);
                if !incoming.is_empty() {
                    self.heap_edges.entry(cf).or_default().join(&incoming);
                }
            }
            if self.heap_size() == heap_before {
                break;
            }
        }

        let published = self.subst_val(&summary.published, &call_vals, call_tag, &summary);
        if !published.is_empty() {
            self.publish(&published);
        }

        let checked_readers: Vec<_> = if self.emit_diags {
            callee.params.iter().zip(&call_vals)
                .filter(|(p, _)| matches!(p.access, ParamAccess::Readonly | ParamAccess::NoaliasReadonly))
                .map(|(_, v)| self.expand_val_locs(v))
                .collect()
        } else {
            Vec::new()
        };
        for loc in &summary.writes {
            let target = self.subst_loc(loc, &call_vals, call_tag, &summary);
            if checked_readers.iter().any(|reader| self.exclusive_overlap(reader, &target.all_locs())) {
                self.readonly_error("readonly_mutation", "the call can mutate storage also passed as a readonly argument");
            }
            self.record_write(&target);
        }
        for index in &summary.mut_places {
            if let Some((expr, _)) = actual_exprs.get(*index) {
                self.record_place_write(expr, env, pre_mut_roots.get(*index));
            }
        }

        for (i, opt_rebind) in summary.mut_rebind.iter().enumerate() {
            if let (Some(rebind_val), Some((expr, _))) = (opt_rebind, actual_exprs.get(i)) {
                let new_val = self.subst_val(rebind_val, &call_vals, call_tag, &summary);
                if root_var_name(expr).is_some_and(|name| self.is_mut_param_slot(name, env)) {
                    self.check_escape(&new_val);
                }
                let strong = summary.is_strong_rebind(i);
                let pre_root = pre_mut_roots.get(i).cloned().unwrap_or_default();
                self.write_mut_rebind(expr, &new_val, strong, &pre_root, env);
            }
        }

        if !self.ap.has_shared(ret_ty) {
            return AbsVal::default();
        }
        let mut ret = self.subst_val(&summary.ret, &call_vals, call_tag, &summary);
        if ret.is_empty() {
            ret = self.alloc_fresh(call_id, ret_ty);
        }
        ret
    }

    fn alloc_fresh(&mut self, expr_id: usize, ty: &Type) -> AbsVal {
        if !self.ap.has_shared(ty) {
            return AbsVal::default();
        }
        let loc = Loc::Fresh(vec![1, expr_id]);
        self.loc_can_store.insert(loc.clone(), self.ap.can_store_shared(ty));
        AbsVal::single(loc)
    }

    fn eval_callback(
        &mut self,
        cb: &Expr,
        elem_val: &AbsVal,
        env: &mut Env,
    ) -> AbsVal {
        match &cb.kind {
            ExprKind::Lambda(params, body) => {
                let outer_vids: Vec<usize> = env.values.keys().copied().collect();
                let outer_bindings = env.bindings.clone();
                let mut head = env.values.clone();
                let diag_start = self.diags.len();
                let (ret, final_vals) = loop {
                    let heap_before = self.heap_size();
                    let mut lam_env = Env {
                        bindings: outer_bindings.clone(),
                        values: head.clone(),
                    };
                    if let Some(p0) = params.first() {
                        self.bind_new(&mut lam_env, p0.clone(), elem_val.clone());
                    }
                    for p in params.iter().skip(1) {
                        self.bind_new(&mut lam_env, p.clone(), AbsVal::default());
                    }
                    let saved_defers = std::mem::take(&mut self.defer_scopes);
                    let rt = self.eval_expr(body, &mut lam_env);
                    self.defer_scopes = saved_defers;
                    let mut changed = self.heap_size() != heap_before;
                    for &vid in &outer_vids {
                        if let Some(lv) = lam_env.values.get(&vid) {
                            if head.entry(vid).or_default().join(lv) {
                                changed = true;
                            }
                        }
                    }
                    if !changed {
                        break (rt, lam_env.values);
                    }
                    self.diags.truncate(diag_start);
                };
                for &vid in &outer_vids {
                    if let Some(lv) = final_vals.get(&vid) {
                        env.values.entry(vid).or_default().join(lv);
                    }
                }
                ret
            }
            ExprKind::Var(_) => {
                if let Some(target) = self.ap.type_info.call_targets.get(&cb.id).cloned() {
                    let ret_ty = self.ap.type_info.expr_type(cb.id).clone();
                    let actual_exprs = [(cb, false)];
                    let actual_vals = [elem_val.clone()];
                    return self.apply_resolved_call(
                        cb.id,
                        &target,
                        &actual_exprs,
                        &actual_vals,
                        &[],
                        &[],
                        &ret_ty,
                        env,
                    );
                }
                AbsVal::default()
            }
            _ => self.eval_expr(cb, env),
        }
    }

    fn bind_pattern(
        &mut self,
        pat: &Pattern,
        scrut_val: &AbsVal,
        scrut_ty: &Type,
        env: &mut Env,
    ) {
        let Pattern::Variant(_, variant, binds) = pat else { return };
        let field_tys: Vec<Type> = match scrut_ty {
            Type::Option(inner) if variant == "Some" => vec![(**inner).clone()],
            Type::Result(ok, _) if variant == "Ok" => vec![(**ok).clone()],
            Type::Result(_, err) if variant == "Err" => vec![(**err).clone()],
            Type::Enum(ename) => self
                .ap
                .enums
                .get(ename)
                .and_then(|ed| ed.variants.iter().find(|v| v.name == *variant))
                .map(|v| v.fields.clone())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        for (idx, b) in binds.iter().enumerate() {
            if b == "_" {
                continue;
            }
            let fty_shared = field_tys.get(idx).is_none_or(|t| self.ap.has_shared(t));
            if !fty_shared {
                self.bind_new(env, b.clone(), AbsVal::default());
                continue;
            }
            let bval = scrut_val.project_variant(variant, idx);
            self.bind_new(env, b.clone(), bval);
        }
    }

    fn eval_method_call(
        &mut self,
        expr_id: usize,
        base: &Expr,
        method: &str,
        args: &[CallArg],
        ret_ty: &Type,
        env: &mut Env,
    ) -> AbsVal {
        if let Some(mres) = self.ap.type_info.method_targets.get(&expr_id).cloned() {
            let mut actual_exprs: Vec<(&Expr, bool)> = Vec::new();
            let mut actual_vals: Vec<AbsVal> = Vec::new();
            let mut pre_mut_keys: Vec<HashSet<AliasKey>> = Vec::new();
            let mut pre_mut_roots: Vec<AbsVal> = Vec::new();
            if mres.has_self {
                let mut keys = self.mut_arg_keys(base, env);
                let pre_root = Self::split_place_chain(base)
                    .map(|(root, _, _)| Self::env_get(env, root))
                    .unwrap_or_default();
                let bval = self.eval_expr(base, env);
                keys.extend(self.mut_arg_keys(base, env));
                pre_mut_keys.push(keys);
                pre_mut_roots.push(pre_root);
                actual_exprs.push((base, false));
                actual_vals.push(bval);
            }
            for a in args {
                let mut keys = if a.is_mut { self.mut_arg_keys(&a.expr, env) } else { HashSet::new() };
                let pre_root = if a.is_mut {
                    Self::split_place_chain(&a.expr)
                        .map(|(root, _, _)| Self::env_get(env, root))
                        .unwrap_or_default()
                } else {
                    AbsVal::default()
                };
                let aval = self.eval_expr(&a.expr, env);
                if a.is_mut {
                    keys.extend(self.mut_arg_keys(&a.expr, env));
                }
                pre_mut_keys.push(keys);
                pre_mut_roots.push(pre_root);
                actual_exprs.push((&a.expr, a.is_mut));
                actual_vals.push(aval);
            }
            return self.apply_resolved_call(
                expr_id,
                &mres.func_name,
                &actual_exprs,
                &actual_vals,
                &pre_mut_keys,
                &pre_mut_roots,
                ret_ty,
                env,
            );
        }

        if let ExprKind::Var(ename) = &base.kind {
            if ename == "arena" && matches!(method, "slice" | "alloc") {
                let mut arg_vals = Vec::with_capacity(args.len());
                for a in args {
                    arg_vals.push(self.eval_expr(&a.expr, env));
                }
                let own = self.alloc_fresh(expr_id, ret_ty);
                if let Some(init_val) = arg_vals.get(1) {
                    self.store_into_direct(&own, init_val);
                }
                return own;
            }
        }

        if let ExprKind::Var(ename) | ExprKind::TypeRef(ename, _) = &base.kind {
            if self.ap.enums.contains_key(ename) {
                let mut out = AbsVal::default();
                for (idx, a) in args.iter().enumerate() {
                    let aval = self.eval_expr(&a.expr, env);
                    if !aval.is_empty() {
                        out.fields.insert(format!("__v:{method}:{idx}"), aval);
                    }
                }
                out.cap_depth(MAX_VAL_DEPTH);
                return out;
            }
        }

        let bval = self.eval_expr(base, env);
        let bty = self.ap.type_info.expr_type(base.id).clone();

        if matches!(method, "map" | "filter" | "any") && args.len() == 1 {
            let elem_ty = self
                .ap
                .elem_type_of(&bty)
                .cloned()
                .unwrap_or(Type::Unknown);
            let elem_val = self.project_index(&bval, &elem_ty);
            let cb_ret = self.eval_callback(&args[0].expr, &elem_val, env);
            if method == "map" {
                let own = self.alloc_fresh(expr_id, ret_ty);
                self.store_into_direct(&own, &cb_ret);
                return own;
            }
            if method == "filter" {
                let own = self.alloc_fresh(expr_id, ret_ty);
                self.store_into_direct(&own, &elem_val);
                return own;
            }
            return AbsVal::default();
        }

        if method == "unwrap_or_else" && args.len() == 1 {
            let mut out = bval.project_variant(if matches!(bty, Type::Result(..)) { "Ok" } else { "Some" }, 0);
            let cb_ret = self.eval_callback(&args[0].expr, &AbsVal::default(), env);
            out.join(&cb_ret);
            return if self.ap.has_shared(ret_ty) { out } else { AbsVal::default() };
        }

        let mut arg_vals = Vec::with_capacity(args.len());
        for a in args {
            arg_vals.push(self.eval_expr(&a.expr, env));
        }

        if bty.is_view() {
            return match method {
                "slice" => bval,
                "utf8" => bval.wrap("Some"),
                "split_once" => {
                    let fields = HashMap::from([("0".into(), bval.clone()), ("1".into(), bval)]);
                    AbsVal { fields, ..AbsVal::default() }.wrap("Some")
                }
                "to_owned" => self.alloc_fresh(expr_id, ret_ty),
                _ => AbsVal::default(),
            };
        }

        let mutates = match &bty {
            Type::Map(..) => matches!(method, "set" | "insert" | "add" | "remove" | "reserve"),
            Type::List(_) => matches!(method, "push" | "pop" | "extend" | "sort" | "sort_by"),
            Type::Set(_) => matches!(method, "insert" | "remove"),
            Type::Pool(_) => matches!(method, "insert" | "set" | "remove"),
            Type::Table(_) => method == "add",
            Type::StrBuf => matches!(method, "push" | "push_i64" | "push_byte"),
            _ => false,
        };
        if mutates {
            self.record_write(&bval);
        }

        match method {
            "push" | "add" | "insert" => {
                let value_index = usize::from(method == "insert" && matches!(bty, Type::Map(..)));
                if let Some(v) = arg_vals.get(value_index) {
                    if self.ap.can_store_shared(&bty) {
                        self.store_into_direct(&bval, v);
                    }
                }
                AbsVal::default()
            }
            "set" => {
                if let Some(v) = arg_vals.get(1) {
                    if self.ap.can_store_shared(&bty) {
                        self.store_into_direct(&bval, v);
                    }
                }
                AbsVal::default()
            }
            "extend" => {
                if let Some(other) = arg_vals.first() {
                    if let Some(elem_ty) = self.ap.elem_type_of(&bty) {
                        if self.ap.has_shared(elem_ty) {
                            let elems = self.project_index(other, elem_ty);
                            self.store_into_direct(&bval, &elems);
                        }
                    }
                }
                AbsVal::default()
            }
            "copy" => {
                let own = self.alloc_fresh(expr_id, ret_ty);
                if let Some(elem_ty) = self.ap.elem_type_of(&bty) {
                    if self.ap.has_shared(elem_ty) {
                        let elems = self.project_index(&bval, elem_ty);
                        self.store_into_direct(&own, &elems);
                    }
                }
                own
            }
            "get" | "remove" | "pop" => {
                if let Type::Option(inner) = ret_ty {
                    self.project_index(&bval, inner).wrap("Some")
                } else {
                    self.project_index(&bval, ret_ty)
                }
            }
            "values" => {
                let own = self.alloc_fresh(expr_id, ret_ty);
                if let Some(elem_ty) = self.ap.elem_type_of(&bty) {
                    if self.ap.has_shared(elem_ty) {
                        let elems = self.project_index(&bval, elem_ty);
                        self.store_into_direct(&own, &elems);
                    }
                }
                own
            }
            "unwrap" | "unwrap_or" => {
                let mut out = bval.project_variant(if matches!(bty, Type::Result(..)) { "Ok" } else { "Some" }, 0);
                for v in arg_vals {
                    out.join(&v);
                }
                if self.ap.has_shared(ret_ty) { out } else { AbsVal::default() }
            }
            _ => {
                if self.ap.has_shared(ret_ty) {
                    self.alloc_fresh(expr_id, ret_ty)
                } else {
                    AbsVal::default()
                }
            }
        }
    }

    fn eval_free_call(
        &mut self,
        expr_id: usize,
        fname: &str,
        args: &[CallArg],
        ret_ty: &Type,
        env: &mut Env,
    ) -> AbsVal {
        if let Some(target) = self.ap.type_info.call_targets.get(&expr_id).cloned() {
            let mut actual_exprs: Vec<(&Expr, bool)> = Vec::with_capacity(args.len());
            let mut actual_vals: Vec<AbsVal> = Vec::with_capacity(args.len());
            let mut pre_mut_keys: Vec<HashSet<AliasKey>> = Vec::with_capacity(args.len());
            let mut pre_mut_roots: Vec<AbsVal> = Vec::with_capacity(args.len());
            for a in args {
                let mut keys = if a.is_mut { self.mut_arg_keys(&a.expr, env) } else { HashSet::new() };
                let pre_root = if a.is_mut {
                    Self::split_place_chain(&a.expr)
                        .map(|(root, _, _)| Self::env_get(env, root))
                        .unwrap_or_default()
                } else {
                    AbsVal::default()
                };
                let aval = self.eval_expr(&a.expr, env);
                if a.is_mut {
                    keys.extend(self.mut_arg_keys(&a.expr, env));
                }
                pre_mut_keys.push(keys);
                pre_mut_roots.push(pre_root);
                actual_exprs.push((&a.expr, a.is_mut));
                actual_vals.push(aval);
            }
            return self.apply_resolved_call(
                expr_id,
                &target,
                &actual_exprs,
                &actual_vals,
                &pre_mut_keys,
                &pre_mut_roots,
                ret_ty,
                env,
            );
        }

        if matches!(fname, "map" | "filter" | "any" | "parallel_map" | "parallel_sum") && args.len() == 2 {
            let lval = self.eval_expr(&args[0].expr, env);
            let lty = self.ap.type_info.expr_type(args[0].expr.id).clone();
            let elem_ty = self
                .ap
                .elem_type_of(&lty)
                .cloned()
                .unwrap_or(Type::Unknown);
            let elem_val = self.project_index(&lval, &elem_ty);
            let cb_ret = self.eval_callback(&args[1].expr, &elem_val, env);
            if matches!(fname, "map" | "parallel_map") {
                let own = self.alloc_fresh(expr_id, ret_ty);
                self.store_into_direct(&own, &cb_ret);
                return own;
            }
            if fname == "filter" {
                let own = self.alloc_fresh(expr_id, ret_ty);
                self.store_into_direct(&own, &elem_val);
                return own;
            }
            return AbsVal::default();
        }

        if fname == "parallel_map_with" && args.len() == 3 {
            let lval = self.eval_expr(&args[0].expr, env);
            let lty = self.ap.type_info.expr_type(args[0].expr.id).clone();
            let elem_ty = self
                .ap
                .elem_type_of(&lty)
                .cloned()
                .unwrap_or(Type::Unknown);
            let elem_val = self.project_index(&lval, &elem_ty);
            let _ = self.eval_expr(&args[1].expr, env);
            let cb_ret = self.eval_callback(&args[2].expr, &elem_val, env);
            let own = self.alloc_fresh(expr_id, ret_ty);
            self.store_into_direct(&own, &cb_ret);
            return own;
        }

        let mut arg_vals = Vec::with_capacity(args.len());
        for a in args {
            arg_vals.push(self.eval_expr(&a.expr, env));
        }

        if matches!(fname, "bytes_view" | "str_view") {
            if self.emit_diags && let Some(arg) = args.first() {
                let mut keys = self.mut_arg_keys(&arg.expr, env);
                if let Some(owner) = arg_vals.first() {
                    keys.extend(owner.all_locs().into_iter().map(AliasKey::Loc));
                }
                if !keys.is_empty() {
                    self.frozen.push(keys);
                }
            }
            return if fname == "bytes_view" {
                let locs = arg_vals.first().map(|owner| owner.all_locs()).unwrap_or_default();
                AbsVal {
                    locs: locs.into_iter().map(|loc| Loc::View(Box::new(loc))).collect(),
                    ..AbsVal::default()
                }
            } else {
                AbsVal::single(Loc::StringView)
            };
        }

        if fname == "map_add" && let Some(map) = arg_vals.first() {
            self.record_write(map);
            if let Some(value) = arg_vals.get(2) {
                self.store_into_direct(map, value);
            }
        }
        if fname == "send" && let Some(value) = arg_vals.get(1) {
            self.publish(value);
        }
        if fname == "mutex_new" {
            return self.alloc_fresh(expr_id, ret_ty);
        }

        if matches!(fname, "Some" | "Ok" | "Err") {
            return arg_vals.into_iter().next().unwrap_or_default().wrap(fname);
        }

        if self.ap.has_shared(ret_ty) {
            let mut out = self.alloc_fresh(expr_id, ret_ty);
            for v in arg_vals {
                out.join(&v);
            }
            out
        } else {
            AbsVal::default()
        }
    }

    fn eval_expr(&mut self, expr: &Expr, env: &mut Env) -> AbsVal {
        let prev_line = std::mem::replace(&mut self.line, expr.line);
        let result = self.eval_expr_inner(expr, env);
        self.line = prev_line;
        result
    }

    fn eval_expr_inner(&mut self, expr: &Expr, env: &mut Env) -> AbsVal {
        let ty = self.ap.type_info.expr_type(expr.id).clone();
        match &expr.kind {
            ExprKind::Var(name) => Self::env_get(env, name),
            ExprKind::Field(base, field) => {
                let bval = self.eval_expr(base, env);
                if self.ap.has_shared(&ty) {
                    bval.project_field(field)
                } else {
                    AbsVal::default()
                }
            }
            ExprKind::Index(base, idx) => {
                let bval = self.eval_expr(base, env);
                let _ = self.eval_expr(idx, env);
                self.project_index(&bval, &ty)
            }
            ExprKind::Slice(base, s, e) => {
                let bval = self.eval_expr(base, env);
                if let Some(se) = s {
                    let _ = self.eval_expr(se, env);
                }
                if let Some(ee) = e {
                    let _ = self.eval_expr(ee, env);
                }
                if ty.is_view() {
                    return bval;
                }
                let own = self.alloc_fresh(expr.id, &ty);
                let bty = self.ap.type_info.expr_type(base.id).clone();
                if let Some(elem_ty) = self.ap.elem_type_of(&bty) {
                    if self.ap.has_shared(elem_ty) {
                        let elems = self.project_index(&bval, elem_ty);
                        self.store_into_direct(&own, &elems);
                    }
                }
                own
            }
            ExprKind::ListLit(items, _) => {
                let own = self.alloc_fresh(expr.id, &ty);
                let mut elem_join = AbsVal::default();
                for item in items {
                    let iv = self.eval_expr(item, env);
                    elem_join.join(&iv);
                }
                self.store_into_direct(&own, &elem_join);
                own
            }
            ExprKind::MapLit(entries) => {
                let own = self.alloc_fresh(expr.id, &ty);
                let mut val_join = AbsVal::default();
                for (k, v) in entries {
                    let _ = self.eval_expr(k, env);
                    let vv = self.eval_expr(v, env);
                    val_join.join(&vv);
                }
                self.store_into_direct(&own, &val_join);
                own
            }
            ExprKind::TupleLit(items) => {
                let mut out = AbsVal::default();
                for (idx, item) in items.iter().enumerate() {
                    let iv = self.eval_expr(item, env);
                    if !iv.is_empty() {
                        out.fields.insert(idx.to_string(), iv);
                    }
                }
                out.cap_depth(MAX_VAL_DEPTH);
                out
            }
            ExprKind::StructLit(_, _, fields) => {
                let mut out = AbsVal::default();
                for (fname, val) in fields {
                    let fv = self.eval_expr(val, env);
                    if !fv.is_empty() {
                        out.fields.insert(fname.clone(), fv);
                    }
                }
                out.cap_depth(MAX_VAL_DEPTH);
                out
            }
            ExprKind::Try(inner) => {
                let v = self.eval_expr(inner, env);
                let inner_ty = self.ap.type_info.expr_type(inner.id).clone();
                if let Type::Result(_, err_ty) = &inner_ty {
                    if self.ap.has_shared(err_ty) {
                        let error = v.project_variant("Err", 0);
                        self.check_escape(&error);
                        self.ret_val.join(&error.wrap("Err"));
                    }
                }
                let mut early_env = env.clone();
                self.unwind_defers_from(0, &mut early_env);
                self.record_exit_mut_params(&early_env);
                if self.ap.has_shared(&ty) {
                    v.project_variant(if matches!(inner_ty, Type::Result(..)) { "Ok" } else { "Some" }, 0)
                } else {
                    AbsVal::default()
                }
            }
            ExprKind::Old(inner) => {
                let v = self.eval_expr(inner, env);
                if self.ap.has_shared(&ty) { v } else { AbsVal::default() }
            }
            ExprKind::Unary(_, inner) => {
                let _ = self.eval_expr(inner, env);
                AbsVal::default()
            }
            ExprKind::Binary(op, l, r) => {
                let _ = self.eval_expr(l, env);
                if matches!(op, BinOp::And | BinOp::Or) {
                    let outer_vids: Vec<usize> = env.values.keys().copied().collect();
                    let mut rhs_env = env.clone();
                    let _ = self.eval_expr(r, &mut rhs_env);
                    for vid in outer_vids {
                        if let Some(rv) = rhs_env.values.get(&vid) {
                            env.values.entry(vid).or_default().join(rv);
                        }
                    }
                } else {
                    let _ = self.eval_expr(r, env);
                }
                AbsVal::default()
            }
            ExprKind::Interp(parts) => {
                for p in parts {
                    if let InterpPart::Expr(e) = p {
                        let _ = self.eval_expr(e, env);
                    }
                }
                AbsVal::default()
            }
            ExprKind::If(c, t, e) => {
                let _ = self.eval_expr(c, env);
                let outer_vids: Vec<usize> = env.values.keys().copied().collect();
                let borrow_mark = self.frozen.len();
                let mut then_env = env.clone();
                let tv = self.eval_expr(t, &mut then_env);
                self.frozen.truncate(borrow_mark);
                let mut else_env = env.clone();
                let ev = e.as_deref().map(|el| self.eval_expr(el, &mut else_env)).unwrap_or_default();
                self.frozen.truncate(borrow_mark);
                for vid in outer_vids {
                    let mut joined = AbsVal::default();
                    if let Some(v) = then_env.values.get(&vid) {
                        joined.join(v);
                    }
                    if let Some(v) = else_env.values.get(&vid) {
                        joined.join(v);
                    }
                    env.values.insert(vid, joined);
                }
                let mut out = tv;
                out.join(&ev);
                if self.ap.has_shared(&ty) { out } else { AbsVal::default() }
            }
            ExprKind::Match(scrut, arms) => {
                let sval = self.eval_expr(scrut, env);
                let sty = self.ap.type_info.expr_type(scrut.id).clone();
                let outer_vids: Vec<usize> = env.values.keys().copied().collect();
                let mut out = AbsVal::default();
                let mut arm_envs = Vec::new();
                for arm in arms {
                    let mut arm_env = env.clone();
                    let borrow_mark = self.frozen.len();
                    self.defer_scopes.push(Vec::new());
                    self.bind_pattern(&arm.pattern, &sval, &sty, &mut arm_env);
                    let flow = self.eval_stmts(&arm.stmts, &mut arm_env);
                    let mut av = AbsVal::default();
                    if flow == Flow::Fallthrough {
                        if let Some(v) = &arm.value {
                            av = self.eval_expr(v, &mut arm_env);
                        }
                    }
                    let scope_defers = self.defer_scopes.pop().unwrap_or_default();
                    if flow == Flow::Fallthrough {
                        if !scope_defers.is_empty() {
                            self.run_defer_entries(&scope_defers, &mut arm_env);
                        }
                        out.join(&av);
                        arm_envs.push(arm_env.values);
                    }
                    self.frozen.truncate(borrow_mark);
                }
                if !arm_envs.is_empty() {
                    for vid in outer_vids {
                        let mut joined = AbsVal::default();
                        for avals in &arm_envs {
                            if let Some(v) = avals.get(&vid) {
                                joined.join(v);
                            }
                        }
                        env.values.insert(vid, joined);
                    }
                }
                if self.ap.has_shared(&ty) { out } else { AbsVal::default() }
            }
            ExprKind::Lock { mutex, binding, stmts, value, .. } => {
                let origins = self.eval_expr(mutex, env);
                let borrow_mark = self.frozen.len();
                let outer_vids: Vec<usize> = env.values.keys().copied().collect();
                let mut inner_env = env.clone();
                let slot = self.bind_lock(mutex, binding, origins, &mut inner_env);
                self.defer_scopes.push(Vec::new());
                let flow = self.eval_stmts(stmts, &mut inner_env);
                let mut out = AbsVal::default();
                if flow == Flow::Fallthrough {
                    out = value.as_deref().map(|e| self.eval_expr(e, &mut inner_env)).unwrap_or_default();
                }
                let scope_defers = self.defer_scopes.pop().unwrap_or_default();
                if flow == Flow::Fallthrough {
                    if !scope_defers.is_empty() {
                        self.run_defer_entries(&scope_defers, &mut inner_env);
                    }
                    for vid in outer_vids {
                        if let Some(iv) = inner_env.values.get(&vid) {
                            env.values.insert(vid, iv.clone());
                        }
                    }
                }
                self.frozen.truncate(borrow_mark);
                self.end_lock(mutex, slot);
                if self.ap.has_shared(&ty) { out } else { AbsVal::default() }
            }
            ExprKind::Call(fname, _, args) => self.eval_free_call(expr.id, fname, args, &ty, env),
            ExprKind::MethodCall(base, method, args) => {
                self.eval_method_call(expr.id, base, method, args, &ty, env)
            }
            ExprKind::Pipe(lhs, rhs) => {
                let (name, rhs_args) = match &rhs.kind {
                    ExprKind::Call(n, _, a) => (n.as_str(), a.as_slice()),
                    ExprKind::Var(n) => (n.as_str(), &[][..]),
                    _ => {
                        let _ = self.eval_expr(lhs, env);
                        let _ = self.eval_expr(rhs, env);
                        return AbsVal::default();
                    }
                };
                if self.ap.type_info.pipe_as_method.contains(&expr.id) {
                    self.eval_method_call(expr.id, lhs, name, rhs_args, &ty, env)
                } else {
                    let mut full_args = Vec::with_capacity(rhs_args.len() + 1);
                    full_args.push(CallArg {
                        is_move: false,
                        is_mut: false,
                        expr: (**lhs).clone(),
                    });
                    full_args.extend(rhs_args.iter().cloned());
                    self.eval_free_call(expr.id, name, &full_args, &ty, env)
                }
            }
            ExprKind::Lambda(_, _) => self.eval_callback(expr, &AbsVal::default(), env),
            ExprKind::Quantifier { var, start, end, inclusive, body, .. } => {
                let _ = self.eval_expr(start, env);
                let _ = self.eval_expr(end, env);
                let const_int = |e: &Expr| -> Option<i128> {
                    match &e.kind {
                        ExprKind::Int(n) => Some(*n),
                        ExprKind::Unary(UnOp::Neg, inner) => match &inner.kind {
                            ExprKind::Int(n) => Some(-*n),
                            _ => None,
                        },
                        _ => None,
                    }
                };
                let trip_count = match (const_int(start), const_int(end)) {
                    (Some(s), Some(e)) => Some(if *inclusive {
                        if e >= s { e - s + 1 } else { 0 }
                    } else if e > s {
                        e - s
                    } else {
                        0
                    }),
                    _ => None,
                };
                let outer_vids: Vec<usize> = env.values.keys().copied().collect();
                if trip_count == Some(0) {
                    let saved_heap = self.heap_edges.clone();
                    let saved_can_store = self.loc_can_store.clone();
                    let mut dead_env = env.clone();
                    self.bind_new(&mut dead_env, var.clone(), AbsVal::default());
                    let _ = self.eval_expr(body, &mut dead_env);
                    self.heap_edges = saved_heap;
                    self.loc_can_store = saved_can_store;
                    return AbsVal::default();
                }
                if trip_count == Some(1) {
                    let mut once_env = env.clone();
                    self.bind_new(&mut once_env, var.clone(), AbsVal::default());
                    let _ = self.eval_expr(body, &mut once_env);
                    for vid in outer_vids {
                        if let Some(qv) = once_env.values.get(&vid) {
                            env.values.insert(vid, qv.clone());
                        }
                    }
                    return AbsVal::default();
                }
                let outer_bindings = env.bindings.clone();
                let mut head = env.values.clone();
                let diag_start = self.diags.len();
                loop {
                    let heap_before = self.heap_size();
                    let mut q_env = Env {
                        bindings: outer_bindings.clone(),
                        values: head.clone(),
                    };
                    self.bind_new(&mut q_env, var.clone(), AbsVal::default());
                    let _ = self.eval_expr(body, &mut q_env);
                    let mut changed = self.heap_size() != heap_before;
                    for &vid in &outer_vids {
                        if let Some(qv) = q_env.values.get(&vid) {
                            if head.entry(vid).or_default().join(qv) {
                                changed = true;
                            }
                        }
                    }
                    if !changed {
                        break;
                    }
                    self.diags.truncate(diag_start);
                }
                for vid in outer_vids {
                    env.values.insert(vid, head.get(&vid).cloned().unwrap_or_default());
                }
                AbsVal::default()
            }
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::RawStr(_, _)
            | ExprKind::TypeRef(_, _) => AbsVal::default(),
        }
    }

    fn eval_loop_stmt(&mut self, stmt: &Stmt, env: &mut Env) {
        let for_iter = match &stmt.kind {
            StmtKind::For(_, iter, _, _) => {
                let ival = self.eval_expr(iter, env);
                let ity = self.ap.type_info.expr_type(iter.id).clone();
                let elem_ty = self
                    .ap
                    .elem_type_of(&ity)
                    .cloned()
                    .unwrap_or(Type::Unknown);
                Some((ival, elem_ty))
            }
            StmtKind::ForRange(_, s, e, _, _, _) => {
                let _ = self.eval_expr(s, env);
                let _ = self.eval_expr(e, env);
                None
            }
            _ => None,
        };
        let outer_vids: Vec<usize> = env.values.keys().copied().collect();
        let outer_bindings = env.bindings.clone();
        let mut head = env.values.clone();
        let diag_start = self.diags.len();
        let final_exits = loop {
            let heap_before = self.heap_size();
            let mut pass = Env {
                bindings: outer_bindings.clone(),
                values: head.clone(),
            };
            self.loops.push(LoopFrame {
                defer_depth: self.defer_scopes.len(),
                backedges: Vec::new(),
                exits: Vec::new(),
            });
            let borrow_mark = self.frozen.len();
            let flow = self.eval_loop_once(stmt, for_iter.as_ref(), &mut pass);
            self.frozen.truncate(borrow_mark);
            let frame = self.loops.pop().unwrap();
            let mut changed = self.heap_size() != heap_before;
            for &vid in &outer_vids {
                if flow == Flow::Fallthrough {
                    if let Some(pv) = pass.values.get(&vid) {
                        if head.entry(vid).or_default().join(pv) {
                            changed = true;
                        }
                    }
                }
                for be in &frame.backedges {
                    if let Some(bv) = be.get(&vid) {
                        if head.entry(vid).or_default().join(bv) {
                            changed = true;
                        }
                    }
                }
            }
            if !changed {
                break frame.exits;
            }
            self.diags.truncate(diag_start);
        };
        for vid in outer_vids {
            let mut joined = head.get(&vid).cloned().unwrap_or_default();
            for ex in &final_exits {
                if let Some(ev) = ex.get(&vid) {
                    joined.join(ev);
                }
            }
            env.values.insert(vid, joined);
        }
    }

    fn eval_loop_once(
        &mut self,
        stmt: &Stmt,
        for_iter: Option<&(AbsVal, Type)>,
        env: &mut Env,
    ) -> Flow {
        let outer_vids: Vec<usize> = env.values.keys().copied().collect();
        match &stmt.kind {
            StmtKind::While(cond, _, body) => {
                let _ = self.eval_expr(cond, env);
                if let Some(frame) = self.loops.last_mut() {
                    frame.exits.push(env.values.clone());
                }
                let mut body_env = env.clone();
                let flow = self.eval_scoped_block(body, &mut body_env);
                if flow == Flow::Fallthrough {
                    for vid in outer_vids {
                        if let Some(v) = body_env.values.get(&vid) {
                            env.values.insert(vid, v.clone());
                        }
                    }
                }
                flow
            }
            StmtKind::WhileLet { pat, expr, body } => {
                let sval = self.eval_expr(expr, env);
                if let Some(frame) = self.loops.last_mut() {
                    frame.exits.push(env.values.clone());
                }
                let sty = self.ap.type_info.expr_type(expr.id).clone();
                let mut body_env = env.clone();
                self.defer_scopes.push(Vec::new());
                self.bind_pattern(pat, &sval, &sty, &mut body_env);
                let flow = self.eval_stmts(body, &mut body_env);
                let scope_defers = self.defer_scopes.pop().unwrap_or_default();
                if flow == Flow::Fallthrough {
                    if !scope_defers.is_empty() {
                        self.run_defer_entries(&scope_defers, &mut body_env);
                    }
                    for vid in outer_vids {
                        if let Some(v) = body_env.values.get(&vid) {
                            env.values.insert(vid, v.clone());
                        }
                    }
                }
                flow
            }
            StmtKind::For(var, _, _, body) => {
                let elem_val = for_iter
                    .map(|(ival, ety)| self.project_index(ival, ety))
                    .unwrap_or_default();
                let mut body_env = env.clone();
                self.defer_scopes.push(Vec::new());
                self.bind_new(&mut body_env, var.clone(), elem_val);
                let flow = self.eval_stmts(body, &mut body_env);
                let scope_defers = self.defer_scopes.pop().unwrap_or_default();
                if flow == Flow::Fallthrough {
                    if !scope_defers.is_empty() {
                        self.run_defer_entries(&scope_defers, &mut body_env);
                    }
                    for vid in outer_vids {
                        if let Some(v) = body_env.values.get(&vid) {
                            env.values.insert(vid, v.clone());
                        }
                    }
                }
                flow
            }
            StmtKind::ForRange(var, _, _, _, _, body) => {
                let mut body_env = env.clone();
                self.defer_scopes.push(Vec::new());
                self.bind_new(&mut body_env, var.clone(), AbsVal::default());
                let flow = self.eval_stmts(body, &mut body_env);
                let scope_defers = self.defer_scopes.pop().unwrap_or_default();
                if flow == Flow::Fallthrough {
                    if !scope_defers.is_empty() {
                        self.run_defer_entries(&scope_defers, &mut body_env);
                    }
                    for vid in outer_vids {
                        if let Some(v) = body_env.values.get(&vid) {
                            env.values.insert(vid, v.clone());
                        }
                    }
                }
                flow
            }
            _ => Flow::Fallthrough,
        }
    }

    fn eval_scoped_block(&mut self, stmts: &[Stmt], env: &mut Env) -> Flow {
        let outer_bindings = env.bindings.clone();
        let borrow_mark = self.frozen.len();
        self.defer_scopes.push(Vec::new());
        let flow = self.eval_stmts(stmts, env);
        let scope_defers = self.defer_scopes.pop().unwrap_or_default();
        if flow == Flow::Fallthrough && !scope_defers.is_empty() {
            self.run_defer_entries(&scope_defers, env);
        }
        env.bindings = outer_bindings;
        self.frozen.truncate(borrow_mark);
        flow
    }

    fn eval_stmts(&mut self, stmts: &[Stmt], env: &mut Env) -> Flow {
        let line = self.line;
        let flow = self.eval_stmts_inner(stmts, env);
        self.line = line;
        flow
    }

    fn eval_stmts_inner(&mut self, stmts: &[Stmt], env: &mut Env) -> Flow {
        for stmt in stmts {
            self.line = stmt.line;
            match &stmt.kind {
                StmtKind::Let(name, _, _, rhs) | StmtKind::ScopedLet(name, _, _, rhs) => {
                    let v = self.eval_expr(rhs, env);
                    self.bind_new(env, name.clone(), v);
                }
                StmtKind::LetTuple(binds, _, rhs) => {
                    let v = self.eval_expr(rhs, env);
                    for (idx, b) in binds.iter().enumerate() {
                        if b.name == "_" {
                            continue;
                        }
                        let ev = v.project_field(&idx.to_string());
                        self.bind_new(env, b.name.clone(), ev);
                    }
                }
                StmtKind::Assign(name, rhs) => {
                    let v = self.eval_expr(rhs, env);
                    self.record_slot_write(name, env);
                    if self.is_mut_param_slot(name, env) {
                        self.check_escape(&v);
                    }
                    Self::env_set(env, name, v);
                }
                StmtKind::FieldAssign(base, field, rhs) => {
                    let (bval, indexed_target) = self.eval_indexed_field_base(base, env);
                    let rval = self.eval_expr(rhs, env);
                    if let Some((cval, mut path_after_idx)) = indexed_target {
                        self.record_write(&cval);
                        path_after_idx.push(field.as_str());
                        self.store_into_direct_field(&cval, &path_after_idx, &rval);
                        if let Some((post_cval, post_path)) = self.eval_indexed_field_post(base, env) {
                            let mut full_post = post_path;
                            full_post.push(field.as_str());
                            self.store_into_direct_field(&post_cval, &full_post, &rval);
                        }
                    } else if let Some((root, mut path, _)) = Self::split_place_chain(base) {
                        self.record_slot_write(root, env);
                        path.push(field.as_str());
                        if self.is_mut_param_slot(root, env) {
                            self.check_escape(&rval);
                        }
                        if let Some(st) = Self::env_get_mut(env, root) {
                            st.set_field_path(&path, rval);
                        }
                    } else {
                        self.store_into_reachable(&bval, &rval);
                    }
                }
                StmtKind::IndexAssign(base, idx, rhs) => {
                    let bval = self.eval_expr(base, env);
                    let _ = self.eval_expr(idx, env);
                    let rval = self.eval_expr(rhs, env);
                    self.record_write(&bval);
                    let bty = self.ap.type_info.expr_type(base.id).clone();
                    if self.ap.can_store_shared(&bty) {
                        self.store_into_direct(&bval, &rval);
                    }
                }
                StmtKind::CompoundAssign(target, _, rhs) => {
                    match target {
                        CompoundTarget::Var(name) => self.record_slot_write(name, env),
                        CompoundTarget::Field(base, _) => {
                            let (_, container) = self.eval_indexed_field_base(base, env);
                            if let Some((container, _)) = container {
                                self.record_write(&container);
                            } else {
                                self.record_place_write(base, env, None);
                            }
                        }
                        CompoundTarget::Index(base, idx) => {
                            let target = self.eval_expr(base, env);
                            self.eval_expr(idx, env);
                            self.record_write(&target);
                        }
                    }
                    let _ = self.eval_expr(rhs, env);
                }
                StmtKind::Expr(e) | StmtKind::Assert(e) => {
                    let _ = self.eval_expr(e, env);
                }
                StmtKind::Return(opt) => {
                    if let Some(e) = opt {
                        let v = self.eval_expr(e, env);
                        self.check_escape(&v);
                        self.ret_val.join(&v);
                    }
                    self.unwind_defers_from(0, env);
                    self.record_exit_mut_params(env);
                    return Flow::Jump;
                }
                StmtKind::Break => {
                    let min_depth = self
                        .loops
                        .last()
                        .map(|f| f.defer_depth)
                        .unwrap_or(self.defer_scopes.len());
                    self.unwind_defers_from(min_depth, env);
                    if let Some(frame) = self.loops.last_mut() {
                        frame.exits.push(env.values.clone());
                    }
                    return Flow::Jump;
                }
                StmtKind::Continue => {
                    let min_depth = self
                        .loops
                        .last()
                        .map(|f| f.defer_depth)
                        .unwrap_or(self.defer_scopes.len());
                    self.unwind_defers_from(min_depth, env);
                    if let Some(frame) = self.loops.last_mut() {
                        frame.backedges.push(env.values.clone());
                    }
                    return Flow::Jump;
                }
                StmtKind::If(c, t, e) => {
                    let _ = self.eval_expr(c, env);
                    let outer_vids: Vec<usize> = env.values.keys().copied().collect();
                    let mut then_env = env.clone();
                    let tf = self.eval_scoped_block(t, &mut then_env);
                    let mut else_env = env.clone();
                    let ef = self.eval_scoped_block(e, &mut else_env);
                    match (tf, ef) {
                        (Flow::Jump, Flow::Jump) => return Flow::Jump,
                        (Flow::Fallthrough, Flow::Jump) => {
                            for vid in outer_vids {
                                if let Some(v) = then_env.values.get(&vid) {
                                    env.values.insert(vid, v.clone());
                                }
                            }
                        }
                        (Flow::Jump, Flow::Fallthrough) => {
                            for vid in outer_vids {
                                if let Some(v) = else_env.values.get(&vid) {
                                    env.values.insert(vid, v.clone());
                                }
                            }
                        }
                        (Flow::Fallthrough, Flow::Fallthrough) => {
                            for vid in outer_vids {
                                let mut joined = AbsVal::default();
                                if let Some(v) = then_env.values.get(&vid) {
                                    joined.join(v);
                                }
                                if let Some(v) = else_env.values.get(&vid) {
                                    joined.join(v);
                                }
                                env.values.insert(vid, joined);
                            }
                        }
                    }
                }
                StmtKind::Match(scrut, arms) => {
                    let sval = self.eval_expr(scrut, env);
                    let sty = self.ap.type_info.expr_type(scrut.id).clone();
                    let outer_vids: Vec<usize> = env.values.keys().copied().collect();
                    let mut live_arms = Vec::new();
                    for arm in arms {
                        let mut arm_env = env.clone();
                        let borrow_mark = self.frozen.len();
                        self.defer_scopes.push(Vec::new());
                        self.bind_pattern(&arm.pattern, &sval, &sty, &mut arm_env);
                        let flow = self.eval_stmts(&arm.body, &mut arm_env);
                        let scope_defers = self.defer_scopes.pop().unwrap_or_default();
                        if flow == Flow::Fallthrough {
                            if !scope_defers.is_empty() {
                                self.run_defer_entries(&scope_defers, &mut arm_env);
                            }
                            live_arms.push(arm_env.values);
                        }
                        self.frozen.truncate(borrow_mark);
                    }
                    if live_arms.is_empty() && !arms.is_empty() {
                        return Flow::Jump;
                    }
                    if !live_arms.is_empty() {
                        for vid in outer_vids {
                            let mut joined = AbsVal::default();
                            for avals in &live_arms {
                                if let Some(val) = avals.get(&vid) {
                                    joined.join(val);
                                }
                            }
                            env.values.insert(vid, joined);
                        }
                    }
                }
                StmtKind::While(..) | StmtKind::WhileLet { .. } | StmtKind::For(..) | StmtKind::ForRange(..) => {
                    let borrow_mark = self.frozen.len();
                    self.eval_loop_stmt(stmt, env);
                    self.frozen.truncate(borrow_mark);
                }
                StmtKind::Defer(body) => {
                    if let Some(scope) = self.defer_scopes.last_mut() {
                        scope.push(DeferEntry {
                            bindings: env.bindings.clone(),
                            body: body.clone(),
                        });
                    }
                }
                StmtKind::Handle(..) => unreachable!("handler specialization must run before alias analysis"),
                StmtKind::Arena(body) | StmtKind::Scope(body) | StmtKind::Block(body) => {
                    let outer_vids: Vec<usize> = env.values.keys().copied().collect();
                    let mut inner_env = env.clone();
                    let flow = self.eval_scoped_block(body, &mut inner_env);
                    if flow == Flow::Fallthrough {
                        for vid in outer_vids {
                            if let Some(v) = inner_env.values.get(&vid) {
                                env.values.insert(vid, v.clone());
                            }
                        }
                    } else {
                        return Flow::Jump;
                    }
                }
                StmtKind::Lock { mutex, binding, body, .. } => {
                    let origins = self.eval_expr(mutex, env);
                    let borrow_mark = self.frozen.len();
                    let outer_vids: Vec<usize> = env.values.keys().copied().collect();
                    let mut inner_env = env.clone();
                    let slot = self.bind_lock(mutex, binding, origins, &mut inner_env);
                    self.defer_scopes.push(Vec::new());
                    let flow = self.eval_stmts(body, &mut inner_env);
                    let scope_defers = self.defer_scopes.pop().unwrap_or_default();
                    if flow == Flow::Fallthrough {
                        if !scope_defers.is_empty() {
                            self.run_defer_entries(&scope_defers, &mut inner_env);
                        }
                        for vid in outer_vids {
                            if let Some(v) = inner_env.values.get(&vid) {
                                env.values.insert(vid, v.clone());
                            }
                        }
                    }
                    self.frozen.truncate(borrow_mark);
                    self.end_lock(mutex, slot);
                    if flow != Flow::Fallthrough {
                        return Flow::Jump;
                    }
                }
                StmtKind::Spawn(_, args) => {
                    for a in args {
                        let value = self.eval_expr(&a.expr, env);
                        self.publish(&value);
                        if a.is_move && !self.frozen.is_empty() {
                            self.reject_frozen(&self.mut_arg_keys(&a.expr, env));
                        }
                    }
                }
            }
        }
        Flow::Fallthrough
    }

    fn normalize_loc(loc: &Loc) -> Loc {
        match loc {
            Loc::Param(i, p) => Loc::Param(*i, p.clone()),
            Loc::Fresh(chain) => Loc::Fresh(chain.clone()),
            Loc::Lock(id) => Loc::Fresh(vec![0, *id]),
            Loc::SharedParam => Loc::Fresh(vec![0]),
            Loc::StringView => Loc::StringView,
            Loc::View(owner) => Loc::View(Box::new(Self::normalize_loc(owner))),
        }
    }

    fn normalize_val(val: &AbsVal) -> AbsVal {
        let mut out = AbsVal::default();
        for loc in &val.locs {
            out.locs.insert(Self::normalize_loc(loc));
        }
        for (k, v) in &val.fields {
            let nv = Self::normalize_val(v);
            if !nv.is_empty() {
                out.fields.entry(k.clone()).or_default().join(&nv);
            }
        }
        out.cap_depth(MAX_VAL_DEPTH);
        out
    }

    fn build_summary(&self) -> FuncSummary {
        let mut summary = FuncSummary {
            writes: self.writes.clone(),
            mut_places: self.mut_places.clone(),
            ret: Self::normalize_val(&self.ret_val),
            published: Self::normalize_val(&self.published),
            mut_rebind: self
                .exit_mut_params
                .iter()
                .map(|o| o.as_ref().map(Self::normalize_val))
                .collect(),
            param_stores: HashMap::new(),
            fresh_stores: HashMap::new(),
            fresh_can_store: HashMap::new(),
        };
        for (loc, val) in &self.heap_edges {
            if val.is_empty() {
                continue;
            }
            let nloc = Self::normalize_loc(loc);
            let nval = Self::normalize_val(val);
            match nloc {
                Loc::Param(_, _) => {
                    summary.param_stores.entry(nloc).or_default().join(&nval);
                }
                Loc::Fresh(slot) => {
                    summary.fresh_stores.entry(slot).or_default().join(&nval);
                }
                _ => {}
            }
        }
        for (loc, &cs) in &self.loc_can_store {
            if let Loc::Fresh(slot) = Self::normalize_loc(loc) {
                let entry = summary.fresh_can_store.entry(slot).or_insert(false);
                *entry |= cs;
            }
        }
        summary
    }
}

fn run_func_analysis(
    ap: &AliasProg,
    f: &FuncDef,
    func_label: &str,
    summaries: &HashMap<String, FuncSummary>,
    emit_diags: bool,
    diags: &mut Vec<Diagnostic>,
) -> FuncSummary {
    let mut loc_can_store = HashMap::new();
    let mut env = Env::default();
    let mut param_vars = Vec::with_capacity(f.params.len());
    for (idx, p) in f.params.iter().enumerate() {
        let include_shared = emit_diags && !p.is_mut && p.access != ParamAccess::NoaliasReadonly;
        let val = ap.build_param_val(idx, Vec::new(), &p.ty, include_shared, &mut loc_can_store);
        env.bindings.insert(p.name.clone(), idx);
        env.values.insert(idx, val);
        param_vars.push((idx, idx, p.is_mut));
    }
    let mut analyzer = Analyzer {
        ap,
        summaries,
        func_label,
        param_vars,
        readonly: f.params.iter().enumerate().filter_map(|(i, p)| matches!(p.access, ParamAccess::Readonly | ParamAccess::NoaliasReadonly).then_some(i)).collect(),
        exclusive: f.params.iter().enumerate().filter_map(|(i, p)| (p.access == ParamAccess::NoaliasReadonly || p.access == ParamAccess::NoaliasMut).then_some(i)).collect(),
        line: f.line,
        emit_diags,
        diags,
        heap_edges: HashMap::new(),
        loc_can_store,
        ret_val: AbsVal::default(),
        published: AbsVal::default(),
        writes: HashSet::new(),
        mut_places: HashSet::new(),
        lock_origins: HashMap::new(),
        lock_slots: HashMap::new(),
        exit_mut_params: vec![None; f.params.len()],
        loops: Vec::new(),
        defer_scopes: Vec::new(),
        next_var: f.params.len(),
        frozen: Vec::new(),
    };
    if analyzer.eval_scoped_block(&f.body, &mut env) == Flow::Fallthrough {
        analyzer.record_exit_mut_params(&env);
    }
    analyzer.build_summary()
}

pub(super) fn check_mut_aliases(
    prog: &Program,
    type_info: &TypeInfo,
    diags: &mut Vec<Diagnostic>,
) -> HashMap<String, HashSet<usize>> {
    let ap = AliasProg::new(prog, type_info);
    let mut func_order: Vec<(String, &FuncDef)> = Vec::new();
    for f in &prog.funcs {
        if f.extern_c.is_none() {
            func_order.push((f.name.clone(), f));
        }
    }
    for imp in &prog.impls {
        for m in &imp.methods {
            if m.extern_c.is_none() {
                func_order.push((format!("{}__{}", imp.struct_name, m.name), m));
            }
        }
    }

    let mut summaries: HashMap<String, FuncSummary> = HashMap::new();
    let mut dummy_diags = Vec::new();
    loop {
        let mut changed = false;
        for (key, fdef) in &func_order {
            let next = run_func_analysis(&ap, fdef, key, &summaries, false, &mut dummy_diags);
            let entry = summaries.entry(key.clone()).or_default();
            if entry.join(&next) {
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    for f in &prog.funcs {
        if f.extern_c.is_some() {
            continue;
        }
        let label = ap
            .display_names
            .get(&f.name)
            .map(String::as_str)
            .unwrap_or(&f.name);
        let _ = run_func_analysis(&ap, f, label, &summaries, true, diags);
    }

    for imp in &prog.impls {
        for m in &imp.methods {
            if m.extern_c.is_some() {
                continue;
            }
            let key = format!("{}__{}", imp.struct_name, m.name);
            let label = ap
                .display_names
                .get(&key)
                .map(String::as_str)
                .unwrap_or(&m.name);
            let _ = run_func_analysis(&ap, m, label, &summaries, true, diags);
        }
    }

    for t in &prog.tests {
        let label = format!("test \"{}\"", t.name);
        let mut analyzer = Analyzer {
            ap: &ap,
            summaries: &summaries,
            func_label: &label,
            param_vars: Vec::new(),
            readonly: HashSet::new(),
            exclusive: HashSet::new(),
            line: 1,
            emit_diags: true,
            diags,
            heap_edges: HashMap::new(),
            loc_can_store: HashMap::new(),
            ret_val: AbsVal::default(),
            published: AbsVal::default(),
            writes: HashSet::new(),
            mut_places: HashSet::new(),
            lock_origins: HashMap::new(),
            lock_slots: HashMap::new(),
            exit_mut_params: Vec::new(),
            loops: Vec::new(),
            defer_scopes: Vec::new(),
            next_var: 0,
            frozen: Vec::new(),
        };
        let mut env = Env::default();
        let _ = analyzer.eval_scoped_block(&t.body, &mut env);
    }

    for fz in &prog.fuzzes {
        let label = format!("fuzz \"{}\"", fz.name);
        let mut analyzer = Analyzer {
            ap: &ap,
            summaries: &summaries,
            func_label: &label,
            param_vars: Vec::new(),
            readonly: HashSet::new(),
            exclusive: HashSet::new(),
            line: 1,
            emit_diags: true,
            diags,
            heap_edges: HashMap::new(),
            loc_can_store: HashMap::new(),
            ret_val: AbsVal::default(),
            published: AbsVal::default(),
            writes: HashSet::new(),
            mut_places: HashSet::new(),
            lock_origins: HashMap::new(),
            lock_slots: HashMap::new(),
            exit_mut_params: Vec::new(),
            loops: Vec::new(),
            defer_scopes: Vec::new(),
            next_var: 0,
            frozen: Vec::new(),
        };
        let mut env = Env::default();
        for p in &fz.params {
            analyzer.bind_new(&mut env, p.name.clone(), AbsVal::default());
        }
        let _ = analyzer.eval_scoped_block(&fz.body, &mut env);
    }

    summaries.into_iter().filter_map(|(name, summary)| {
        let mut mutated = summary.mut_places;
        mutated.extend(summary.writes.into_iter().filter_map(|loc| {
            match loc {
                Loc::Param(index, _) => Some(index),
                _ => None,
            }
        }));
        (!mutated.is_empty()).then_some((name, mutated))
    }).collect()
}
