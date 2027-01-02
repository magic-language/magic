use super::*;
use std::collections::{HashSet, VecDeque};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Native,
    Wasm,
    #[cfg(test)]
    WasmTest,
}

pub struct Codegen<'a> {
    pub structs: HashMap<&'a str, &'a MirStruct>,
    pub enums: HashMap<&'a str, &'a MirEnum>,
    pub eligible: HashSet<&'a str>,
    target: Target,
}

impl<'a> Codegen<'a> {
    pub fn select(mir: &'a MirProgram, target: Target) -> Self {
        Self::select_counted(mir, target).0
    }

    fn select_counted(mir: &'a MirProgram, target: Target) -> (Self, usize) {
        let mut selected = Self {
            structs: HashMap::new(),
            enums: HashMap::new(),
            eligible: HashSet::new(),
            target,
        };
        let mut steps: usize = 0;

        let n_structs = mir.structs.len();
        let n_types = n_structs + mir.enums.len();
        let mut struct_idx: HashMap<&'a str, usize> = HashMap::with_capacity(n_structs);
        for (i, sd) in mir.structs.iter().enumerate() {
            struct_idx.insert(sd.name.as_str(), i);
        }
        let mut enum_idx: HashMap<&'a str, usize> = HashMap::with_capacity(mir.enums.len());
        for (i, ed) in mir.enums.iter().enumerate() {
            enum_idx.insert(ed.name.as_str(), n_structs + i);
        }

        let mut finite_rem: Vec<usize> = vec![0; n_types];
        let mut finite_bad: Vec<bool> = vec![false; n_types];
        let mut rev_finite: Vec<Vec<usize>> = vec![Vec::new(); n_types];
        let mut dep_seen: Vec<usize> = Vec::new();
        for (i, sd) in mir.structs.iter().enumerate() {
            dep_seen.clear();
            for (_, ty) in &sd.fields {
                Self::collect_finite_deps(ty, &struct_idx, &enum_idx, &mut dep_seen, &mut finite_bad[i]);
            }
            dep_seen.sort_unstable();
            dep_seen.dedup();
            finite_rem[i] = dep_seen.len();
            for &d in &dep_seen {
                rev_finite[d].push(i);
            }
        }
        for (i, ed) in mir.enums.iter().enumerate() {
            let node = n_structs + i;
            dep_seen.clear();
            for (_, fields) in &ed.variants {
                for ty in fields {
                    Self::collect_finite_deps(ty, &struct_idx, &enum_idx, &mut dep_seen, &mut finite_bad[node]);
                }
            }
            dep_seen.sort_unstable();
            dep_seen.dedup();
            finite_rem[node] = dep_seen.len();
            for &d in &dep_seen {
                rev_finite[d].push(node);
            }
        }
        let mut finite_q: VecDeque<usize> = VecDeque::new();
        let mut is_finite: Vec<bool> = vec![false; n_types];
        for node in 0..n_types {
            steps += 1;
            if !finite_bad[node] && finite_rem[node] == 0 {
                is_finite[node] = true;
                finite_q.push_back(node);
            }
        }
        while let Some(u) = finite_q.pop_front() {
            steps += 1;
            if u < n_structs {
                let sd = &mir.structs[u];
                selected.structs.insert(sd.name.as_str(), sd);
            } else {
                let ed = &mir.enums[u - n_structs];
                selected.enums.insert(ed.name.as_str(), ed);
            }
            for &v in &rev_finite[u] {
                steps += 1;
                if finite_bad[v] || is_finite[v] {
                    continue;
                }
                finite_rem[v] -= 1;
                if finite_rem[v] == 0 {
                    is_finite[v] = true;
                    finite_q.push_back(v);
                }
            }
        }

        let mut rev_support: Vec<Vec<usize>> = vec![Vec::new(); n_types];
        let mut rej_type_q: VecDeque<usize> = VecDeque::new();
        let mut type_alive: Vec<bool> = is_finite.clone();
        for node in 0..n_types {
            if !type_alive[node] {
                continue;
            }
            steps += 1;
            dep_seen.clear();
            let mut ok = true;
            if node < n_structs {
                if target != Target::Native && mir.structs[node].value {
                    ok = false;
                }
                for (_, ty) in &mir.structs[node].fields {
                    if !selected.collect_support_deps(ty, &struct_idx, &enum_idx, &mut dep_seen) {
                        ok = false;
                    }
                }
            } else {
                for (_, fields) in &mir.enums[node - n_structs].variants {
                    for ty in fields {
                        if !selected.collect_support_deps(ty, &struct_idx, &enum_idx, &mut dep_seen) {
                            ok = false;
                        }
                    }
                }
            }
            dep_seen.sort_unstable();
            dep_seen.dedup();
            for &d in &dep_seen {
                if !type_alive[d] {
                    ok = false;
                }
                rev_support[d].push(node);
            }
            if !ok {
                type_alive[node] = false;
                rej_type_q.push_back(node);
            }
        }
        while let Some(u) = rej_type_q.pop_front() {
            steps += 1;
            if u < n_structs {
                selected.structs.remove(mir.structs[u].name.as_str());
            } else {
                selected.enums.remove(mir.enums[u - n_structs].name.as_str());
            }
            for &v in &rev_support[u] {
                steps += 1;
                if type_alive[v] {
                    type_alive[v] = false;
                    rej_type_q.push_back(v);
                }
            }
        }

        let n_funcs = mir.funcs.len();
        let mut fn_idx: HashMap<&'a str, usize> = HashMap::with_capacity(n_funcs);
        for (i, f) in mir.funcs.iter().enumerate() {
            fn_idx.insert(f.name.as_str(), i);
        }
        let mut fn_alive: Vec<bool> = vec![false; n_funcs];
        for (i, f) in mir.funcs.iter().enumerate() {
            steps += 1;
            if (target != Target::Native || f.needs.iter().all(|c| matches!(c.as_str(), "io" | "clock" | "fs" | "net" | "env" | "rand" | "exec" | "proc" | "ffi" | "async" | "par")))
                && selected.supports(&f.ret)
                && f.params.iter().all(|p| selected.supports(&p.ty))
                && f.locals.iter().all(|l| selected.supports(&l.ty))
            {
                fn_alive[i] = true;
                selected.eligible.insert(f.name.as_str());
            }
        }

        let mut rev_callers: Vec<Vec<usize>> = vec![Vec::new(); n_funcs];
        let mut rej_fn_q: VecDeque<usize> = VecDeque::new();
        let mut callees: Vec<usize> = Vec::new();
        for (i, f) in mir.funcs.iter().enumerate() {
            if !fn_alive[i] {
                continue;
            }
            steps += 1;
            callees.clear();
            let mut local_ok = selected.block_scan(&f.body, &fn_idx, &mut callees);
            callees.sort_unstable();
            callees.dedup();
            for &c in &callees {
                if !fn_alive[c] {
                    local_ok = false;
                }
                rev_callers[c].push(i);
            }
            if !local_ok {
                fn_alive[i] = false;
                selected.eligible.remove(f.name.as_str());
                rej_fn_q.push_back(i);
            }
        }
        while let Some(u) = rej_fn_q.pop_front() {
            steps += 1;
            for &v in &rev_callers[u] {
                steps += 1;
                if fn_alive[v] {
                    fn_alive[v] = false;
                    selected.eligible.remove(mir.funcs[v].name.as_str());
                    rej_fn_q.push_back(v);
                }
            }
        }
        (selected, steps)
    }

