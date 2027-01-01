use std::collections::{HashMap, HashSet, VecDeque};

use crate::ast::Type;
use crate::check::Diagnostic;
use crate::mir::*;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Node {
    Value(usize),
    Contents(usize),
    ResultPayload(usize, bool),
    Arena(usize),
    View(usize),
    ExitAt(usize),
    Return,
    Publish,
}

use Node::*;

type Effects = HashMap<String, HashSet<(usize, Node)>>;

#[derive(Default)]
struct Flow<'a> {
    locals: &'a [MirLocal],
    bindings: Vec<Vec<Node>>,
    edges: HashMap<Node, Vec<Node>>,
    depth: usize,
    declarations: HashMap<usize, usize>,
    blocks: Vec<usize>,
    block: usize,
    local_blocks: HashMap<usize, usize>,
    roots: Vec<ViewRoot>,
    view_types: Option<&'a ViewTypes>,
    edge_lines: HashMap<(Node, Node), usize>,
    line: usize,
}

struct ViewRoot {
    block: usize,
    line: usize,
    owner: Option<usize>,
}

#[derive(Default)]
struct ViewTypes {
    structs: HashSet<String>,
    enums: HashSet<String>,
}

impl ViewTypes {
    fn contains(&self, ty: &Type) -> bool {
        match ty {
            Type::BytesView | Type::StrView => true,
            Type::Struct(name) => self.structs.contains(name),
            Type::Enum(name) => self.enums.contains(name),
            Type::List(t) | Type::Option(t) | Type::Pool(t) | Type::Table(t) | Type::Array(t, _)
            | Type::Chan(t) | Type::Mutex(t) => self.contains(t),
            Type::Result(a, b) | Type::Map(a, b) => self.contains(a) || self.contains(b),
            Type::Tuple(ts) => ts.iter().any(|t| self.contains(t)),
            _ => false,
        }
    }

    fn collect(prog: &MirProgram) -> Self {
        let mut types = Self::default();
        loop {
            let before = types.structs.len() + types.enums.len();
            for sd in &prog.structs {
                if sd.fields.iter().any(|(_, ty)| types.contains(ty)) {
                    types.structs.insert(sd.name.clone());
                }
            }
            for ed in &prog.enums {
                if ed.variants.iter().any(|(_, ts)| ts.iter().any(|ty| types.contains(ty))) {
                    types.enums.insert(ed.name.clone());
                }
            }
            if before == types.structs.len() + types.enums.len() {
                return types;
            }
        }
    }
}

fn expr_root(e: &MirExpr) -> Option<usize> {
    match &e.kind {
        MirExprKind::Local(id) => Some(*id),
        MirExprKind::FieldGet { base, .. } | MirExprKind::SliceGet { slice: base, .. } => expr_root(base),
        _ => None,
    }
}

fn root(place: &MirPlace) -> usize {
    match place {
        MirPlace::Local(id) => *id,
        MirPlace::Field(base, ..) | MirPlace::Index(base, ..) => root(base),
    }
}

fn place_indices<'a>(place: &'a MirPlace, out: &mut Vec<&'a MirExpr>) {
    match place {
        MirPlace::Local(_) => {}
        MirPlace::Field(base, ..) => place_indices(base, out),
        MirPlace::Index(base, idx, ..) => {
            place_indices(base, out);
            out.push(idx);
        }
    }
}

fn can_store_borrow(ty: &Type) -> bool {
    match ty {
        Type::List(elem) | Type::Pool(elem) | Type::Table(elem) | Type::Map(_, elem) => !elem.is_scalar(),
        Type::Struct(_) | Type::Enum(_) | Type::Option(_) | Type::Result(..) | Type::Unknown => true,
        _ => false,
    }
}

