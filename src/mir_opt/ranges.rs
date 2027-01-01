use super::*;

#[derive(Clone, Copy)]
struct Range {
    lo: i128,
    hi: i128,
}

impl Range {
    fn full(ty: &Type) -> Option<Self> {
        let (lo, hi) = ty.int_bounds()?;
        Some(Self { lo, hi })
    }

    fn binary(self, op: BinOp, rhs: Self) -> Option<Self> {
        let (lo, hi) = match op {
            BinOp::Add => (self.lo.checked_add(rhs.lo)?, self.hi.checked_add(rhs.hi)?),
            BinOp::Sub => (self.lo.checked_sub(rhs.hi)?, self.hi.checked_sub(rhs.lo)?),
            BinOp::BitAnd if rhs.lo == rhs.hi && rhs.lo >= 0 => (0, rhs.lo),
            BinOp::BitAnd if self.lo == self.hi && self.lo >= 0 => (0, self.lo),
            BinOp::Mul => {
                let products = [
                    self.lo.checked_mul(rhs.lo)?,
                    self.lo.checked_mul(rhs.hi)?,
                    self.hi.checked_mul(rhs.lo)?,
                    self.hi.checked_mul(rhs.hi)?,
                ];
                (*products.iter().min()?, *products.iter().max()?)
            }
            _ => return None,
        };
        Some(Self { lo, hi })
    }
}

#[derive(Clone, Default)]
struct Facts {
    ranges: HashMap<usize, Range>,
    nonzero: HashSet<usize>,
    present: HashSet<usize>,
    lengths: HashMap<usize, usize>,
    below_length: HashSet<(usize, usize)>,
}

impl Facts {
    fn remove(&mut self, id: &usize) {
        self.ranges.remove(id);
        self.nonzero.remove(id);
        self.present.remove(id);
        self.lengths.retain(|len, slice| len != id && slice != id);
        self.below_length.retain(|(idx, slice)| idx != id && slice != id);
    }
}

fn writes(stmts: &[MirStmt]) -> HashSet<usize> {
    let mut changed = HashSet::new();
    let mut declared = HashMap::new();
    collect_mutated_stmts(stmts, &mut changed, &mut declared);
    changed.extend(declared.into_keys());
    changed
}

fn forget(facts: &mut Facts, changed: HashSet<usize>) {
    for id in changed {
        facts.remove(&id);
    }
}

fn scalar(e: &MirExpr, facts: &Facts) -> Option<Range> {
    let full = Range::full(&e.ty)?;
    match e.kind {
        MirExprKind::ConstInt(n) if (full.lo..=full.hi).contains(&n) => Some(Range { lo: n, hi: n }),
        MirExprKind::Local(id) => Some(facts.ranges.get(&id).copied().unwrap_or(full)),
        MirExprKind::SliceLen { ref slice } if matches!(slice.ty, Type::List(_)) => {
            if let MirExprKind::Local(id) = slice.kind {
                if let Some(r) = facts.ranges.get(&id) {
                    return Some(*r);
                }
            }
            Some(Range { lo: 0, hi: full.hi })
        }
        _ => None,
    }
}

fn access(slice: &MirExpr, idx: &mut MirExpr, check: &mut Check, facts: &Facts) {
    let Some(index) = infer(idx, facts) else { return };
    if !idx.ty.is_int() || index.lo < 0 {
        return;
    }
    if let Type::Array(_, count) = slice.ty {
        if index.hi < count as i128 {
            *check = Check::Proven;
        }
        return;
    }
    let MirExprKind::Local(id) = slice.kind else { return };
    if !matches!(slice.ty, Type::List(_)) {
        return;
    }
    if facts.ranges.get(&id).is_some_and(|len| index.hi < len.lo)
        || matches!(idx.kind, MirExprKind::Local(i) if facts.below_length.contains(&(i, id)))
    {
        *check = Check::Proven;
    }
}