    fn collect_finite_deps(
        ty: &Type,
        struct_idx: &HashMap<&str, usize>,
        enum_idx: &HashMap<&str, usize>,
        out: &mut Vec<usize>,
        bad: &mut bool,
    ) {
        match ty {
            Type::Struct(name) => match struct_idx.get(name.as_str()) {
                Some(&id) => out.push(id),
                None => *bad = true,
            },
            Type::Enum(name) => match enum_idx.get(name.as_str()) {
                Some(&id) => out.push(id),
                None => *bad = true,
            },
            Type::Array(inner, _) | Type::Option(inner) => Self::collect_finite_deps(inner, struct_idx, enum_idx, out, bad),
            Type::Result(ok, err) => {
                Self::collect_finite_deps(ok, struct_idx, enum_idx, out, bad);
                Self::collect_finite_deps(err, struct_idx, enum_idx, out, bad);
            }
            _ => {}
        }
    }

    fn collect_support_deps(
        &self,
        ty: &Type,
        struct_idx: &HashMap<&str, usize>,
        enum_idx: &HashMap<&str, usize>,
        out: &mut Vec<usize>,
    ) -> bool {
        match ty {
            Type::Bool | Type::Void | Type::Str | Type::StrBuf => true,
            Type::File | Type::Context => self.target == Target::Native,
            Type::BytesView | Type::StrView | Type::Simd(_) | Type::Mask(_) => true,
            Type::Array(t, _) => self.target == Target::Native && self.collect_support_deps(t, struct_idx, enum_idx, out),
            Type::Chan(inner) | Type::Mutex(inner) => {
                self.target == Target::Native && self.collect_support_deps(inner, struct_idx, enum_idx, out)
            }
            Type::List(t) | Type::Option(t) | Type::Pool(t) | Type::Id(t) | Type::Table(t) | Type::Idx(t) | Type::ArenaRef(t) => {
                self.collect_support_deps(t, struct_idx, enum_idx, out)
            }
            Type::Map(k, v) => {
                k.is_map_key()
                    && **k != Type::Unknown
                    && self.collect_support_deps(k, struct_idx, enum_idx, out)
                    && self.collect_support_deps(v, struct_idx, enum_idx, out)
            }
            Type::Set(k) => {
                k.is_map_key()
                    && **k != Type::Unknown
                    && self.collect_support_deps(k, struct_idx, enum_idx, out)
            }
            Type::Result(ok, err) => {
                self.collect_support_deps(ok, struct_idx, enum_idx, out)
                    && self.collect_support_deps(err, struct_idx, enum_idx, out)
            }
            Type::Struct(s) => match struct_idx.get(s.as_str()) {
                Some(&id) => {
                    out.push(id);
                    true
                }
                None => false,
            },
            Type::Enum(s) => match enum_idx.get(s.as_str()) {
                Some(&id) => {
                    out.push(id);
                    true
                }
                None => false,
            },
            _ => ty.is_int() || ty.is_float(),
        }
    }

    fn collect_json_decode_invs(
        &self,
        ty: &Type,
        fn_idx: &HashMap<&str, usize>,
        visiting: &mut HashSet<String>,
        callees: &mut Vec<usize>,
    ) -> bool {
        match ty {
            Type::Struct(name) => {
                if !visiting.insert(name.clone()) {
                    return true;
                }
                let mut ok = true;
                if let Some(sd) = self.structs.get(name.as_str()) {
                    if let Some(ref inv_fn) = sd.json_inv_fn {
                        match fn_idx.get(inv_fn.as_str()) {
                            Some(&id) => callees.push(id),
                            None => ok = false,
                        }
                    }
                    for (_, fty) in &sd.fields {
                        if !self.collect_json_decode_invs(fty, fn_idx, visiting, callees) {
                            ok = false;
                        }
                    }
                }
                visiting.remove(name);
                ok
            }
            Type::List(inner) | Type::Option(inner) => {
                self.collect_json_decode_invs(inner, fn_idx, visiting, callees)
            }
            Type::Map(_, v) => self.collect_json_decode_invs(v, fn_idx, visiting, callees),
            Type::Result(ok, err) => {
                self.collect_json_decode_invs(ok, fn_idx, visiting, callees)
                    && self.collect_json_decode_invs(err, fn_idx, visiting, callees)
            }
            _ => true,
        }
    }