impl Flow<'_> {
    fn assign(&mut self, dest: Node, sources: &[Node]) {
        self.assign_with_aliases(dest, sources, true);
    }

    fn assign_with_aliases(&mut self, dest: Node, sources: &[Node], aliases: bool) {
        for &src in sources {
            if src != dest {
                self.edges.entry(src).or_default().push(dest);
                if self.view_types.is_some() {
                    self.edge_lines.entry((src, dest)).or_insert(self.line);
                }
            }
            if aliases && let (Value(d) | Contents(d), Value(s)) = (dest, src)
                && d != s && can_store_borrow(&self.locals[s].ty)
            {
                self.edges.entry(Contents(d)).or_default().push(Contents(s));
            }
        }
    }

    fn function_params(&mut self, params: &[MirParam]) {
        for param in params {
            if matches!(param.ty, Type::Result(..)) {
                for error in [false, true] {
                    self.assign(ResultPayload(param.local, error), &[Value(param.local)]);
                }
            }
        }
    }

    fn result_sources(&self, expr: &MirExpr, sources: &[Node], error: bool) -> Vec<Node> {
        match &expr.kind {
            MirExprKind::ConstructWrapper { kind: WrapperKind::Ok, .. } if error => Vec::new(),
            MirExprKind::ConstructWrapper { kind: WrapperKind::Err, .. } if !error => Vec::new(),
            MirExprKind::Local(id) if self.bindings.is_empty() && matches!(expr.ty, Type::Result(..)) => {
                vec![ResultPayload(*id, error)]
            }
            _ => sources.to_vec(),
        }
    }

    fn assign_result(&mut self, dest: usize, expr: &MirExpr, sources: &[Node]) {
        for error in [false, true] {
            let sources = self.result_sources(expr, sources, error);
            self.assign(ResultPayload(dest, error), &sources);
        }
    }

    fn sink(&mut self, dest: Node, sources: &[Node], line: usize) {
        self.assign(dest, sources);
        if self.view_types.is_some() {
            self.assign(ExitAt(line), sources);
        }
    }

    fn new_block(&mut self) -> usize {
        let parent = self.block;
        self.blocks.push(parent);
        self.block = self.blocks.len();
        parent
    }

    fn nested(&mut self, body: &[MirStmt], effects: &Effects) {
        let parent = self.new_block();
        self.block(body, effects);
        self.block = parent;
    }

    fn within(&self, mut block: usize, ancestor: usize) -> bool {
        while block != ancestor && block != 0 {
            block = self.blocks[block - 1];
        }
        block == ancestor
    }

    fn declare(&mut self, id: usize) {
        self.declarations.insert(id, self.depth);
        self.local_blocks.insert(id, self.block);
    }

    fn store(&mut self, objects: &[Node], sources: &[Node]) {
        for &object in objects {
            if let Value(id) = object {
                self.assign(Contents(id), sources);
            }
        }
    }

    fn reachable(&self, from: Node) -> HashSet<Node> {
        let mut visited = HashSet::new();
        let mut todo = vec![from];
        while let Some(next) = todo.pop() {
            if visited.insert(next) {
                if let Some(edges) = self.edges.get(&next) {
                    todo.extend(edges);
                }
                if let Contents(id) | ResultPayload(id, _) = next {
                    todo.push(Value(id));
                }
            }
        }
        visited
    }

    fn call(&mut self, func: &str, args: &[Vec<Node>], effects: &Effects) -> Vec<Node> {
        let mut ret = Vec::new();
        if let Some(summary) = effects.get(func) {
            for &(src, dest) in summary {
                let Some(values) = args.get(src) else { continue };
                match dest {
                    Return => ret.extend(values),
                    Publish => self.sink(Publish, values, self.line),
                    Value(i) => {
                        for &arg in &args[i] {
                            if let Value(_) = arg {
                                self.assign(arg, values);
                                if let Value(id) = arg && matches!(self.locals[id].ty, Type::Result(..)) {
                                    for error in [false, true] {
                                        self.assign(ResultPayload(id, error), values);
                                    }
                                }
                            }
                        }
                    }
                    Contents(i) => self.store(&args[i], values),
                    Arena(_) | View(_) | ExitAt(_) | ResultPayload(..) => {}
                }
            }
        }
        ret
    }

    fn local(&self, id: usize) -> Vec<Node> {
        self.bindings.get(id).cloned().unwrap_or_else(|| vec![Value(id)])
    }

    fn expr(&mut self, e: &MirExpr, effects: &Effects) -> Vec<Node> {
        let parent_line = std::mem::replace(&mut self.line, e.line.max(1));
        let refs = self.expr_inner(e, effects);
        self.line = parent_line;
        refs
    }

    fn expr_inner(&mut self, e: &MirExpr, effects: &Effects) -> Vec<Node> {
        use MirExprKind::*;
        let sources = match &e.kind {
            Local(id) => self.local(*id),
            SliceAlloc { len, init, .. } => {
                self.expr(len, effects);
                let mut refs = self.expr(init, effects);
                refs.push(Arena(self.depth));
                refs
            }
            Call { func, args } => {
                let inputs: Vec<_> = args.iter().map(|a| self.expr(&a.expr, effects)).collect();
                self.line = e.line.max(1);
                if !effects.contains_key(func) && self.view_types.is_some() {
                    for (arg, values) in args.iter().zip(&inputs) {
                        if self.view_types.is_some_and(|types| types.contains(&arg.expr.ty)) {
                            self.sink(Publish, values, e.line);
                        }
                    }
                }
                self.call(func, &inputs, effects)
            }
            Intrinsic { name, args } => {
                let mut inputs = Vec::with_capacity(args.len());
                for arg in args {
                    let refs = match &arg.kind {
                        FnRef(func) => self.call(func, &inputs, effects),
                        Lambda { captures, body, .. } => {
                            let mut bindings: Vec<_> = captures.iter().map(|(id, _)| self.local(*id)).collect();
                            bindings.extend_from_slice(&inputs);
                            let outer = std::mem::replace(&mut self.bindings, bindings);
                            let parent = self.new_block();
                            let mut refs = self.expr(body, effects);
                            self.block = parent;
                            self.bindings = outer;
                            if matches!(name.as_str(), "parallel_map" | "parallel_map_with" | "parallel_sum") {
                                refs.extend(captures.iter().flat_map(|(id, _)| self.local(*id)));
                            }
                            refs
                        }
                        _ => self.expr(arg, effects),
                    };
                    inputs.push(refs);
                }
                match (name.as_str(), inputs.as_slice()) {
                    ("map_set", [m, _, v]) | ("list_push", [m, v]) | ("table_add", [m, v]) => self.store(m, v),
                    ("list_extend", [m, other]) => {
                        if let Some(Type::List(elem)) = args.first().map(|a| &a.ty) {
                            if !elem.is_scalar() {
                                self.store(m, other);
                            }
                        }
                    }
                    ("list_copy", _) => {
                        if let Type::List(elem) = &e.ty {
                            if elem.is_scalar() {
                                return Vec::new();
                            }
                        }
                    }
                    ("map_copy", _) => {
                        if let Type::Map(_, val) = &e.ty {
                            if val.is_scalar() {
                                return Vec::new();
                            }
                        }
                    }
                    ("table_copy", _) => {
                        if let Type::Table(elem) = &e.ty {
                            if elem.is_scalar() {
                                return Vec::new();
                            }
                        }
                    }
                    ("set_copy", _) | ("set_items", _) | ("to_le_bytes", _) | ("idx_raw", _) | ("view_check", _) => return Vec::new(),
                    ("bytes_view" | "str_view", [owner]) => {
                        let id = self.roots.len();
                        self.roots.push(ViewRoot { block: self.block, owner: expr_root(&args[0]), line: e.line });
                        let mut refs = owner.clone();
                        refs.push(View(id));
                        return refs;
                    }
                    ("send" | "chan_send", [_, v]) | ("chan_send_ctx", [_, _, v]) | ("mutex_new", [v]) => self.sink(Publish, v, e.line),
                    ("parallel_map" | "parallel_map_with" | "parallel_sum", _) => {
                        for values in &inputs {
                            self.sink(Publish, values, e.line);
                        }
                    }
                    ("text_view_to_owned" | "view_to_owned", _) => {
                        return Vec::new();
                    }
                    ("arena_bytes", _) => {
                        return vec![Arena(self.depth)];
                    }
                    ("arena_object" | "arena_list", _) => {
                        let mut refs: Vec<Node> = inputs.iter().flatten().copied().collect();
                        refs.push(Arena(self.depth));
                        return refs;
                    }
                    _ => {}
                }
                inputs.into_iter().flatten().collect()
            }
            PoolInsert { pool, val } | PoolSet { pool, val, .. } => {
                let target = self.expr(pool, effects);
                if let PoolSet { id, .. } = &e.kind {
                    self.expr(id, effects);
                }
                let incoming = self.expr(val, effects);
                self.store(&target, &incoming);
                Vec::new()
            }
            If { cond, then_expr, else_expr } => {
                self.expr(cond, effects);
                let parent = self.new_block();
                let mut refs = self.expr(then_expr, effects);
                self.block = parent;
                self.new_block();
                refs.extend(self.expr(else_expr, effects));
                self.block = parent;
                refs
            }
            Try { expr, .. } => {
                let refs = self.expr(expr, effects);
                if let Type::Result(_, err) = &expr.ty {
                    let error = self.result_sources(expr, &refs, true);
                    if self.view_types.is_some_and(|types| types.contains(err)) {
                        self.sink(Return, &error, e.line);
                    } else if !err.is_scalar() {
                        self.assign(Return, &error);
                    }
                    self.result_sources(expr, &refs, false)
                } else {
                    refs
                }
            }
            FieldGet { base, .. } | ConstructWrapper { payload: Some(base), .. }
            | UnaryOp { expr: base, .. } | Cast { expr: base, .. } | SliceLen { slice: base }
            | PoolLen { pool: base } | PoolCap { pool: base } | PoolNew { cap: base, .. }
            | IdIndex { id: base } | IdGen { id: base } | DeepClone(base) => self.expr(base, effects),
            SliceGet { slice, idx, .. } | PoolGet { pool: slice, id: idx } | PoolRemove { pool: slice, id: idx }
            | BinOp { lhs: slice, rhs: idx, .. } => {
                let refs = self.expr(slice, effects);
                self.expr(idx, effects);
                refs
            }
            Construct { fields, .. } | ConstructEnum { fields, .. } | ListLit(fields) | Interp(fields) => {
                fields.iter().flat_map(|f| self.expr(f, effects)).collect()
            }
            MapLit(pairs) => {
                pairs.iter().flat_map(|(k, v)| {
                    self.expr(k, effects);
                    self.expr(v, effects)
                }).collect()
            }
            Lambda { captures, .. } => captures.iter().flat_map(|(id, _)| self.local(*id)).collect(),
            FnRef(_) | ConstInt(_) | ConstFloat(_) | ConstBool(_) | ConstStr(_) | Zero
            | ConstructWrapper { payload: None, .. } => Vec::new(),
        };
        if e.ty.is_scalar() { Vec::new() } else { sources }
    }

    fn block(&mut self, body: &[MirStmt], effects: &Effects) {
        for stmt in body {
            match stmt {
                MirStmt::Assign { dst, expr, is_decl } => {
                    if *is_decl {
                        self.declare(*dst);
                    }
                    let refs = self.expr(expr, effects);
                    self.line = expr.line.max(1);
                    let aliases = !matches!(&expr.kind, MirExprKind::Intrinsic { name, .. }
                        if matches!(name.as_str(), "list_copy" | "list_slice" | "map_copy" | "table_copy"));
                    self.assign_with_aliases(Value(*dst), &refs, aliases);
                    if matches!(self.locals[*dst].ty, Type::Result(..)) {
                        self.assign_result(*dst, expr, &refs);
                    }
                }
                MirStmt::PlaceSet { place, val, .. } => {
                    let mut idxs = Vec::new();
                    place_indices(place, &mut idxs);
                    for idx in idxs {
                        self.expr(idx, effects);
                    }
                    let refs = self.expr(val, effects);
                    self.line = val.line.max(1);
                    let id = root(place);
                    self.assign(Value(id), &refs);
                    if matches!(self.locals[id].ty, Type::Result(..)) {
                        self.assign_result(id, val, &refs);
                    }
                    self.store(&[Value(root(place))], &refs);
                }
                MirStmt::SliceSet { slice, idx, val, .. } => {
                    let target = self.expr(slice, effects);
                    self.expr(idx, effects);
                    let refs = self.expr(val, effects);
                    self.line = val.line.max(1);
                    self.store(&target, &refs);
                }
                MirStmt::Return { val: Some(e), .. } => {
                    let refs = self.expr(e, effects);
                    if self.view_types.is_some_and(|types| types.contains(&e.ty)) {
                        self.sink(Return, &refs, e.line);
                    } else {
                        self.assign(Return, &refs);
                    }
                }
                MirStmt::Expr(e) | MirStmt::Assert { cond: e, .. } => {
                    self.expr(e, effects);
                }
                MirStmt::Spawn { args, .. } => {
                    for arg in args {
                        let refs = self.expr(arg, effects);
                        self.sink(Publish, &refs, arg.line);
                    }
                }
                MirStmt::If { cond, then_body, else_body } | MirStmt::While { cond, step: else_body, body: then_body } => {
                    self.expr(cond, effects);
                    self.nested(then_body, effects);
                    self.nested(else_body, effects);
                }
                MirStmt::Match { scrutinee, arms } => {
                    let refs = self.expr(scrutinee, effects);
                    for arm in arms {
                        let parent = self.new_block();
                        let payload;
                        let arm_refs = match arm.pattern {
                            MirPattern::Ok(_) | MirPattern::Err(_) => {
                                payload = self.result_sources(scrutinee, &refs, matches!(arm.pattern, MirPattern::Err(_)));
                                payload.as_slice()
                            }
                            _ => &refs,
                        };
                        let binds: &[usize] = match &arm.pattern {
                            MirPattern::Ok(Some(id)) | MirPattern::Err(Some(id)) | MirPattern::Some(Some(id)) => std::slice::from_ref(id),
                            MirPattern::EnumVariant { binds, .. } => binds,
                            _ => &[],
                        };
                        for &id in binds {
                            self.declare(id);
                            if !self.locals[id].ty.is_scalar() {
                                self.assign(Value(id), arm_refs);
                                if matches!(self.locals[id].ty, Type::Result(..)) {
                                    for error in [false, true] {
                                        self.assign(ResultPayload(id, error), arm_refs);
                                    }
                                }
                            }
                        }
                        self.block(&arm.body, effects);
                        self.block = parent;
                    }
                }
                MirStmt::ArenaScope { body } => {
                    self.depth += 1;
                    self.nested(body, effects);
                    self.depth -= 1;
                }
                MirStmt::TaskScope { body } => self.nested(body, effects),
                MirStmt::LockScope { mutex, binding, body, .. } => {
                    self.expr(mutex, effects);
                    self.declarations.insert(*binding, 0);
                    self.nested(body, effects);
                }
                MirStmt::Break { .. } | MirStmt::Continue { .. } | MirStmt::Return { val: None, .. } => {}
            }
        }
    }

    fn escapes(&self) -> bool {
        self.edges.keys().any(|&node| {
            let Arena(depth) = node else { return false };
            self.reachable(node).iter().any(|&dest| match dest {
                Value(id) | Contents(id) => self.declarations.get(&id).copied().unwrap_or(0) < depth,
                Return | Publish => true,
                Arena(_) | View(_) | ExitAt(_) | ResultPayload(..) => false,
            })
        })
    }
    fn view_errors(&self, func: &str, params: &[MirParam], diags: &mut Vec<Diagnostic>) {
        let Some(types) = self.view_types else { return };
        let mut errors = std::collections::BTreeMap::new();
        for param in params {
            if types.contains(&param.ty) {
                for dest in self.reachable(Value(param.local)) {
                    if let ExitAt(line) = dest {
                        errors.insert(line, "a borrowed parameter escapes through a return or published storage");
                    }
                }
            }
        }
        for (id, origin) in self.roots.iter().enumerate() {
            let source = View(id);
            let reached = self.reachable(source);
            for &dest in &reached {
                match dest {
                    ExitAt(line) => {
                        errors.insert(line, "a view escapes through a return or published storage");
                    }
                    Value(local) | Contents(local) if types.contains(&self.locals[local].ty) => {
                        let external = self.locals[local].is_param || !self.local_blocks.contains_key(&local);
                        let block = self.local_blocks.get(&local).copied().unwrap_or(0);
                        let owner_block = origin.owner.and_then(|owner| self.local_blocks.get(&owner)).copied().unwrap_or(0);
                        if external || !self.within(block, origin.block) || !self.within(block, owner_block) {
                            let line = self.edge_lines.iter()
                                .filter(|((from, to), _)| *to == dest && reached.contains(from))
                                .map(|(_, line)| *line).min().unwrap_or(origin.line);
                            errors.insert(line, "a view is stored where it can outlive its lexical borrow");
                        }
                    }
                    Arena(_) | View(_) | Return | Publish | Value(_) | Contents(_) | ResultPayload(..) => {}
                }
            }
        }
        for (line, message) in errors {
            let code = "view_escape";
            diags.push(Diagnostic {
                code,
                line,
                func: crate::mono::source_name(func),
                message: message.into(),
                hint: crate::check::diagnostic_hint(code, message),
            });
        }
    }

}

