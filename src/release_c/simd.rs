use super::{CEmitCtx, CType, MirExpr, MirFunc, Type, emit_borrowed, sequence};
use crate::ast::SimdKind;

pub(super) fn storage(kind: SimdKind) -> CType {
    CType::Array(Box::new(CType::from_mir(&kind.lane())), kind.lanes())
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
    let mut init = String::new();
    let mut values: Vec<_> = args
        .iter()
        .map(|arg| emit_borrowed(arg, func, ctx, &mut init, next_id, true).0)
        .collect();

    if let Type::Mask(width) = args[0].ty {
        let value = &values[0];
        let result = match name {
            "simd_movemask" => format!("((int64_t){value})"),
            "simd_any" => format!("({value} != 0)"),
            "simd_all" => format!("({value} == {})", (1u32 << width) - 1),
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
        "add" | "sub" | "mul" if kind.lane().is_int() => {
            format!("{vector}_{operation}({}, {}, {file}, INT64_C({line}))", values[0], values[1])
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