    fn explain_json_decode_invs(
        &self,
        mir: &'a MirProgram,
        fn_name: &str,
        ty: &Type,
        visiting: &mut HashSet<String>,
        seen: &mut HashSet<&'a str>,
    ) -> Option<String> {
        match ty {
            Type::Struct(name) => {
                if !visiting.insert(name.clone()) {
                    return None;
                }
                let mut reason = None;
                if let Some(sd) = self.structs.get(name.as_str()) {
                    if let Some(ref inv_fn) = sd.json_inv_fn
                        && !self.eligible.contains(inv_fn.as_str())
                    {
                        if let Some(g) = mir.funcs.iter().find(|g| g.name == *inv_fn)
                            && !seen.contains(g.name.as_str())
                        {
                            reason = self.explain_fn(mir, g, seen);
                        }
                        if reason.is_none() {
                            reason = Some(format!("`{fn_name}` uses unsupported invariant `{inv_fn}`"));
                        }
                    }
                    if reason.is_none() {
                        for (_, fty) in &sd.fields {
                            if let Some(r) = self.explain_json_decode_invs(mir, fn_name, fty, visiting, seen) {
                                reason = Some(r);
                                break;
                            }
                        }
                    }
                }
                visiting.remove(name);
                reason
            }
            Type::List(inner) | Type::Option(inner) => {
                self.explain_json_decode_invs(mir, fn_name, inner, visiting, seen)
            }
            Type::Map(_, v) => self.explain_json_decode_invs(mir, fn_name, v, visiting, seen),
            Type::Result(ok, err) => self
                .explain_json_decode_invs(mir, fn_name, ok, visiting, seen)
                .or_else(|| self.explain_json_decode_invs(mir, fn_name, err, visiting, seen)),
            _ => None,
        }
    }

    fn expr_scan(&self, e: &MirExpr, fn_idx: &HashMap<&str, usize>, callees: &mut Vec<usize>) -> bool {
        if !self.supports(&e.ty) {
            return self.target == Target::Native && matches!(&e.kind, MirExprKind::Intrinsic { name, args }
                if ((name == "map_new" || name == "set_new" || name == "table_new") && args.is_empty()) || name == "chan");
        }
        match &e.kind {
            MirExprKind::ConstStr(_) | MirExprKind::ConstInt(_) | MirExprKind::ConstFloat(_)
            | MirExprKind::ConstBool(_) | MirExprKind::Zero | MirExprKind::Local(_) => true,
            MirExprKind::UnaryOp { expr, .. }
            | MirExprKind::Cast { expr, .. }
            | MirExprKind::FieldGet { base: expr, .. }
            | MirExprKind::SliceLen { slice: expr }
            | MirExprKind::PoolLen { pool: expr }
            | MirExprKind::PoolCap { pool: expr }
            | MirExprKind::IdIndex { id: expr }
            | MirExprKind::IdGen { id: expr }
            | MirExprKind::Try { expr, .. }
            | MirExprKind::DeepClone(expr) => self.expr_scan(expr, fn_idx, callees),
            MirExprKind::PoolNew { cap, elem_ty } => {
                self.supports(elem_ty) && self.expr_scan(cap, fn_idx, callees)
            }
            MirExprKind::BinOp { lhs, rhs, .. }
            | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
            | MirExprKind::PoolInsert { pool: lhs, val: rhs }
            | MirExprKind::PoolGet { pool: lhs, id: rhs }
            | MirExprKind::PoolRemove { pool: lhs, id: rhs } => {
                self.expr_scan(lhs, fn_idx, callees) && self.expr_scan(rhs, fn_idx, callees)
            }
            MirExprKind::SliceAlloc { len, init, elem_ty } => {
                self.supports(elem_ty)
                    && self.expr_scan(len, fn_idx, callees)
                    && self.expr_scan(init, fn_idx, callees)
            }
            MirExprKind::PoolSet { pool, id, val } => {
                self.expr_scan(pool, fn_idx, callees)
                    && self.expr_scan(id, fn_idx, callees)
                    && self.expr_scan(val, fn_idx, callees)
            }
            MirExprKind::If { cond, then_expr, else_expr } => {
                self.expr_scan(cond, fn_idx, callees)
                    && self.expr_scan(then_expr, fn_idx, callees)
                    && self.expr_scan(else_expr, fn_idx, callees)
            }
            MirExprKind::Construct { fields, .. }
            | MirExprKind::ConstructEnum { fields, .. }
            | MirExprKind::ListLit(fields)
            | MirExprKind::Interp(fields) => fields.iter().all(|f| self.expr_scan(f, fn_idx, callees)),
            MirExprKind::MapLit(entries) => {
                entries.iter().all(|(k, v)| self.expr_scan(k, fn_idx, callees) && self.expr_scan(v, fn_idx, callees))
            }
            MirExprKind::ConstructWrapper { payload, .. } => {
                payload.as_ref().is_none_or(|p| self.expr_scan(p, fn_idx, callees))
            }
            MirExprKind::Call { func, args } => match fn_idx.get(func.as_str()) {
                Some(&id) => {
                    callees.push(id);
                    args.iter().all(|a| self.expr_scan(&a.expr, fn_idx, callees))
                }
                None => false,
            },
            MirExprKind::Intrinsic { name, args } if name == "list_push" => {
                matches!(&args[0].ty, Type::List(t) if **t == args[1].ty)
                    && args.iter().all(|a| self.expr_scan(a, fn_idx, callees))
            }
            MirExprKind::Intrinsic { name, args } if name == "list_extend" => {
                matches!((&args[0].ty, &args[1].ty), (Type::List(a), Type::List(b)) if a == b)
                    && args.iter().all(|a| self.expr_scan(a, fn_idx, callees))
            }
            MirExprKind::Intrinsic { name, args } => {
                if self.target == Target::Native && name == "parallel_map_with" {
                    if args.len() != 3 {
                        return false;
                    }
                    match &args[2].kind {
                        MirExprKind::FnRef(callee) => match fn_idx.get(callee.as_str()) {
                            Some(&id) => callees.push(id),
                            None => return false,
                        },
                        MirExprKind::Lambda { pre, body, .. } => {
                            if !self.block_scan(pre, fn_idx, callees) || !self.expr_scan(body, fn_idx, callees) {
                                return false;
                            }
                        }
                        _ => return false,
                    }
                    return self.expr_scan(&args[0], fn_idx, callees) && self.expr_scan(&args[1], fn_idx, callees);
                }
                if name == "json_decode"
                    && !self.collect_json_decode_invs(&e.ty, fn_idx, &mut HashSet::new(), callees)
                {
                    return false;
                }
                self.intrinsic(name) && args.iter().all(|a| self.expr_scan(a, fn_idx, callees))
            }
            MirExprKind::FnRef(_) | MirExprKind::Lambda { .. } => false,
        }
    }

