use super::*;

#[derive(Clone, Copy)]
pub(super) enum Use {
    Loop,
    First,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum TextOp {
    Intrinsic(&'static str),
    Function(&'static str),
    NextLine,
    NextPart,
    FirstPart,
}

impl TextOp {
    pub(crate) fn helper(self) -> Option<&'static str> {
        match self {
            Self::Intrinsic(_) => None,
            Self::NextLine => Some("next_line"),
            Self::NextPart => Some("next_part"),
            Self::FirstPart => Some("first_part"),
            Self::Function(name) => Some(name),
        }
    }
}

pub(crate) fn internal(name: &str) -> String {
    format!("__magic${name}")
}

fn install(info: &mut CheckInfo, mut f: FuncDef) {
    crate::mono::assign_func_expr_ids(&mut f, &mut info.mono.next_expr_id);
    info.mono.pending_funcs.push_back(f.name.clone());
    info.mono.concrete_func_order.push(f.name.clone());
    info.mono.concrete_funcs.insert(f.name.clone(), f);
}

fn template(name: &str) -> FuncDef {
    static LIBRARY: std::sync::OnceLock<Vec<FuncDef>> = std::sync::OnceLock::new();
    let functions = LIBRARY.get_or_init(|| {
        let tokens = crate::lexer::lex(include_str!("library.mg")).expect("invalid core source");
        crate::parser::Parser::new(tokens).parse_program().expect("invalid core library").funcs
    });
    let mut f = functions.iter().find(|f| f.name == name).expect("missing core function").clone();
    f.name = internal(name);
    f
}

fn require(info: &mut CheckInfo, name: &str) -> String {
    let target = internal(name);
    if !info.mono.concrete_funcs.contains_key(&target) {
        install(info, template(name));
    }
    target
}

pub(super) fn require_helper(info: &mut CheckInfo, name: &str) -> String {
    require(info, name)
}

pub(super) fn function(info: &mut CheckInfo, name: &str) -> Option<FuncDef> {
    let helper = match name {
        "str_contains" => "contains",
        "str_to_int" => "to_int",
        "str_join" => "join",
        _ => return None,
    };
    let target = require(info, helper);
    info.mono.concrete_funcs.get(&target).cloned()
}

pub(super) fn text_method(
    expr: &Expr,
    method: &str,
    args: &[CallArg],
    env: &mut HashMap<String, VarState>,
    ctx: &CheckCtx,
    diags: &mut Vec<Diagnostic>,
    info: &mut CheckInfo,
) -> Option<(Type, usize)> {
    use TextOp::*;
    use Type::{Bool, I64, Str};
    let usage = info.text_uses.get(&expr.id);
    let (op, params, result): (_, &[Type], _) = match method {
        "slice" => (Intrinsic("str_slice"), &[I64, I64], Str),
        "trim" => (Intrinsic("str_trim"), &[], Str),
        "to_lower" => (Intrinsic("str_to_lower"), &[], Str),
        "to_upper" => (Intrinsic("str_to_upper"), &[], Str),
        "replace" => (Intrinsic("str_replace"), &[Str, Str], Str),
        "repeat" => (Intrinsic("str_repeat"), &[I64], Str),
        "find" => (Intrinsic("str_find"), &[Str], I64),
        "find_byte" => (Intrinsic("str_find_byte"), &[I64, I64], I64),
        "byte_at" => (Intrinsic("str_byte_at"), &[I64], I64),
        "starts_with" => (Intrinsic("str_starts_with"), &[Str], Bool),
        "ends_with" => (Function("ends_with"), &[Str], Bool),
        "contains" => (Function("contains"), &[Str], Bool),
        "concat" => (Intrinsic("str_concat"), &[Str], Str),
        "to_int" => (Function("to_int"), &[], I64),
        "parse_i64" => (Function("decimal"), &[], Type::Option(Box::new(I64))),
        "parse_f64" => (Intrinsic("str_parse_f64"), &[], Type::Option(Box::new(Type::F64))),
        "as_bytes" => (Intrinsic("str_to_bytes"), &[], Type::List(Box::new(Type::U8))),
        "lines" => {
            let op = if matches!(usage, Some(Use::Loop)) { NextLine } else { Function("lines") };
            (op, &[], Type::List(Box::new(Str)))
        }
        "split" => {
            let op = match usage {
                Some(Use::Loop) => NextPart,
                Some(Use::First) => FirstPart,
                None => Function("split"),
            };
            (op, &[Str], Type::List(Box::new(Str)))
        }
        _ => return None,
    };
    if args.len() != params.len() {
        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`.{method}()` takes {} arguments", params.len()));
    }
    for (arg, param) in args.iter().zip(params) {
        let (t, _) = check_expr(&arg.expr, Some(param), env, ctx, diags, info);
        if !t.matches(param) {
            err(diags, "type_mismatch", arg.expr.line, ctx.func,
                format!("`.{method}()` expects {}, got {}", param.display(), t.display()));
        }
    }
    if let Some(name) = op.helper() {
        require(info, name);
    }
    info.info.text_ops.insert(expr.id, op);
    Some((result, 0))
}

pub(super) fn sort(
    expr: &Expr,
    base: &Expr,
    elem: &Type,
    method: &str,
    args: &[CallArg],
    env: &HashMap<String, VarState>,
    ctx: &CheckCtx,
    diags: &mut Vec<Diagnostic>,
    info: &mut CheckInfo,
) {
    use crate::lexer::TokKind;
    use crate::mono::{mangle_type, subst_func};
    let arg_count = usize::from(method == "sort_by");
    if args.len() != arg_count {
        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`.{method}()` takes {arg_count} arguments"));
        return;
    }
    if !is_mutable_place(base, env) {
        err(diags, "cannot_mutate_borrow", expr.line, ctx.func, format!("`.{method}()` needs a mutable list"));
        return;
    }
    let types = HashMap::from([("T".into(), elem.clone())]);
    let compare = if let Some(arg) = args.first() {
        let ExprKind::Var(name) = &arg.expr.kind else {
            err(diags, "type_mismatch", expr.line, ctx.func, "`.sort_by()` expects a comparison function name");
            return;
        };
        let Some(resolved) = info.resolve_func_name(name, ctx) else {
            if info.priv_func_names.contains(name) {
                err(diags, "private_function", expr.line, ctx.func, format!("cannot call private function `{name}` outside its defining module"));
            } else {
                err(diags, "unbound_name", expr.line, ctx.func, format!("unknown comparison function `{name}`"));
            }
            return;
        };
        let Some(f) = info.mono.concrete_funcs.get(&resolved) else {
            err(diags, "unbound_name", expr.line, ctx.func, format!("unknown comparison function `{name}`"));
            return;
        };
        check_visibility(name, f, expr.line, ctx, diags);
        if f.params.len() != 2 || f.ret != Type::Bool || !f.needs.is_empty()
            || f.params.iter().any(|p| p.is_move || p.is_mut || p.ty != *elem)
        {
            let ty = elem.display();
            err(diags, "type_mismatch", expr.line, ctx.func,
                format!("`{name}` must take ({ty}, {ty}) and return bool without capabilities or mutable parameters"));
            return;
        }
        resolved
    } else {
        let key = match elem {
            Type::Bool => "bool_less",
            Type::Str => "less",
            t if t.is_int() => "less",
            t if t.is_float() => "float_less",
            _ => {
                err(diags, "type_mismatch", expr.line, ctx.func,
                    format!("use `.sort_by(compare)` to order {} values", elem.display()));
                return;
            }
        };
        let name = internal(&format!("{key}${}", mangle_type(elem)));
        if !info.mono.concrete_funcs.contains_key(&name) {
            install(info, subst_func(&template(key), name.clone(), &types));
        }
        name
    };
    let name = internal(&format!("sort${compare}"));
    if !info.mono.concrete_funcs.contains_key(&name) {
        let mut tokens = crate::lexer::lex(include_str!("sort.mg")).expect("invalid sort source");
        for token in &mut tokens {
            if matches!(&token.kind, TokKind::Ident(id) if id == "less") {
                token.kind = TokKind::Ident(compare.clone());
            }
        }
        let program = crate::parser::Parser::new(tokens).parse_program().expect("invalid sort template");
        install(info, subst_func(&program.funcs[0], name.clone(), &types));
    }
    info.info.method_targets.insert(expr.id, MethodResolution { func_name: name, has_self: true });
}

pub(super) fn list_contains(
    expr: &Expr,
    elem: &Type,
    args: &[CallArg],
    env: &mut HashMap<String, VarState>,
    ctx: &CheckCtx,
    diags: &mut Vec<Diagnostic>,
    info: &mut CheckInfo,
) {
    use crate::mono::{mangle_type, subst_func};
    if args.len() != 1 {
        err(diags, "arity_mismatch", expr.line, ctx.func, "`.contains(val)` takes 1 argument");
        return;
    }
    let eh = if *elem == Type::Unknown { None } else { Some(elem) };
    let (vty, _) = check_expr(&args[0].expr, eh, env, ctx, diags, info);
    if !elem.matches(&vty) {
        err(
            diags,
            "type_mismatch",
            args[0].expr.line,
            ctx.func,
            format!("`.contains()` expects {}, got {}", elem.display(), vty.display()),
        );
        return;
    }
    let concrete = if *elem == Type::Unknown { &vty } else { elem };
    if *concrete == Type::Unknown {
        return;
    }
    let types = HashMap::from([("T".into(), concrete.clone())]);
    let name = internal(&format!("list_contains${}", mangle_type(concrete)));
    if !info.mono.concrete_funcs.contains_key(&name) {
        install(info, subst_func(&template("list_contains"), name.clone(), &types));
    }
    info.info.method_targets.insert(expr.id, MethodResolution { func_name: name, has_self: true });
}
