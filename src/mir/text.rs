use super::*;
use crate::check::{TextOp, internal};

fn local(id: usize, ty: Type, line: usize) -> MirExpr {
    MirExpr { kind: MirExprKind::Local(id), ty, line }
}

fn arg(expr: MirExpr) -> MirCallArg {
    MirCallArg { expr, mut_place: None }
}

impl LowerCtx<'_> {
    pub(super) fn text_method(&mut self, op: TextOp, base: &Expr, args: &[CallArg], ty: Type, line: usize) -> MirExpr {
        let mut inputs = vec![self.lower_expr(base)];
        inputs.extend(args.iter().map(|a| self.lower_expr(&a.expr)));
        if let TextOp::Intrinsic(name) = op {
            return MirExpr { kind: MirExprKind::Intrinsic { name: name.into(), args: inputs }, ty, line };
        }
        let func = internal(op.helper().expect("text helper"));
        let args = inputs.into_iter().map(arg).collect();
        let ty = if matches!(op, TextOp::FirstPart) { Type::Str } else { ty };
        MirExpr { kind: MirExprKind::Call { func, args }, ty, line }
    }

    pub(super) fn text_loop(&mut self, out: &mut Vec<MirStmt>, iter: &Expr, var: &str, body: &[Stmt]) -> bool {
        let Some(&op @ (TextOp::NextLine | TextOp::NextPart)) = self.type_info.text_ops.get(&iter.id) else {
            return false;
        };
        let (base, inputs): (&Expr, &[CallArg]) = match &iter.kind {
            ExprKind::MethodCall(base, _, inputs) => (base.as_ref(), inputs.as_slice()),
            ExprKind::Pipe(base, rhs) => match &rhs.kind {
                ExprKind::Call(_, _, inputs) => (base.as_ref(), inputs.as_slice()),
                ExprKind::Var(_) => (base.as_ref(), &[]),
                _ => return false,
            },
            _ => return false,
        };
        let line = iter.line;
        let mut args = Vec::new();
        let mut owned_inputs = Vec::new();
        for input in std::iter::once(base).chain(inputs.iter().map(|a| &a.expr)) {
            let dst = self.alloc_temp(Type::Str);
            let me = self.lower_expr(input);
            self.flush_pre(out);
            out.push(MirStmt::Assign { dst, is_decl: true, expr: me });
            args.push(arg(local(dst, Type::Str, line)));
            owned_inputs.push(dst);
        }
        let pos = self.alloc_temp(Type::I64);
        let zero = MirExpr { kind: MirExprKind::ConstInt(0), ty: Type::I64, line };
        out.push(MirStmt::Assign { dst: pos, is_decl: true, expr: zero.clone() });
        let (cmp, end) = if matches!(op, TextOp::NextLine) {
            let slice = Box::new(args[0].expr.clone());
            (BinOp::Lt, MirExpr { kind: MirExprKind::SliceLen { slice }, ty: Type::I64, line })
        } else {
            (BinOp::Ge, zero)
        };
        let cond = MirExpr {
            kind: MirExprKind::BinOp {
                op: cmp, check: Check::Runtime, lhs: Box::new(local(pos, Type::I64, line)), rhs: Box::new(end),
            },
            ty: Type::Bool,
            line,
        };
        args.push(MirCallArg { expr: local(pos, Type::I64, line), mut_place: Some(MirPlace::Local(pos)) });
        let func = internal(op.helper().expect("text iterator"));
        let expr = MirExpr { kind: MirExprKind::Call { func, args }, ty: Type::Str, line };
        let dst = self.alloc_local(var.into(), Type::Str, false, false);
        let mut block = vec![MirStmt::Assign { dst, is_decl: true, expr }];
        self.loop_depths.push((self.arena_depth, self.scope_depth, self.lock_stack.len()));
        self.loop_defer_depths.push(self.defer_stack.len());
        block.extend(self.lower_stmts(body));
        self.loop_defer_depths.pop();
        self.loop_depths.pop();
        out.push(MirStmt::While { cond, body: block, step: vec![] });
        for dst in owned_inputs {
            let expr = MirExpr { kind: MirExprKind::Zero, ty: Type::Str, line };
            out.push(MirStmt::Assign { dst, is_decl: false, expr });
        }
        true
    }
}