    fn place_scan(&self, place: &MirPlace, fn_idx: &HashMap<&str, usize>, callees: &mut Vec<usize>) -> bool {
        match place {
            MirPlace::Local(_) => true,
            MirPlace::Field(base, ..) => self.place_scan(base, fn_idx, callees),
            MirPlace::Index(base, idx, elem_ty, _) => {
                self.supports(elem_ty)
                    && self.place_scan(base, fn_idx, callees)
                    && self.expr_scan(idx, fn_idx, callees)
            }
        }
    }

    fn block_scan(&self, stmts: &[MirStmt], fn_idx: &HashMap<&str, usize>, callees: &mut Vec<usize>) -> bool {
        stmts.iter().all(|stmt| match stmt {
            MirStmt::Assign { expr, .. } | MirStmt::Expr(expr) | MirStmt::Assert { cond: expr, .. }
            | MirStmt::Return { val: Some(expr), .. } => self.expr_scan(expr, fn_idx, callees),
            MirStmt::PlaceSet { place, val, .. } => {
                self.place_scan(place, fn_idx, callees) && self.expr_scan(val, fn_idx, callees)
            }
            MirStmt::SliceSet { slice, idx, val, .. } => {
                self.expr_scan(slice, fn_idx, callees)
                    && self.expr_scan(idx, fn_idx, callees)
                    && self.expr_scan(val, fn_idx, callees)
            }
            MirStmt::If { cond, then_body, else_body } => {
                self.expr_scan(cond, fn_idx, callees)
                    && self.block_scan(then_body, fn_idx, callees)
                    && self.block_scan(else_body, fn_idx, callees)
            }
            MirStmt::While { cond, step, body } => {
                self.expr_scan(cond, fn_idx, callees)
                    && self.block_scan(step, fn_idx, callees)
                    && self.block_scan(body, fn_idx, callees)
            }
            MirStmt::Match { scrutinee, arms } => {
                self.expr_scan(scrutinee, fn_idx, callees)
                    && arms.iter().all(|a| self.block_scan(&a.body, fn_idx, callees))
            }
            MirStmt::ArenaScope { body } => self.block_scan(body, fn_idx, callees),
            MirStmt::Return { val: None, .. } | MirStmt::Break { .. } | MirStmt::Continue { .. } => true,
            MirStmt::TaskScope { body } => self.target == Target::Native && self.block_scan(body, fn_idx, callees),
            MirStmt::LockScope { mutex, body, .. } => {
                self.target == Target::Native
                    && self.expr_scan(mutex, fn_idx, callees)
                    && self.block_scan(body, fn_idx, callees)
            }
            MirStmt::Spawn { func, args } => {
                self.target == Target::Native
                    && match fn_idx.get(func.as_str()) {
                        Some(&id) => {
                            callees.push(id);
                            args.iter().all(|a| self.expr_scan(a, fn_idx, callees))
                        }
                        None => false,
                    }
            }
        })
    }

    pub fn explain(&self, mir: &'a MirProgram, f: &'a MirFunc) -> String {
        let mut seen = HashSet::new();
        self.explain_fn(mir, f, &mut seen)
            .unwrap_or_else(|| format!("`{}` uses an operation unavailable on this target", f.name))
    }

    fn explain_type(&self, mir: &'a MirProgram, fn_name: &str, ty: &Type) -> String {
        let name = ty.display();
        if let Type::Struct(sname) = ty
            && let Some(sd) = mir.structs.iter().find(|s| s.name == *sname)
            && let Some((fname, fty)) = sd.fields.iter().find(|(_, t)| !self.supports(t) && self.finite(t))
        {
            let ftype = fty.display();
            return format!(
                "`{fn_name}` uses unsupported type `{name}` (field `{fname}` has unsupported type `{ftype}`)."
            );
        }
        if let Type::Enum(ename) = ty
            && let Some(ed) = mir.enums.iter().find(|e| e.name == *ename)
            && let Some((vname, fty)) = ed.variants.iter().find_map(|(v, fs)| {
                fs.iter().find(|t| !self.supports(t) && self.finite(t)).map(|t| (v, t))
            })
        {
            let ftype = fty.display();
            return format!(
                "`{fn_name}` uses unsupported type `{name}` (variant `{vname}` has unsupported payload type `{ftype}`)."
            );
        }
        let hint = if !self.finite(ty) {
            " Use a slice, Table/Idx, or Id for recursive links. Check that all fields are supported."
        } else {
            ""
        };
        format!("`{fn_name}` uses unsupported type `{name}`.{hint}")
    }