fn summary(f: &MirFunc, effects: &Effects) -> HashSet<(usize, Node)> {
    let mut flow = Flow { locals: &f.locals, ..Flow::default() };
    flow.function_params(&f.params);
    flow.block(&f.body, effects);
    let mut summary = HashSet::new();
    for (src, arg) in f.params.iter().enumerate() {
        if arg.ty.is_scalar() {
            continue;
        }
        for dest in flow.reachable(Value(arg.local)) {
            let relevant = match dest {
                Return | Publish => true,
                Value(i) => f.locals[i].is_mut_param && i != arg.local,
                Contents(i) => f.locals[i].is_param,
                Arena(_) | View(_) | ExitAt(_) | ResultPayload(..) => false,
            };
            if relevant {
                summary.insert((src, dest));
            }
        }
    }
    summary
}

fn callee_place(place: &MirPlace, out: &mut HashSet<String>) {
    match place {
        MirPlace::Local(_) => {}
        MirPlace::Field(base, ..) => callee_place(base, out),
        MirPlace::Index(base, idx, ..) => {
            callee_place(base, out);
            callee_expr(idx, out);
        }
    }
}

fn callee_expr(e: &MirExpr, out: &mut HashSet<String>) {
    use MirExprKind::*;
    match &e.kind {
        Call { func, args } => {
            out.insert(func.clone());
            for arg in args {
                callee_expr(&arg.expr, out);
            }
        }
        Intrinsic { args, .. } => {
            for arg in args {
                callee_expr(arg, out);
            }
        }
        SliceAlloc { len, init, .. } => {
            callee_expr(len, out);
            callee_expr(init, out);
        }
        BinOp { lhs, rhs, .. } | SliceGet { slice: lhs, idx: rhs, .. } | PoolInsert { pool: lhs, val: rhs }
        | PoolGet { pool: lhs, id: rhs } | PoolRemove { pool: lhs, id: rhs } => {
            callee_expr(lhs, out);
            callee_expr(rhs, out);
        }
        PoolSet { pool, id, val } => {
            callee_expr(pool, out);
            callee_expr(id, out);
            callee_expr(val, out);
        }
        If { cond, then_expr, else_expr } => {
            callee_expr(cond, out);
            callee_expr(then_expr, out);
            callee_expr(else_expr, out);
        }
        Construct { fields, .. } | ConstructEnum { fields, .. } | ListLit(fields) | Interp(fields) => {
            for field in fields {
                callee_expr(field, out);
            }
        }
        MapLit(pairs) => {
            for (k, v) in pairs {
                callee_expr(k, out);
                callee_expr(v, out);
            }
        }
        ConstructWrapper { payload, .. } => {
            if let Some(payload) = payload {
                callee_expr(payload, out);
            }
        }
        FnRef(name) => {
            out.insert(name.clone());
        }
        Lambda { body, .. } => callee_expr(body, out),
        UnaryOp { expr, .. } | Cast { expr, .. } | FieldGet { base: expr, .. } | SliceLen { slice: expr }
        | PoolLen { pool: expr } | PoolCap { pool: expr } | PoolNew { cap: expr, .. } | IdIndex { id: expr }
        | IdGen { id: expr } | Try { expr, .. } | DeepClone(expr) => callee_expr(expr, out),
        ConstInt(_) | ConstFloat(_) | ConstBool(_) | ConstStr(_) | Zero | Local(_) => {}
    }
}