fn infer(e: &mut MirExpr, facts: &Facts) -> Option<Range> {
    match &mut e.kind {
        MirExprKind::Local(id) if matches!(e.ty, Type::List(_)) => facts.ranges.get(id).copied(),
        MirExprKind::SliceAlloc { len, .. } => infer(len, facts).filter(|r| r.lo >= 0 && r.hi <= u32::MAX as i128),
        MirExprKind::SliceLen { slice } if matches!(slice.ty, Type::List(_)) => infer(slice, facts),
        MirExprKind::SliceGet { slice, idx, check } => {
            access(slice, idx, check, facts);
            Range::full(&e.ty)
        }
        MirExprKind::BinOp { op, lhs, rhs, check } => {
            let a = infer(lhs, facts);
            let b = infer(rhs, facts);
            let width = Range::full(&e.ty)?;
            if lhs.ty != e.ty || rhs.ty != e.ty {
                return None;
            }
            if matches!(op, BinOp::Div | BinOp::Mod) {
                let nonzero = b.is_some_and(|r| r.lo > 0 || r.hi < 0)
                    || matches!(rhs.kind, MirExprKind::Local(id) if facts.nonzero.contains(&id));
                if nonzero {
                    let overflow = e.ty.is_signed_int()
                        && !a.is_some_and(|r| r.lo > width.lo)
                        && !b.is_some_and(|r| r.lo >= 0 || r.hi < -1);
                    *check = if overflow { Check::NonZero } else { Check::Proven };
                }
                let a = a.unwrap_or(width);
                let b = b?;
                if *op == BinOp::Mod && e.ty == Type::I64
                    && let MirExprKind::ConstInt(divisor) = rhs.kind
                    && divisor > 1 && ((divisor as u128) + 1).is_power_of_two()
                    && a.hi >= divisor && a.hi < divisor * (divisor + 1)
                {
                    *check = Check::FoldedRemainder;
                }
                return match op {
                    BinOp::Mod if b.lo > 0 => Some(Range {
                        lo: a.lo.min(0).max(1 - b.hi),
                        hi: a.hi.max(0).min(b.hi - 1),
                    }),
                    BinOp::Div if a.lo >= 0 && b.lo > 0 => Some(Range { lo: a.lo / b.hi, hi: a.hi / b.lo }),
                    _ => None,
                };
            }
            let result = a?.binary(*op, b?)?;
            if result.lo >= width.lo && result.hi <= width.hi {
                *check = Check::Proven;
                Some(result)
            } else {
                None
            }
        }
        MirExprKind::Cast { expr, to } if expr.ty.is_int() => {
            let r = infer(expr, facts)?;
            let width = Range::full(to)?;
            (r.lo >= width.lo && r.hi <= width.hi).then_some(r)
        }
        MirExprKind::Try { expr, check, .. } => {
            infer(expr, facts);
            if matches!(expr.kind, MirExprKind::Local(id) if facts.present.contains(&id)) {
                *check = Check::Proven;
            }
            None
        }
        MirExprKind::Call { args, .. } => {
            for arg in args {
                infer(&mut arg.expr, facts);
            }
            None
        }
        MirExprKind::If { cond, then_expr, else_expr } => {
            infer(cond, facts);
            infer(then_expr, facts);
            infer(else_expr, facts);
            None
        }
        MirExprKind::ConstructWrapper { payload: Some(expr), .. }
        | MirExprKind::UnaryOp { expr, .. }
        | MirExprKind::FieldGet { base: expr, .. } => {
            infer(expr, facts);
            None
        }
        MirExprKind::ListLit(args) => {
            let len = args.len() as i128;
            for arg in args {
                infer(arg, facts);
            }
            (len <= u32::MAX as i128).then_some(Range { lo: len, hi: len })
        }
        MirExprKind::Intrinsic { name, args } if name == "array_len" => {
            infer(&mut args[0], facts);
            let Type::Array(_, count) = args[0].ty else { return None };
            Some(Range { lo: count as i128, hi: count as i128 })
        }
        MirExprKind::Intrinsic { args, .. }
        | MirExprKind::Construct { fields: args, .. }
        | MirExprKind::ConstructEnum { fields: args, .. }
        | MirExprKind::Interp(args) => {
            for arg in args {
                infer(arg, facts);
            }
            None
        }
        _ => scalar(e, facts),
    }
}

