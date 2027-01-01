use super::*;

pub(super) struct Access {
    pub list: usize,
    pub index: usize,
    pub data: String,
    pub unchecked_adds: HashSet<*const MirExpr>,
}

impl Access {
    pub fn matches(&self, list: &MirExpr, index: &MirExpr) -> bool {
        matches!(list.kind, MirExprKind::Local(id) if id == self.list)
            && matches!(index.kind, MirExprKind::Local(id) if id == self.index)
    }
}

struct LoopBody<'a> {
    index: usize,
    limit: &'a MirExpr,
    stride: &'a MirExpr,
    list: Option<(usize, CType)>,
    writes: HashMap<usize, Option<&'a MirExpr>>,
}

fn scalar(ty: &Type) -> bool {
    ty.is_numeric() || *ty == Type::Bool
}

fn atom(expr: &MirExpr, f: &MirFunc) -> bool {
    expr.ty == Type::I64 && match expr.kind {
        MirExprKind::ConstInt(n) => i64::try_from(n).is_ok(),
        MirExprKind::Local(id) => !is_mut_param_local(f, id),
        _ => false,
    }
}

fn addition(expr: &MirExpr, dst: usize) -> Option<&MirExpr> {
    let MirExprKind::BinOp { op: BinOp::Add, lhs, rhs, .. } = &expr.kind else { return None };
    (expr.ty == Type::I64 && lhs.ty == Type::I64 && rhs.ty == Type::I64
        && matches!(lhs.kind, MirExprKind::Local(id) if id == dst)).then_some(rhs)
}

impl<'a> LoopBody<'a> {
    fn access(&mut self, list: &MirExpr, idx: &MirExpr, f: &MirFunc, ctx: &CEmitCtx) -> bool {
        let (MirExprKind::Local(id), Type::List(elem)) = (&list.kind, &list.ty) else { return false };
        if !scalar(elem) || !matches!(idx.kind, MirExprKind::Local(i) if i == self.index)
            || is_mut_param_local(f, *id)
        {
            return false;
        }
        let elem = CType::from_mir(elem);
        if !ctx.growing.contains(&elem) {
            return false;
        }
        self.list.get_or_insert_with(|| (*id, elem)).0 == *id
    }

    fn expr(&mut self, expr: &MirExpr, f: &MirFunc, ctx: &CEmitCtx) -> bool {
        if !scalar(&expr.ty) {
            return false;
        }
        match &expr.kind {
            MirExprKind::ConstInt(_) | MirExprKind::ConstFloat(_) | MirExprKind::ConstBool(_)
            | MirExprKind::Zero | MirExprKind::Local(_) => true,
            MirExprKind::BinOp { lhs, rhs, .. } => self.expr(lhs, f, ctx) && self.expr(rhs, f, ctx),
            MirExprKind::UnaryOp { expr, .. } | MirExprKind::Cast { expr, .. } => self.expr(expr, f, ctx),
            MirExprKind::SliceGet { slice, idx, .. } => self.access(slice, idx, f, ctx),
            _ => false,
        }
    }

    fn block(&mut self, stmts: &'a [MirStmt], f: &MirFunc, ctx: &CEmitCtx) -> bool {
        stmts.iter().all(|stmt| match stmt {
            MirStmt::Assign { dst, is_decl, expr } => {
                if *dst == self.index || !scalar(&f.locals[*dst].ty) || is_mut_param_local(f, *dst)
                    || [self.limit, self.stride].iter().any(|e| matches!(e.kind, MirExprKind::Local(id) if id == *dst))
                    || !self.expr(expr, f, ctx)
                {
                    return false;
                }
                let reduction = (!*is_decl && f.locals[*dst].ty == Type::I64).then_some(expr);
                self.writes.entry(*dst).and_modify(|first| *first = None).or_insert(reduction);
                true
            }
            MirStmt::SliceSet { slice, idx, val, .. } => self.access(slice, idx, f, ctx) && self.expr(val, f, ctx),
            MirStmt::If { cond, then_body, else_body } => {
                self.expr(cond, f, ctx) && self.block(then_body, f, ctx) && self.block(else_body, f, ctx)
            }
            MirStmt::Assert { cond, .. } => self.expr(cond, f, ctx),
            MirStmt::Break { .. } => true,
            _ => false,
        })
    }
}