fn callees_block(body: &[MirStmt], out: &mut HashSet<String>) {
    for stmt in body {
        match stmt {
            MirStmt::Assign { expr, .. } | MirStmt::Expr(expr) | MirStmt::Assert { cond: expr, .. } => {
                callee_expr(expr, out);
            }
            MirStmt::PlaceSet { place, val, .. } => {
                callee_place(place, out);
                callee_expr(val, out);
            }
            MirStmt::SliceSet { slice, idx, val, .. } => {
                callee_expr(slice, out);
                callee_expr(idx, out);
                callee_expr(val, out);
            }
            MirStmt::If { cond, then_body, else_body } => {
                callee_expr(cond, out);
                callees_block(then_body, out);
                callees_block(else_body, out);
            }
            MirStmt::While { cond, step, body } => {
                callee_expr(cond, out);
                callees_block(step, out);
                callees_block(body, out);
            }
            MirStmt::Match { scrutinee, arms } => {
                callee_expr(scrutinee, out);
                for arm in arms {
                    callees_block(&arm.body, out);
                }
            }
            MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } => callees_block(body, out),
            MirStmt::LockScope { mutex, body, .. } => {
                callee_expr(mutex, out);
                callees_block(body, out);
            }
            MirStmt::Spawn { func, args } => {
                out.insert(func.clone());
                for arg in args {
                    callee_expr(arg, out);
                }
            }
            MirStmt::Return { val: Some(expr), .. } => callee_expr(expr, out),
            MirStmt::Return { val: None, .. } | MirStmt::Break { .. } | MirStmt::Continue { .. } => {}
        }
    }
}