    fn explain_fn(&self, mir: &'a MirProgram, f: &'a MirFunc, seen: &mut HashSet<&'a str>) -> Option<String> {
        seen.insert(f.name.as_str());
        if let Some(cap) = f.needs.iter().find(|c| {
            c.as_str() != "io"
                && !(self.target == Target::Native
                    && matches!(c.as_str(), "clock" | "fs" | "net" | "env" | "rand" | "exec" | "proc" | "ffi" | "async" | "par"))
        }) {
            return Some(format!("`{}` requires unsupported capability `{cap}`", f.name));
        }
        if let Some(ty) = std::iter::once(&f.ret)
            .chain(f.params.iter().map(|p| &p.ty))
            .chain(f.locals.iter().map(|l| &l.ty))
            .find(|t| !self.supports(t))
        {
            return Some(self.explain_type(mir, &f.name, ty));
        }
        self.explain_block(mir, &f.name, &f.body, seen)
    }

    fn explain_expr(
        &self,
        mir: &'a MirProgram,
        fn_name: &str,
        e: &'a MirExpr,
        seen: &mut HashSet<&'a str>,
    ) -> Option<String> {
        if !self.supports(&e.ty) {
            let native_untyped = self.target == Target::Native
                && matches!(&e.kind, MirExprKind::Intrinsic { name, args } if ((name == "map_new" || name == "set_new" || name == "table_new") && args.is_empty()) || name == "chan");
            if !native_untyped {
                return Some(self.explain_type(mir, fn_name, &e.ty));
            }
        }
        match &e.kind {
            MirExprKind::ConstStr(_)
            | MirExprKind::ConstInt(_)
            | MirExprKind::ConstFloat(_)
            | MirExprKind::ConstBool(_)
            | MirExprKind::Zero
            | MirExprKind::Local(_) => None,
            MirExprKind::UnaryOp { expr, .. }
            | MirExprKind::Cast { expr, .. }
            | MirExprKind::FieldGet { base: expr, .. }
            | MirExprKind::SliceLen { slice: expr }
            | MirExprKind::PoolLen { pool: expr }
            | MirExprKind::PoolCap { pool: expr }
            | MirExprKind::IdIndex { id: expr }
            | MirExprKind::IdGen { id: expr }
            | MirExprKind::Try { expr, .. }
            | MirExprKind::DeepClone(expr) => self.explain_expr(mir, fn_name, expr, seen),
            MirExprKind::PoolNew { cap, elem_ty } => {
                if !self.supports(elem_ty) {
                    return Some(self.explain_type(mir, fn_name, elem_ty));
                }
                self.explain_expr(mir, fn_name, cap, seen)
            }
            MirExprKind::BinOp { lhs, rhs, .. }
            | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
            | MirExprKind::PoolInsert { pool: lhs, val: rhs }
            | MirExprKind::PoolGet { pool: lhs, id: rhs }
            | MirExprKind::PoolRemove { pool: lhs, id: rhs } => self
                .explain_expr(mir, fn_name, lhs, seen)
                .or_else(|| self.explain_expr(mir, fn_name, rhs, seen)),
            MirExprKind::SliceAlloc { len, init, elem_ty } => {
                if !self.supports(elem_ty) {
                    return Some(self.explain_type(mir, fn_name, elem_ty));
                }
                self.explain_expr(mir, fn_name, len, seen)
                    .or_else(|| self.explain_expr(mir, fn_name, init, seen))
            }
            MirExprKind::PoolSet { pool, id, val } => self
                .explain_expr(mir, fn_name, pool, seen)
                .or_else(|| self.explain_expr(mir, fn_name, id, seen))
                .or_else(|| self.explain_expr(mir, fn_name, val, seen)),
            MirExprKind::If { cond, then_expr, else_expr } => self
                .explain_expr(mir, fn_name, cond, seen)
                .or_else(|| self.explain_expr(mir, fn_name, then_expr, seen))
                .or_else(|| self.explain_expr(mir, fn_name, else_expr, seen)),
            MirExprKind::Construct { fields, .. }
            | MirExprKind::ConstructEnum { fields, .. }
            | MirExprKind::ListLit(fields)
            | MirExprKind::Interp(fields) => fields
                .iter()
                .find_map(|field| self.explain_expr(mir, fn_name, field, seen)),
            MirExprKind::MapLit(entries) => entries.iter().find_map(|(k, v)| {
                self.explain_expr(mir, fn_name, k, seen)
                    .or_else(|| self.explain_expr(mir, fn_name, v, seen))
            }),
            MirExprKind::ConstructWrapper { payload, .. } => payload
                .as_deref()
                .and_then(|p| self.explain_expr(mir, fn_name, p, seen)),
            MirExprKind::Call { func, args } => {
                if let Some(reason) = args.iter().find_map(|a| self.explain_expr(mir, fn_name, &a.expr, seen)) {
                    return Some(reason);
                }
                if !self.eligible.contains(func.as_str()) {
                    if let Some(g) = mir.funcs.iter().find(|g| g.name == *func)
                        && !seen.contains(g.name.as_str())
                        && let Some(reason) = self.explain_fn(mir, g, seen)
                    {
                        return Some(reason);
                    }
                    return Some(format!("`{fn_name}` uses unsupported call `{func}`"));
                }
                None
            }
            MirExprKind::Intrinsic { name, args } if name == "list_push" => {
                if !matches!(&args[0].ty, Type::List(t) if **t == args[1].ty) {
                    return Some(format!(
                        "`{fn_name}` uses unsupported call `list_push` with mismatched element type `{}`",
                        args[1].ty.display()
                    ));
                }
                args.iter().find_map(|a| self.explain_expr(mir, fn_name, a, seen))
            }
            MirExprKind::Intrinsic { name, args } if name == "list_extend" => {
                if !matches!((&args[0].ty, &args[1].ty), (Type::List(a), Type::List(b)) if a == b) {
                    return Some(format!(
                        "`{fn_name}` uses unsupported call `list_extend` with mismatched element types `{}` and `{}`",
                        args[0].ty.display(),
                        args[1].ty.display()
                    ));
                }
                args.iter().find_map(|a| self.explain_expr(mir, fn_name, a, seen))
            }
            MirExprKind::Intrinsic { name, args } if name == "parallel_map_with" && self.target == Target::Native => {
                if args.len() != 3 {
                    return Some(format!("`{fn_name}` uses unsupported call `parallel_map_with`"));
                }
                if let Some(reason) = args.iter().take(2).find_map(|a| self.explain_expr(mir, fn_name, a, seen)) {
                    return Some(reason);
                }
                match &args[2].kind {
                    MirExprKind::FnRef(callee) => {
                        if self.eligible.contains(callee.as_str()) {
                            None
                        } else if let Some(g) = mir.funcs.iter().find(|g| g.name == *callee)
                            && !seen.contains(g.name.as_str())
                            && let Some(reason) = self.explain_fn(mir, g, seen)
                        {
                            Some(reason)
                        } else {
                            Some(format!("`{fn_name}` uses unsupported call `{callee}`"))
                        }
                    }
                    MirExprKind::Lambda { pre, body, .. } => self
                        .explain_block(mir, fn_name, pre.as_slice(), seen)
                        .or_else(|| self.explain_expr(mir, fn_name, body, seen)),
                    _ => Some(format!("`{fn_name}` uses unsupported call `parallel_map_with`")),
                }
            }
            MirExprKind::Intrinsic { name, args } => {
                if !self.intrinsic(name) {
                    return Some(format!("`{fn_name}` uses unsupported call `{name}`"));
                }
                if name == "json_decode"
                    && let Some(reason) =
                        self.explain_json_decode_invs(mir, fn_name, &e.ty, &mut HashSet::new(), seen)
                {
                    return Some(reason);
                }
                args.iter().find_map(|a| self.explain_expr(mir, fn_name, a, seen))
            }
            MirExprKind::FnRef(name) => {
                Some(format!("`{fn_name}` uses unsupported expression `FnRef` (`{name}`)"))
            }
            MirExprKind::Lambda { .. } => {
                Some(format!("`{fn_name}` uses unsupported expression `Lambda`"))
            }
        }
    }

