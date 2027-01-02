use super::{CEmitCtx, CType, MirExpr, MirFunc, Type, emit_borrowed, sequence};
use crate::ast::{BinOp, SimdKind};
use crate::mir::{MirExprKind, MirPlace, MirStmt};
use std::collections::BTreeMap;

pub(super) fn mask_all_bits(width: u8) -> u64 {
    (1u64 << width) - 1
}

pub(super) fn storage(kind: SimdKind) -> CType {
    CType::Array(Box::new(CType::from_mir(&kind.lane())), kind.lanes())
}

pub(super) fn is_float_simd_arith(name: &str) -> bool {
    matches!(name, "simd_add" | "simd_sub" | "simd_mul" | "simd_fma")
}

fn is_congruent_float_simd_op(name: &str) -> bool {
    matches!(
        name,
        "simd_add" | "simd_sub" | "simd_mul" | "simd_fma" | "simd_min" | "simd_max" | "simd_eq" | "simd_lt"
    )
}

fn expr_uses_local_congruently(e: &MirExpr, target: usize, allow_direct: bool) -> bool {
    match &e.kind {
        MirExprKind::Local(id) => *id != target || allow_direct,
        MirExprKind::Intrinsic { name, args } => {
            let child_ok = is_congruent_float_simd_op(name);
            args.iter().all(|a| expr_uses_local_congruently(a, target, child_ok))
        }
        MirExprKind::BinOp { op, lhs, rhs, .. } => {
            let child_ok = matches!(op, BinOp::Eq | BinOp::Ne);
            expr_uses_local_congruently(lhs, target, child_ok)
                && expr_uses_local_congruently(rhs, target, child_ok)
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
        | MirExprKind::DeepClone(expr) => expr_uses_local_congruently(expr, target, false),
        MirExprKind::Try { .. } => false,
        MirExprKind::ConstructWrapper { payload: Some(expr), .. } => {
            expr_uses_local_congruently(expr, target, false)
        }
        MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
        | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
        | MirExprKind::PoolInsert { pool: lhs, val: rhs }
        | MirExprKind::PoolGet { pool: lhs, id: rhs }
        | MirExprKind::PoolRemove { pool: lhs, id: rhs } => {
            expr_uses_local_congruently(lhs, target, false)
                && expr_uses_local_congruently(rhs, target, false)
        }
        MirExprKind::PoolSet { pool, id, val } => {
            expr_uses_local_congruently(pool, target, false)
                && expr_uses_local_congruently(id, target, false)
                && expr_uses_local_congruently(val, target, false)
        }
        MirExprKind::If { cond, then_expr, else_expr } => {
            expr_uses_local_congruently(cond, target, false)
                && expr_uses_local_congruently(then_expr, target, allow_direct)
                && expr_uses_local_congruently(else_expr, target, allow_direct)
        }
        MirExprKind::Construct { fields, .. }
        | MirExprKind::ConstructEnum { fields, .. }
        | MirExprKind::ListLit(fields)
        | MirExprKind::Interp(fields) => {
            fields.iter().all(|x| expr_uses_local_congruently(x, target, false))
        }
        MirExprKind::Call { args, .. } => {
            args.iter().all(|a| expr_uses_local_congruently(&a.expr, target, false))
        }
        MirExprKind::MapLit(entries) => entries.iter().all(|(k, v)| {
            expr_uses_local_congruently(k, target, false)
                && expr_uses_local_congruently(v, target, false)
        }),
        _ => true,
    }
}

fn place_uses_local_any(place: &MirPlace, target: usize) -> bool {
    match place {
        MirPlace::Local(id) => *id == target,
        MirPlace::Field(base, ..) => place_uses_local_any(base, target),
        MirPlace::Index(base, idx, ..) => {
            place_uses_local_any(base, target) || !expr_uses_local_congruently(idx, target, false)
        }
    }
}

fn stmts_allow_defer(stmts: &[MirStmt], target: usize) -> bool {
    for s in stmts {
        let ok = match s {
            MirStmt::Assign { dst, is_decl, expr } => {
                if *dst == target {
                    !*is_decl
                        && matches!(&expr.kind, MirExprKind::Intrinsic { name, .. } if is_float_simd_arith(name))
                        && expr_uses_local_congruently(expr, target, true)
                } else {
                    expr_uses_local_congruently(expr, target, false)
                }
            }
            MirStmt::PlaceSet { place, val } => {
                !place_uses_local_any(place, target) && expr_uses_local_congruently(val, target, false)
            }
            MirStmt::SliceSet { slice, idx, val, .. } => {
                expr_uses_local_congruently(slice, target, false)
                    && expr_uses_local_congruently(idx, target, false)
                    && expr_uses_local_congruently(val, target, false)
            }
            MirStmt::Expr(expr) | MirStmt::Assert { cond: expr, .. } => {
                expr_uses_local_congruently(expr, target, false)
            }
            MirStmt::If { cond, then_body, else_body } => {
                expr_uses_local_congruently(cond, target, false)
                    && stmts_allow_defer(then_body, target)
                    && stmts_allow_defer(else_body, target)
            }
            MirStmt::While { cond, step, body } => {
                expr_uses_local_congruently(cond, target, false)
                    && stmts_allow_defer(step, target)
                    && stmts_allow_defer(body, target)
            }
            MirStmt::Match { scrutinee, arms } => {
                expr_uses_local_congruently(scrutinee, target, false)
                    && arms.iter().all(|a| stmts_allow_defer(&a.body, target))
            }
            MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } => stmts_allow_defer(body, target),
            MirStmt::LockScope { mutex, body, .. } => {
                expr_uses_local_congruently(mutex, target, false) && stmts_allow_defer(body, target)
            }
            MirStmt::Return { .. } | MirStmt::Spawn { .. } => false,
            MirStmt::Break { .. } | MirStmt::Continue { .. } => true,
        };
        if !ok {
            return false;
        }
    }
    true
}