fn propagate(prog: &MirProgram, visits: &mut u64) -> Effects {
    let mut effects = Effects::new();
    let mut index: HashMap<&str, usize> = HashMap::new();
    for (i, f) in prog.funcs.iter().enumerate() {
        index.entry(f.name.as_str()).or_insert(i);
    }
    let mut reverse: Vec<Vec<usize>> = vec![Vec::new(); prog.funcs.len()];
    for (i, f) in prog.funcs.iter().enumerate() {
        let mut names = HashSet::new();
        callees_block(&f.body, &mut names);
        for name in names {
            if let Some(&callee) = index.get(name.as_str()) {
                reverse[callee].push(i);
            }
        }
    }
    for callers in reverse.iter_mut() {
        callers.sort_unstable();
        callers.dedup();
    }
    let mut in_queue = vec![false; prog.funcs.len()];
    let mut queue: VecDeque<usize> = VecDeque::new();
    for i in (0..prog.funcs.len()).rev() {
        in_queue[i] = true;
        queue.push_back(i);
    }
    while let Some(i) = queue.pop_front() {
        in_queue[i] = false;
        *visits += 1;
        let f = &prog.funcs[i];
        let computed = summary(f, &effects);
        let entry = effects.entry(f.name.clone()).or_default();
        let mut changed = false;
        for edge in computed {
            changed |= entry.insert(edge);
        }
        if changed
            && let Some(&callee) = index.get(f.name.as_str())
        {
            for &caller in &reverse[callee] {
                if !in_queue[caller] {
                    in_queue[caller] = true;
                    queue.push_back(caller);
                }
            }
        }
    }
    effects
}