    fn explain_place(
        &self,
        mir: &'a MirProgram,
        fn_name: &str,
        place: &'a MirPlace,
        seen: &mut HashSet<&'a str>,
    ) -> Option<String> {
        match place {
            MirPlace::Local(_) => None,
            MirPlace::Field(base, ..) => self.explain_place(mir, fn_name, base, seen),
            MirPlace::Index(base, idx, elem_ty, _) => {
                if !self.supports(elem_ty) {
                    return Some(self.explain_type(mir, fn_name, elem_ty));
                }
                self.explain_place(mir, fn_name, base, seen)
                    .or_else(|| self.explain_expr(mir, fn_name, idx, seen))
            }
        }
    }

    fn explain_block(
        &self,
        mir: &'a MirProgram,
        fn_name: &str,
        stmts: &'a [MirStmt],
        seen: &mut HashSet<&'a str>,
    ) -> Option<String> {
        for stmt in stmts {
            let reason = match stmt {
                MirStmt::Assign { expr, .. }
                | MirStmt::Expr(expr)
                | MirStmt::Assert { cond: expr, .. }
                | MirStmt::Return { val: Some(expr), .. } => self.explain_expr(mir, fn_name, expr, seen),
                MirStmt::PlaceSet { place, val, .. } => self
                    .explain_place(mir, fn_name, place, seen)
                    .or_else(|| self.explain_expr(mir, fn_name, val, seen)),
                MirStmt::SliceSet { slice, idx, val, .. } => self
                    .explain_expr(mir, fn_name, slice, seen)
                    .or_else(|| self.explain_expr(mir, fn_name, idx, seen))
                    .or_else(|| self.explain_expr(mir, fn_name, val, seen)),
                MirStmt::If { cond, then_body, else_body } => self
                    .explain_expr(mir, fn_name, cond, seen)
                    .or_else(|| self.explain_block(mir, fn_name, then_body, seen))
                    .or_else(|| self.explain_block(mir, fn_name, else_body, seen)),
                MirStmt::While { cond, step, body } => self
                    .explain_expr(mir, fn_name, cond, seen)
                    .or_else(|| self.explain_block(mir, fn_name, step, seen))
                    .or_else(|| self.explain_block(mir, fn_name, body, seen)),
                MirStmt::Match { scrutinee, arms } => self
                    .explain_expr(mir, fn_name, scrutinee, seen)
                    .or_else(|| arms.iter().find_map(|a| self.explain_block(mir, fn_name, &a.body, seen))),
                MirStmt::ArenaScope { body } => self.explain_block(mir, fn_name, body, seen),
                MirStmt::Return { val: None, .. }
                | MirStmt::Break { .. }
                | MirStmt::Continue { .. } => None,
                MirStmt::TaskScope { body } => {
                    if self.target == Target::Native {
                        self.explain_block(mir, fn_name, body, seen)
                    } else {
                        Some(format!("`{fn_name}` uses unsupported expression `TaskScope`"))
                    }
                }
                MirStmt::LockScope { mutex, body, .. } => {
                    if self.target == Target::Native {
                        self.explain_expr(mir, fn_name, mutex, seen)
                            .or_else(|| self.explain_block(mir, fn_name, body, seen))
                    } else {
                        Some(format!("`{fn_name}` uses unsupported expression `Mutex` lock"))
                    }
                }
                MirStmt::Spawn { func, args } => {
                    if self.target != Target::Native {
                        Some(format!("`{fn_name}` uses unsupported expression `Spawn` (`{func}`)"))
                    } else if let Some(reason) = args.iter().find_map(|a| self.explain_expr(mir, fn_name, a, seen)) {
                        Some(reason)
                    } else if !self.eligible.contains(func.as_str()) {
                        if let Some(g) = mir.funcs.iter().find(|g| g.name == *func)
                            && !seen.contains(g.name.as_str())
                            && let Some(reason) = self.explain_fn(mir, g, seen)
                        {
                            return Some(reason);
                        }
                        Some(format!("`{fn_name}` uses unsupported expression `Spawn` (`{func}`)"))
                    } else {
                        None
                    }
                }
            };
            if reason.is_some() {
                return reason;
            }
        }
        None
    }