fn collect_float_simd_targets(stmts: &[MirStmt], f: &MirFunc, out: &mut BTreeMap<usize, SimdKind>) {
    for s in stmts {
        match s {
            MirStmt::Assign { dst, is_decl: false, expr } => {
                if let Type::Simd(kind) = f.locals[*dst].ty
                    && kind.lane().is_float()
                    && matches!(&expr.kind, MirExprKind::Intrinsic { name, .. } if is_float_simd_arith(name))
                {
                    out.insert(*dst, kind);
                }
            }
            MirStmt::If { then_body, else_body, .. } => {
                collect_float_simd_targets(then_body, f, out);
                collect_float_simd_targets(else_body, f, out);
            }
            MirStmt::While { body, .. }
            | MirStmt::ArenaScope { body }
            | MirStmt::TaskScope { body }
            | MirStmt::LockScope { body, .. } => collect_float_simd_targets(body, f, out),
            MirStmt::Match { arms, .. } => {
                for a in arms {
                    collect_float_simd_targets(&a.body, f, out);
                }
            }
            _ => {}
        }
    }
}

pub(super) fn deferred_float_simd_locals(
    cond: &MirExpr,
    step: &[MirStmt],
    body: &[MirStmt],
    f: &MirFunc,
) -> Vec<(usize, SimdKind)> {
    let mut candidates = BTreeMap::new();
    collect_float_simd_targets(body, f, &mut candidates);
    candidates
        .into_iter()
        .filter(|&(id, _)| {
            expr_uses_local_congruently(cond, id, false)
                && stmts_allow_defer(step, id)
                && stmts_allow_defer(body, id)
        })
        .collect()
}