pub fn check(prog: &MirProgram) -> Vec<Diagnostic> {
    let mut visits = 0u64;
    let effects = propagate(prog, &mut visits);
    let mut diags = Vec::new();
    let view_types = ViewTypes::collect(prog);
    for f in &prog.funcs {
        let mut flow = Flow { locals: &f.locals, view_types: Some(&view_types), ..Flow::default() };
        flow.function_params(&f.params);
        flow.block(&f.body, &effects);
        flow.view_errors(&f.name, &f.params, &mut diags);
        if flow.escapes() {
            diags.push(escape(&f.name, f.line));
        }
    }
    for test in &prog.tests {
        let mut flow = Flow { locals: &test.locals, view_types: Some(&view_types), ..Flow::default() };
        flow.block(&test.body, &effects);
        flow.view_errors(&test.name, &[], &mut diags);
        if flow.escapes() {
            diags.push(escape(&test.name, test.line));
        }
    }
    for fz in &prog.fuzzes {
        let mut flow = Flow { locals: &fz.locals, view_types: Some(&view_types), ..Flow::default() };
        flow.block(&fz.body, &effects);
        flow.view_errors(&fz.name, &[], &mut diags);
        if flow.escapes() {
            diags.push(escape(&fz.name, fz.line));
        }
    }
    diags
}