    fn finite(&self, ty: &Type) -> bool {
        match ty {
            Type::Struct(name) => self.structs.contains_key(name.as_str()),
            Type::Enum(name) => self.enums.contains_key(name.as_str()),
            Type::Option(inner) => self.finite(inner),
            Type::Result(ok, err) => self.finite(ok) && self.finite(err),
            _ => true,
        }
    }

    fn supports(&self, ty: &Type) -> bool {
        match ty {
            Type::Bool | Type::Void | Type::Str | Type::StrBuf => true,
            Type::File | Type::Context => self.target == Target::Native,
            Type::BytesView | Type::StrView | Type::Simd(_) | Type::Mask(_) => true,
            Type::Array(t, _) => self.target == Target::Native && self.supports(t),
            Type::Chan(inner) | Type::Mutex(inner) => self.target == Target::Native && self.supports(inner),
            Type::List(t) | Type::Option(t) | Type::Pool(t) | Type::Id(t) | Type::Table(t) | Type::Idx(t) => self.supports(t),
            Type::ArenaRef(inner) => self.supports(inner),
            Type::Map(k, v) => k.is_map_key() && **k != Type::Unknown && self.supports(k) && self.supports(v),
            Type::Set(k) => k.is_map_key() && **k != Type::Unknown && self.supports(k),
            Type::Result(ok, err) => self.supports(ok) && self.supports(err),
            Type::Struct(s) => self.structs.contains_key(s.as_str()),
            Type::Enum(s) => self.enums.contains_key(s.as_str()),
            _ => ty.is_int() || ty.is_float(),
        }
    }