fn trap_free_range(e: &MirExpr, facts: &Facts) -> Option<Range> {
    let full = Range::full(&e.ty)?;
    match &e.kind {
        MirExprKind::ConstInt(n) if (full.lo..=full.hi).contains(n) => Some(Range { lo: *n, hi: *n }),
        MirExprKind::Local(id) => Some(facts.ranges.get(id).copied().unwrap_or(full)),
        MirExprKind::SliceLen { slice } if matches!(slice.ty, Type::List(_)) => {
            let MirExprKind::Local(id) = slice.kind else { return None };
            if let Some(r) = facts.ranges.get(&id) {
                return Some(*r);
            }
            Some(Range { lo: 0, hi: full.hi })
        }
        MirExprKind::BinOp { op, lhs, rhs, check: Check::Proven | Check::FoldedRemainder }
            if lhs.ty == e.ty && rhs.ty == e.ty =>
        {
            let a = trap_free_range(lhs, facts)?;
            let b = trap_free_range(rhs, facts)?;
            match op {
                BinOp::Add | BinOp::Sub | BinOp::Mul => {
                    let r = a.binary(*op, b)?;
                    (r.lo >= full.lo && r.hi <= full.hi).then_some(r)
                }
                BinOp::Div if a.lo >= 0 && b.lo > 0 => Some(Range { lo: a.lo / b.hi, hi: a.hi / b.lo }),
                BinOp::Mod if a.lo >= 0 && b.lo > 0 => Some(Range { lo: 0, hi: a.hi.min(b.hi - 1) }),
                _ => None,
            }
        }
        MirExprKind::Cast { expr, to } if expr.ty.is_int() => {
            let r = trap_free_range(expr, facts)?;
            let width = Range::full(to)?;
            (r.lo >= width.lo && r.hi <= width.hi).then_some(r)
        }
        _ => None,
    }
}

fn expression(e: &mut MirExpr, facts: &mut Facts) -> Option<Range> {
    let mut changed = HashSet::new();
    collect_mutated_expr(e, &mut changed);
    forget(facts, changed);
    infer(e, facts)
}

fn induction(
    cond: &MirExpr,
    body: &[MirStmt],
    step: &[MirStmt],
    entry: &Facts,
    invariant: &Facts,
) -> Option<(usize, Range)> {
    let MirExprKind::BinOp { op: BinOp::Lt, lhs, rhs, .. } = &cond.kind else { return None };
    let MirExprKind::Local(id) = lhs.kind else { return None };
    let preceding = before_increment(body, step, id)?;
    if lhs.ty != rhs.ty || writes(preceding).contains(&id) {
        return None;
    }
    let lo = entry.ranges.get(&id)?.lo;
    let hi = scalar(rhs, invariant)?.hi - 1;
    (lo <= hi).then_some((id, Range { lo, hi }))
}

fn pure_integer_expr(expr: &MirExpr) -> bool {
    if !expr.ty.is_int() && expr.ty != Type::Bool {
        return false;
    }
    match &expr.kind {
        MirExprKind::Local(_) | MirExprKind::ConstInt(_) | MirExprKind::ConstBool(_) => true,
        MirExprKind::BinOp { lhs, rhs, .. } => pure_integer_expr(lhs) && pure_integer_expr(rhs),
        MirExprKind::UnaryOp { expr, .. } | MirExprKind::Cast { expr, .. } => pure_integer_expr(expr),
        _ => false,
    }
}

fn checked_arithmetic(expr: &MirExpr) -> usize {
    match &expr.kind {
        MirExprKind::BinOp { op, lhs, rhs, check } => {
            usize::from(matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod)
                && !matches!(check, Check::Proven | Check::FoldedRemainder)) + checked_arithmetic(lhs) + checked_arithmetic(rhs)
        }
        MirExprKind::UnaryOp { expr, .. } | MirExprKind::Cast { expr, .. } => checked_arithmetic(expr),
        _ => 0,
    }
}

struct Analysis<'a> {
    locals: &'a [MirLocal],
    growing: &'a [Type],
    stable_params: bool,
    preserves_bindings: &'a HashSet<String>,
}