fn escape(func: &str, line: usize) -> Diagnostic {
    let message = "arena data can outlive its scope through an alias, call or return".to_string();
    let hint = crate::check::diagnostic_hint("arena_escape", &message);
    Diagnostic {
        code: "arena_escape",
        line,
        func: func.into(),
        message,
        hint,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(id: usize, ty: Type, is_param: bool, is_mut_param: bool) -> MirLocal {
        MirLocal { id, name: format!("v{id}"), ty, is_param, is_mut_param }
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

    fn sparse_chain(n: usize) -> MirProgram {
        let mut funcs = Vec::with_capacity(n);
        for i in 0..n {
            let ty = Type::List(Box::new(Type::I64));
            let body = if i + 1 < n && i % 10 == 0 {
                let next = format!("f{}", i + 1);
                vec![MirStmt::Return {
                    val: Some(call_expr(&next, vec![local_expr(0, ty.clone())], ty.clone())),
                    unwind_arenas: 0,
                    unwind_scopes: 0,
                    unwind_locks: Vec::new(),
                }]
            } else {
                vec![MirStmt::Return {
                    val: Some(local_expr(0, ty.clone())),
                    unwind_arenas: 0,
                    unwind_scopes: 0,
                    unwind_locks: Vec::new(),
                }]
            };
            funcs.push(MirFunc {
                source_file: Some("scale.mg".to_string()),
                line: i + 1,
                name: format!("f{i}"),
                is_priv: false,
                extern_c: None,
                params: vec![MirParam { access: crate::ast::ParamAccess::Legacy, local: 0, name: "x".to_string(), is_mut: false, ty: ty.clone() }],
                ret: ty.clone(),
                locals: vec![local(0, ty, true, false)],
                growing_elements: Vec::new(),
                body,
                needs: Vec::new(),
            });
        }
        MirProgram { uses_systems: false, structs: Vec::new(), enums: Vec::new(), funcs, tests: Vec::new(), fuzzes: Vec::new() }
    }

    #[test]
    fn region_worklist_scales_linearly() {
        let small = sparse_chain(50);
        let large = sparse_chain(500);
        let mut small_visits = 0u64;
        let mut large_visits = 0u64;
        let small_effects = propagate(&small, &mut small_visits);
        let large_effects = propagate(&large, &mut large_visits);
        assert!(check(&small).is_empty());
        assert!(check(&large).is_empty());
        assert_eq!(small_effects.len(), 50);
        assert_eq!(large_effects.len(), 500);
        assert!(small_visits > 0 && large_visits > 0);
        assert!(
            large_visits <= small_visits * 15,
            "quadratic region worklist regression: visits(50)={small_visits}, visits(500)={large_visits}"
        );
    }
}