pub(super) fn emit(
    expr: &MirExpr,
    name: &str,
    args: &[MirExpr],
    func: &MirFunc,
    ctx: &CEmitCtx,
    next_id: &mut usize,
) -> (String, CType) {
    let ty = CType::from_mir(&expr.ty);
    ctx.uses_simd.set(true);
    let mut init = String::new();
    let mut values: Vec<_> = args
        .iter()
        .enumerate()
        .map(|(i, arg)| {
            let stage = args[i + 1..].iter().any(crate::mir_opt::may_mutate_local);
            emit_borrowed(arg, func, ctx, &mut init, next_id, stage).0
        })
        .collect();

    if let Type::Mask(width) = args[0].ty {
        let value = &values[0];
        let result = match name {
            "simd_movemask" => format!("((int64_t){value})"),
            "simd_any" => format!("({value} != 0)"),
            "simd_all" => format!("({value} == {})", mask_all_bits(width)),
            _ => unreachable!("unknown mask intrinsic {name}"),
        };
        return (sequence(init, result), ty);
    }

    let kind = match (&expr.ty, &args[0].ty) {
        (Type::Simd(kind), _) | (_, Type::Simd(kind)) => *kind,
        _ => unreachable!("missing SIMD shape for {name}"),
    };
    let vector = format!("mg_{}", kind.name());
    for (arg, value) in args.iter().zip(&mut values) {
        if matches!(arg.ty, Type::Simd(_)) {
            *value = format!("__builtin_bit_cast({vector}, {value})");
        }
    }

    let operation = name.strip_prefix("simd_").expect("SIMD intrinsic");
    let file = ctx.file_sym(func);
    let line = expr.line;
    let result = match operation {
        "load" | "load_window" | "store" | "store_window" => {
            let store = operation.starts_with("store");
            let base = usize::from(store);
            let owner = &values[base];
            let offset = values.last().expect("SIMD offset");
            let (data, len) = if matches!(args[base].ty, Type::BytesView) {
                (format!("{owner}.data"), format!("{owner}.len"))
            } else {
                let lane = CType::from_mir(&kind.lane());
                let span = ctx.view(&lane, owner);
                if ctx.growing.contains(&lane) {
                    (
                        format!("({owner}.shared ? ({span}).data : NULL)"),
                        format!("({owner}.shared ? ({span}).len : 0)"),
                    )
                } else {
                    (format!("{owner}.data"), format!("{owner}.len"))
                }
            };
            let (lo, hi) = if operation.ends_with("_window") {
                (values[base + 1].clone(), values[base + 2].clone())
            } else {
                ("0".into(), len.clone())
            };
            let access = format!("{data}, {len}, {lo}, {hi}, {offset}, {file}, INT64_C({line})");
            if store {
                let value = &values[0];
                format!("{vector}_store({value}, {access})")
            } else {
                format!("{vector}_load({access})")
            }
        }
        "extract" => format!("{vector}_extract({}, {}, {file}, INT64_C({line}))", values[0], values[1]),
        "fma" if ctx.raw_float_simd.get() && kind.lane().is_float() => {
            format!("{vector}_fma_raw({}, {}, {})", values[0], values[1], values[2])
        }
        "fma" => format!("{vector}_fma({}, {}, {})", values[0], values[1], values[2]),
        "add" | "sub" | "mul" if kind.lane().is_int() => {
            format!("{vector}_{operation}({}, {}, {file}, INT64_C({line}))", values[0], values[1])
        }
        "add" | "sub" | "mul" if ctx.raw_float_simd.get() && kind.lane().is_float() => {
            format!("{vector}_{operation}_raw({})", values.join(", "))
        }
        _ => format!("{vector}_{operation}({})", values.join(", ")),
    };
    let result = if kind == SimdKind::I64x4 {
        format!("MG_SIMD_WIDE_CALL({result})")
    } else {
        result
    };
    let result = if matches!(expr.ty, Type::Simd(_)) {
        format!("__builtin_bit_cast({}, {result})", ty.c_decl())
    } else {
        result
    };
    (sequence(init, result), ty)
}