    fn intrinsic(&self, name: &str) -> bool {
        if let Some(command) = crate::check::Command::lookup(name) {
            return self.target == Target::Native || command.capability() == "io";
        }
        match name {
            #[cfg(test)]
            "now_ms" | "advance_clock" | "captured_output" if self.target == Target::WasmTest => true,
            "array_repeat" | "array_len" | "bytes_view" | "str_view" | "view_len" | "view_slice" | "text_view_slice"
            | "view_starts_with" | "view_ends_with" | "view_find_byte" | "view_split_once" | "text_view_split_once"
            | "view_utf8" | "view_parse_i64" | "view_to_owned" | "text_view_to_owned" => true,
            "simd_splat" | "simd_load" | "simd_load_window" | "simd_store" | "simd_store_window"
            | "simd_extract" | "simd_add" | "simd_sub" | "simd_mul" | "simd_min" | "simd_max"
            | "simd_eq" | "simd_lt" | "simd_fma" | "simd_movemask" | "simd_any" | "simd_all" => true,
            "clock_us" | "now_ms" | "sleep_ms" | "env_get" | "signal_should_stop"
            | "fs_open_write" | "fs_open_read" | "fs_open_rw" | "fs_pread"
            | "fs_pwrite" | "fs_size" | "fs_read_bytes" | "fs_write_bytes" | "fs_write_i64_buf"
            | "fs_read_i64_buf" | "fs_sync" | "fs_close" | "fs_remove"
            | "fs_mkdir_all" | "fs_list_dir" | "fs_is_dir" | "fs_stat_size"
            | "fs_chmod" | "fs_create_private" | "fs_write_atomic"
            | "rand_bytes" | "rand_u64" | "exec_run" | "exec_run_ex" | "exec_run_ctx" | "exec_spawn" | "exec_kill" | "proc_exec_kill" | "exec_wait"
            | "tcp_listen" | "tcp_local_port" | "tcp_accept" | "tcp_connect" | "tcp_read" | "tcp_read_bytes"
            | "tcp_write" | "tcp_write_bytes" | "tcp_set_timeout" | "tcp_close"
            | "http_listen" | "http_local_port" | "http_shards" | "http_accept" | "http_accept_timeout" | "http_close"
            | "http_dispatch_request" | "http_next" | "http_listen_config" | "http_shutdown" | "http_stream_start_keep_alive"
            | "ctx_background" | "ctx_with_cancel" | "ctx_with_timeout" | "ctx_cancel" | "ctx_is_done" | "ctx_err"
            | "ctx_remaining_ms" | "sleep_ctx" | "chan_recv_ctx" | "chan_send_ctx"
            | "http_request_ctx" | "http_request_ctx_bytes" | "tcp_connect_ctx" | "tcp_read_ctx" | "http_req_context"
            | "http_req_method" | "http_req_path" | "http_req_query" | "http_req_body" | "http_req_body_bytes" | "http_req_header" | "http_req_headers"
            | "http_respond_text" | "http_respond_bytes" | "http_respond_full" | "http_req_upgrade"
            | "http_stream_start" | "http_stream_write" | "http_stream_write_bytes" | "http_stream_end" | "http_stream_finish"
            | "http_get" | "http_post" | "http_request" | "http_request_timeout"
            | "http_client_open" | "http_client_open_bytes" | "http_client_read" | "http_client_close"
            | "map_reserve" | "map_capacity"
            | "chan" | "mutex_new" | "send" | "recv" | "recv_timeout" | "runtime_stats"
            | "sched_workers" | "parallel_map_with" | "http_serve_start" => self.target == Target::Native,
            "min" | "max" | "clamp" | "sqrt" | "sin" | "cos" | "abs" | "fma" | "consume" | "black_box" | "host_log" | "print"
            | "wrapping_add" | "wrapping_sub" | "wrapping_mul"
            | "is_some" | "is_none" | "is_ok" | "is_err"
            | "list_slice" | "list_pop" | "list_copy"
            | "to_le_bytes" | "f32_to_bits" | "f64_to_bits" | "f32_from_bits" | "f64_from_bits"
            | "str_concat" | "str_compare" | "str_starts_with" | "str_slice" | "str_find" | "str_trim"
            | "str_to_lower" | "str_to_upper" | "str_replace" | "str_repeat"
            | "str_byte_at" | "str_find_byte" | "str_to_bytes" | "bytes_to_str"
            | "parse_i64" | "str_parse_f64" | "int_to_str" | "to_str" | "fmt_f64"
            | "strbuf_new" | "strbuf_push" | "strbuf_push_i64" | "strbuf_push_byte" | "strbuf_to_str"
            | "map_new" | "map_set" | "map_get" | "map_add" | "map_contains" | "map_remove" | "map_keys" | "map_values" | "map_copy"
            | "set_new" | "set_insert" | "set_contains" | "set_remove" | "set_items" | "set_copy"
            | "table_new" | "table_add" | "table_copy" | "idx_raw" | "view_check"
            | "arena_object" | "arena_list"
            | "json_valid" | "json_get_str" | "json_get_i64" | "json_get_bool"
            | "json_get_raw" | "json_array_items" | "json_escape"
            | "json_parse_str" | "json_encode" | "json_decode"
            | "sha256_bytes" | "sha512_bytes" | "sha256_hex" | "sha512_hex" | "argon2id_hash" | "argon2id_hash_ex" | "argon2id_verify" | "hmac_sha256" | "hmac_sha256_hex" | "const_time_eq"
            | "ed25519_public_key" | "ed25519_sign" | "ed25519_verify"
            | "hex_encode" | "hex_decode" | "base64_encode" | "base64_decode"
            | "base64url_encode" | "base64url_decode" | "url_encode" | "url_decode" => true,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chain_program(n: usize) -> MirProgram {
        let mut structs = Vec::with_capacity(n);
        for i in 0..n {
            let fields = if i == 0 {
                vec![("x".to_string(), Type::I64)]
            } else {
                vec![("prev".to_string(), Type::Struct(format!("S{}", i - 1)))]
            };
            structs.push(MirStruct {
                name: format!("S{}", i),
                linear: false,
                value: false,
                fields,
                field_json: Vec::new(),
                json_inv_fn: None,
            });
        }
        let mut funcs = Vec::with_capacity(n);
        for i in 0..n {
            let body = if i == 0 {
                vec![MirStmt::Return {
                    val: Some(MirExpr {
                        kind: MirExprKind::ConstInt(1),
                        ty: Type::I64,
                        line: 1,
                    }),
                    unwind_arenas: 0,
                    unwind_locks: Vec::new(),
                    unwind_scopes: 0,
                }]
            } else {
                vec![MirStmt::Return {
                    val: Some(MirExpr {
                        kind: MirExprKind::Call {
                            func: format!("f{}", i - 1),
                            args: Vec::new(),
                        },
                        ty: Type::I64,
                        line: 1,
                    }),
                    unwind_arenas: 0,
                    unwind_locks: Vec::new(),
                    unwind_scopes: 0,
                }]
            };
            funcs.push(MirFunc {
                source_file: None,
                line: 1,
                name: format!("f{}", i),
                is_priv: false,
                extern_c: None,
                params: Vec::new(),
                ret: Type::I64,
                locals: Vec::new(),
                growing_elements: Vec::new(),
                body,
                needs: Vec::new(),
            });
        }
        MirProgram {
            uses_systems: false,
            structs,
            enums: Vec::new(),
            funcs,
            tests: Vec::new(),
            fuzzes: Vec::new(),
        }
    }

    #[test]
    fn codegen_select_scales_linearly_on_deep_chain() {
        let p50 = chain_program(50);
        let (c50, s50) = Codegen::select_counted(&p50, Target::Native);
        assert_eq!(c50.structs.len(), 50);
        assert_eq!(c50.eligible.len(), 50);

        let p500 = chain_program(500);
        let (c500, s500) = Codegen::select_counted(&p500, Target::Native);
        assert_eq!(c500.structs.len(), 500);
        assert_eq!(c500.eligible.len(), 500);
        assert!(s500 <= s50 * 15, "expected O(V+E) scaling, got s50={} s500={}", s50, s500);
    }
}