pub(super) struct GuardedLoop<'a> {
    body: &'a [MirStmt],
    index: usize,
    limit: &'a MirExpr,
    stride: &'a MirExpr,
    list: usize,
    elem: CType,
    reductions: Vec<(usize, &'a MirExpr, i128)>,
}

impl<'a> GuardedLoop<'a> {
    pub fn analyze(cond: &'a MirExpr, step: &'a [MirStmt], body: &'a [MirStmt], f: &MirFunc, ctx: &CEmitCtx) -> Option<Self> {
        let MirExprKind::BinOp { op: BinOp::Lt, lhs, rhs: limit, .. } = &cond.kind else { return None };
        let MirExprKind::Local(index) = lhs.kind else { return None };
        if f.locals[index].ty != Type::I64 || !atom(lhs, f) || !atom(limit, f) {
            return None;
        }
        let (increment, body) = match step {
            [] => body.split_last()?,
            [increment] => (increment, body),
            _ => return None,
        };
        let MirStmt::Assign { dst, is_decl: false, expr } = increment else { return None };
        let stride = addition(expr, index)?;
        if *dst != index || !atom(stride, f)
            || matches!(stride.kind, MirExprKind::Local(id) if id == index)
            || matches!(limit.kind, MirExprKind::Local(id) if id == index)
        {
            return None;
        }
        let mut scan = LoopBody { index, limit, stride, list: None, writes: HashMap::new() };
        if !scan.block(body, f, ctx) {
            return None;
        }
        let (list, elem) = scan.list?;
        let mut reductions: Vec<_> = scan.writes.into_iter().filter_map(|(id, write)| {
            let expr = write?;
            let MirExprKind::ConstInt(delta) = addition(expr, id)?.kind else { return None };
            (delta > 0 && i64::try_from(delta).is_ok()).then_some((id, expr, delta))
        }).collect();
        reductions.sort_unstable_by_key(|&(id, _, _)| id);
        Some(Self { body, index, limit, stride, list, elem, reductions })
    }

    pub fn emit(
        self,
        f: &MirFunc,
        ctx: &CEmitCtx,
        borrowed_params: &HashSet<usize>,
        active_scope: Option<&str>,
        indent: usize,
        next_id: &mut usize,
        out: &mut String,
    ) {
        let tag = *next_id;
        *next_id += 1;
        let pad = " ".repeat(indent);
        let index = ctx.local_value(f, self.index);
        let list = ctx.local_value(f, self.list);
        let (limit, _) = emit_expr(self.limit, f, ctx, next_id);
        let (stride, _) = emit_expr(self.stride, f, ctx, next_id);
        let m = self.elem.mangle();
        let decl = self.elem.c_decl();
        let header = format!("mg_header_{tag}");
        let data = format!("mg_data_{tag}");
        let len = format!("mg_length_{tag}");
        let mut guard = format!(
            "{index} >= 0 && {index} < {limit} && {limit} <= {len} && {stride} > 0 && {stride} - 1 <= INT64_MAX - {limit}"
        );
        let mut unchecked_adds = HashSet::new();
        for (id, expr, delta) in self.reductions {
            let name = ctx.local_value(f, id);
            let _ = write!(guard, " && ((uint64_t)INT64_MAX - (uint64_t){name}) / UINT64_C({delta}) >= (uint64_t)({limit} - {index})");
            unchecked_adds.insert(expr as *const MirExpr);
        }
        let _ = writeln!(out, "{pad}{{");
        let _ = writeln!(out, "{pad}    mg_list_{m} *const {header} = ({list}).shared;");
        let _ = writeln!(out, "{pad}    const int64_t {len} = {header} ? {header}->len : 0;");
        let _ = writeln!(out, "{pad}    if ({guard}) {{");
        let _ = writeln!(out, "{pad}        {decl} *const {data} = {header}->data;");
        let _ = writeln!(out, "{pad}        for (; {index} < {limit}; {index} += {stride}) {{");
        *ctx.loop_access.borrow_mut() = Some(Access { list: self.list, index: self.index, data, unchecked_adds });
        emit_stmts(self.body, f, ctx, borrowed_params, active_scope, indent + 12, next_id, out);
        *ctx.loop_access.borrow_mut() = None;
        let _ = writeln!(out, "{pad}        }}");
        let _ = writeln!(out, "{pad}    }} else {{");
    }
}