impl Analysis<'_> {
    fn local(&self, expr: &MirExpr) -> Option<usize> {
        let MirExprKind::Local(id) = expr.kind else { return None };
        let local = &self.locals[id];
        (!local.is_mut_param && local.ty == expr.ty).then_some(id)
    }

    fn length_of(&self, expr: &MirExpr, facts: &Facts) -> Option<usize> {
        match &expr.kind {
            MirExprKind::Local(id) => facts.lengths.get(id).copied(),
            MirExprKind::SliceLen { slice } => {
                let Type::List(elem) = &slice.ty else { return None };
                let MirExprKind::Local(id) = slice.kind else { return None };
                let local = &self.locals[id];
                (local.ty == slice.ty && (!local.is_mut_param || self.stable_params)
                    && !self.growing.contains(elem)).then_some(id)
            }
            _ => None,
        }
    }

    fn restrict(&self, expr: &MirExpr, lo: i128, hi: i128, facts: &mut Facts) {
        if let Some(id) = self.local(expr).or_else(|| self.length_of(expr, facts)) {
            if let Some(current) = scalar(expr, facts) {
                let intersection = Range { lo: current.lo.max(lo), hi: current.hi.min(hi) };
                if intersection.lo <= intersection.hi {
                    facts.ranges.insert(id, intersection);
                }
            }
        } else if let MirExprKind::BinOp { op: BinOp::Add, lhs, rhs, .. } = &expr.kind {
            if lhs.ty != expr.ty || rhs.ty != expr.ty {
                return;
            }
            if let (Some(a), Some(b)) = (scalar(lhs, facts), scalar(rhs, facts)) {
                self.restrict(lhs, lo - b.hi, hi - b.lo, facts);
                self.restrict(rhs, lo - a.hi, hi - a.lo, facts);
            }
        }
    }

    fn refine(&self, cond: &MirExpr, truth: bool, facts: &mut Facts) {
        if let MirExprKind::UnaryOp { op: UnOp::Not, expr } = &cond.kind {
            self.refine(expr, !truth, facts);
            return;
        }
        if let MirExprKind::Intrinsic { name, args } = &cond.kind {
            if let [arg] = args.as_slice() {
                if matches!((name.as_str(), truth),
                    ("is_some" | "is_ok", true) | ("is_none" | "is_err", false))
                {
                    if let Some(id) = self.local(arg) {
                        facts.present.insert(id);
                    }
                }
            }
            return;
        }
        let MirExprKind::BinOp { op, lhs, rhs, .. } = &cond.kind else { return };
        if matches!((op, truth), (BinOp::And, true) | (BinOp::Or, false)) {
            self.refine(lhs, truth, facts);
            self.refine(rhs, truth, facts);
            return;
        }
        let Some(full) = Range::full(&lhs.ty) else { return };
        if lhs.ty != rhs.ty {
            return;
        }
        let op = match (op, truth) {
            (op, true) => *op,
            (BinOp::Eq, false) => BinOp::Ne,
            (BinOp::Ne, false) => BinOp::Eq,
            (BinOp::Lt, false) => BinOp::Ge,
            (BinOp::Le, false) => BinOp::Gt,
            (BinOp::Gt, false) => BinOp::Le,
            (BinOp::Ge, false) => BinOp::Lt,
            _ => return,
        };
        if matches!(op, BinOp::Lt | BinOp::Gt) {
            let (idx, limit) = if op == BinOp::Lt { (lhs, rhs) } else { (rhs, lhs) };
            if let (Some(i), Some(slice)) = (self.local(idx), self.length_of(limit, facts)) {
                facts.below_length.insert((i, slice));
            }
        }
        let a = scalar(lhs, facts).unwrap_or(full);
        let b = scalar(rhs, facts).unwrap_or(full);
        match op {
            BinOp::Lt | BinOp::Le => {
                let step = i128::from(op == BinOp::Lt);
                self.restrict(lhs, full.lo, b.hi - step, facts);
                self.restrict(rhs, a.lo + step, full.hi, facts);
            }
            BinOp::Gt | BinOp::Ge => {
                let step = i128::from(op == BinOp::Gt);
                self.restrict(lhs, b.lo + step, full.hi, facts);
                self.restrict(rhs, full.lo, a.hi - step, facts);
            }
            BinOp::Eq => {
                self.restrict(lhs, b.lo, b.hi, facts);
                self.restrict(rhs, a.lo, a.hi, facts);
            }
            BinOp::Ne => {
                for (expr, other) in [(lhs, b), (rhs, a)] {
                    if other.lo == 0 && other.hi == 0 {
                        if let Some(id) = self.local(expr) {
                            facts.nonzero.insert(id);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn eval_truth(&self, e: &MirExpr, facts: &Facts) -> Option<bool> {
        match &e.kind {
            MirExprKind::ConstBool(b) => Some(*b),
            MirExprKind::UnaryOp { op: UnOp::Not, expr } => self.eval_truth(expr, facts).map(|b| !b),
            MirExprKind::Intrinsic { name, args } if args.len() == 1 => {
                let id = self.local(&args[0])?;
                if facts.present.contains(&id) {
                    match name.as_str() {
                        "is_some" | "is_ok" => Some(true),
                        "is_none" | "is_err" => Some(false),
                        _ => None,
                    }
                } else {
                    None
                }
            }
            MirExprKind::BinOp { op: BinOp::And, lhs, rhs, .. } => match self.eval_truth(lhs, facts) {
                Some(false) => Some(false),
                Some(true) => {
                    let mut next = facts.clone();
                    self.refine(lhs, true, &mut next);
                    self.eval_truth(rhs, &next)
                }
                None => None,
            },
            MirExprKind::BinOp { op: BinOp::Or, lhs, rhs, .. } => match self.eval_truth(lhs, facts) {
                Some(true) => Some(true),
                Some(false) => {
                    let mut next = facts.clone();
                    self.refine(lhs, false, &mut next);
                    self.eval_truth(rhs, &next)
                }
                None => None,
            },
            MirExprKind::BinOp { op, lhs, rhs, .. } if lhs.ty == rhs.ty && lhs.ty.is_int() => {
                if matches!(op, BinOp::Lt | BinOp::Gt) {
                    let (idx, limit) = if *op == BinOp::Lt { (lhs, rhs) } else { (rhs, lhs) };
                    if let (Some(i), Some(slice)) = (self.local(idx), self.length_of(limit, facts)) {
                        if facts.below_length.contains(&(i, slice)) {
                            return Some(true);
                        }
                    }
                }
                let a = trap_free_range(lhs, facts)?;
                let b = trap_free_range(rhs, facts)?;
                match op {
                    BinOp::Lt => (a.hi < b.lo).then_some(true).or_else(|| (a.lo >= b.hi).then_some(false)),
                    BinOp::Le => (a.hi <= b.lo).then_some(true).or_else(|| (a.lo > b.hi).then_some(false)),
                    BinOp::Gt => (a.lo > b.hi).then_some(true).or_else(|| (a.hi <= b.lo).then_some(false)),
                    BinOp::Ge => (a.lo >= b.hi).then_some(true).or_else(|| (a.hi < b.lo).then_some(false)),
                    BinOp::Eq => {
                        if a.lo == a.hi && b.lo == b.hi && a.lo == b.lo {
                            Some(true)
                        } else if a.hi < b.lo || b.hi < a.lo {
                            Some(false)
                        } else {
                            None
                        }
                    }
                    BinOp::Ne => {
                        if a.hi < b.lo || b.hi < a.lo {
                            Some(true)
                        } else if a.lo == a.hi && b.lo == b.hi && a.lo == b.lo {
                            Some(false)
                        } else if (b.lo == 0
                            && b.hi == 0
                            && self.local(lhs).is_some_and(|id| facts.nonzero.contains(&id)))
                            || (a.lo == 0
                                && a.hi == 0
                                && self.local(rhs).is_some_and(|id| facts.nonzero.contains(&id)))
                        {
                            Some(true)
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn simplify_cond(&self, e: &mut MirExpr, facts: &Facts) {
        if let Some(b) = self.eval_truth(e, facts) {
            e.kind = MirExprKind::ConstBool(b);
            return;
        }
        let MirExprKind::BinOp { op, lhs, rhs, .. } = &mut e.kind else { return };
        match *op {
            BinOp::And => {
                self.simplify_cond(lhs, facts);
                if matches!(lhs.kind, MirExprKind::ConstBool(true)) {
                    let mut next = (**rhs).clone();
                    self.simplify_cond(&mut next, facts);
                    *e = next;
                    return;
                }
                if !may_mutate_local(lhs) {
                    let mut next = facts.clone();
                    self.refine(lhs, true, &mut next);
                    self.simplify_cond(rhs, &next);
                    if matches!(rhs.kind, MirExprKind::ConstBool(true)) {
                        *e = (**lhs).clone();
                    }
                }
            }
            BinOp::Or => {
                self.simplify_cond(lhs, facts);
                if matches!(lhs.kind, MirExprKind::ConstBool(false)) {
                    let mut next = (**rhs).clone();
                    self.simplify_cond(&mut next, facts);
                    *e = next;
                    return;
                }
                if !may_mutate_local(lhs) {
                    let mut next = facts.clone();
                    self.refine(lhs, false, &mut next);
                    self.simplify_cond(rhs, &next);
                    if matches!(rhs.kind, MirExprKind::ConstBool(false)) {
                        *e = (**lhs).clone();
                    }
                }
            }
            _ => {}
        }
    }

    fn peel_bounded_recurrence(
        &self,
        cond: &MirExpr,
        body: &[MirStmt],
        step: &[MirStmt],
        inner: &Facts,
    ) -> Option<MirStmt> {
        if !pure_integer_expr(cond) || !body.iter().chain(step).all(|stmt| {
            matches!(stmt, MirStmt::Assign { dst, expr, .. }
                if !self.locals[*dst].is_mut_param && pure_integer_expr(expr))
        }) {
            return None;
        }
        let mut bounded = inner.clone();
        let mut has_recurrence = false;
        for (i, stmt) in body.iter().enumerate() {
            let MirStmt::Assign { dst, is_decl: false, expr } = stmt else { continue };
            if self.locals[*dst].ty != expr.ty
                || !matches!(expr.kind, MirExprKind::BinOp { op: BinOp::Mod, .. })
                || body[..i].iter().chain(&body[i + 1..]).chain(step).any(|stmt| {
                    matches!(stmt, MirStmt::Assign { dst: other, .. } if other == dst)
                })
            {
                continue;
            }
            let mut candidate = expr.clone();
            let Some(range) = infer(&mut candidate, &Facts::default()) else { continue };
            bounded.ranges.insert(*dst, range);
            has_recurrence = true;
        }
        if !has_recurrence {
            return None;
        }
        let check_count = |stmts: &[MirStmt]| stmts.iter().map(|stmt| match stmt {
            MirStmt::Assign { expr, .. } => checked_arithmetic(expr),
            _ => 0,
        }).sum::<usize>();
        let mut rest = body.to_vec();
        self.block(&mut rest, &mut bounded);
        if check_count(&rest) >= check_count(body) {
            return None;
        }
        let mut first: Vec<_> = body.iter().chain(step).cloned().collect();
        first.push(MirStmt::While { cond: cond.clone(), step: step.to_vec(), body: rest });
        Some(MirStmt::If { cond: cond.clone(), then_body: first, else_body: Vec::new() })
    }

    fn block(&self, body: &mut Vec<MirStmt>, facts: &mut Facts) {
        let mut out = Vec::with_capacity(body.len());
        for mut stmt in std::mem::take(body) {
            let mut drop_stmt = false;
            match &mut stmt {
                MirStmt::Assign { dst, expr, .. } => {
                    let value = expression(expr, facts);
                    facts.remove(dst);
                    let local = &self.locals[*dst];
                    let can_grow = matches!(&local.ty, Type::List(t) if self.growing.contains(t));
                    if !can_grow && !local.is_mut_param && local.ty == expr.ty {
                        if let Some(r) = value {
                            facts.ranges.insert(*dst, r);
                        }
                        if local.ty == Type::I64 {
                            if let Some(slice) = self.length_of(expr, facts) {
                                facts.lengths.insert(*dst, slice);
                            }
                        }
                        if matches!(expr.kind, MirExprKind::ConstructWrapper { kind: WrapperKind::Some | WrapperKind::Ok, .. }) {
                            facts.present.insert(*dst);
                        }
                    }
                }
                MirStmt::SliceSet { slice, idx, val, check } => {
                    let mut changed = HashSet::new();
                    for e in [&*slice, &*idx, &*val] {
                        collect_mutated_expr(e, &mut changed);
                    }
                    if changed.is_empty() {
                        access(slice, idx, check, facts);
                    }
                    forget(facts, changed);
                    infer(val, facts);
                }
                MirStmt::While { cond, step, body } => {
                    let entry = facts.clone();
                    forget(facts, writes(body));
                    forget(facts, writes(step));
                    expression(cond, facts);
                    let mut inner = facts.clone();
                    if !may_mutate_local(cond) {
                        if let Some((id, range)) = induction(cond, body, step, &entry, facts) {
                            inner.ranges.insert(id, range);
                            self.block(step, &mut inner.clone());
                        }
                        self.refine(cond, true, &mut inner);
                    }
                    let mut ordinary = inner.clone();
                    self.block(body, &mut ordinary);
                    if let Some(peeled) = self.peel_bounded_recurrence(cond, body, step, &inner) {
                        stmt = peeled;
                    }
                }
                MirStmt::If { cond, then_body, else_body } => {
                    expression(cond, facts);
                    let mut taken = facts.clone();
                    let mut other = facts.clone();
                    if !may_mutate_local(cond) {
                        self.refine(cond, true, &mut taken);
                        self.refine(cond, false, &mut other);
                    }
                    self.block(then_body, &mut taken);
                    self.block(else_body, &mut other);
                    if ends_block(then_body) {
                        *facts = other;
                    } else if ends_block(else_body) {
                        *facts = taken;
                    } else {
                        forget(facts, writes(then_body));
                        forget(facts, writes(else_body));
                    }
                }
                MirStmt::Match { scrutinee, arms } => {
                    expression(scrutinee, facts);
                    for arm in arms {
                        let mut inner = facts.clone();
                        if matches!(arm.pattern, MirPattern::Some(_) | MirPattern::Ok(_)) {
                            if let Some(id) = self.local(scrutinee) {
                                inner.present.insert(id);
                            }
                        }
                        self.block(&mut arm.body, &mut inner);
                    }
                    forget(facts, writes(std::slice::from_ref(&stmt)));
                }
                MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } => self.block(body, facts),
                MirStmt::LockScope { mutex, binding, body, .. } => {
                    expression(mutex, facts);
                    facts.remove(binding);
                    self.block(body, facts);
                    facts.remove(binding);
                }
                MirStmt::Expr(MirExpr { kind: MirExprKind::Call { func, args }, .. })
                    if self.preserves_bindings.contains(func) && args.iter().all(|a| !may_mutate_local(&a.expr)) => {}
                MirStmt::Assert { cond, .. } => {
                    expression(cond, facts);
                    self.simplify_cond(cond, facts);
                    if matches!(cond.kind, MirExprKind::ConstBool(true)) {
                        drop_stmt = true;
                    } else if !may_mutate_local(cond) {
                        self.refine(cond, true, facts);
                    }
                }
                MirStmt::PlaceSet { place, val, .. } => {
                    fn visit_place(p: &mut MirPlace, facts: &mut Facts) {
                        match p {
                            MirPlace::Local(_) => {}
                            MirPlace::Field(b, ..) => visit_place(b, facts),
                            MirPlace::Index(b, idx, ..) => {
                                visit_place(b, facts);
                                expression(idx, facts);
                            }
                        }
                    }
                    visit_place(place, facts);
                    expression(val, facts);
                }
                MirStmt::Expr(e) | MirStmt::Return { val: Some(e), .. } => {
                    expression(e, facts);
                }
                MirStmt::Spawn { args, .. } => {
                    for arg in args {
                        expression(arg, facts);
                    }
                }
                MirStmt::Break { .. } | MirStmt::Continue { .. } | MirStmt::Return { val: None, .. } => {}
            }
            if !drop_stmt {
                out.push(stmt);
            }
        }
        *body = out;
    }
}

pub(super) fn prove(program: &mut MirProgram) {
    let growing = program.growing_elements();
    let preserves_bindings: HashSet<_> = program
        .funcs
        .iter()
        .filter_map(|f| {
            let changed = writes(&f.body);
            f.params.iter().all(|p| !p.is_mut || !changed.contains(&p.local)).then(|| f.name.clone())
        })
        .collect();
    for f in &mut program.funcs {
        let analysis = Analysis {
            locals: &f.locals,
            growing: &growing,
            stable_params: preserves_bindings.contains(&f.name),
            preserves_bindings: &preserves_bindings,
        };
        analysis.block(&mut f.body, &mut Facts::default());
    }
}
