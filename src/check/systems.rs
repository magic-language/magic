use super::*;
use std::collections::{BTreeMap, VecDeque};

#[derive(Default)]
pub(super) struct Systems {
    pub effects: HashMap<String, TraitDef>,
    implementations: HashMap<(String, String), Arc<[String]>>,
    finalizers: HashMap<String, (String, Arc<[String]>)>,
    pub(super) operations: HashMap<usize, (String, String)>,
    pub callbacks: HashMap<usize, Type>,
    pub source_labels: HashMap<String, String>,
    pub(super) cleanups: HashMap<usize, (String, Type)>,
    pub used: bool,
}

fn operation_symbol(effect: &str, operation: &str) -> String {
    format!("__mg_effect_{}_{effect}_{operation}", effect.len())
}

pub(super) fn prepare(prog: &mut Program, diags: &mut Vec<Diagnostic>) -> Systems {
    let mut systems = Systems::default();
    for effect in prog.traits.iter().filter(|t| t.is_effect) {
        let name = &effect.name;
        if systems.effects.insert(name.clone(), effect.clone()).is_some() {
            err(diags, "duplicate_effect", effect.line, name, format!("effect `{name}` is declared twice"));
        }
        if prog.traits.iter().any(|t| !t.is_effect && t.name == *name)
            || prog.structs.iter().any(|s| s.name == *name)
            || prog.enums.iter().any(|e| e.name == *name)
            || builtin_capability(name)
        {
            err(diags, "duplicate_effect", effect.line, name, format!("choose a distinct name for effect `{name}`"));
        }
        let mut operations = HashSet::new();
        for op in &effect.methods {
            if !operations.insert(&op.name) || !op.needs.is_empty() || !op.type_params.is_empty()
                || op.params.iter().any(|p| p.name == "self" && p.ty == Type::Struct("Self".into()))
            {
                err(diags, "handler_signature", op.line, name, format!("declare `{}` once with typed parameters and no receiver or capabilities", op.name));
            }
        }
    }
    prog.traits.retain(|t| !t.is_effect);
    for imp in &mut prog.impls {
        let Some(effect) = imp.trait_name.as_ref().and_then(|name| systems.effects.get(name)) else { continue };
        let provider = &imp.struct_name;
        let label = format!("impl {} for {provider}", effect.name);
        let mut missing = false;
        for op in &effect.methods {
            if !imp.methods.iter().any(|m| m.name == op.name) {
                missing = true;
                err(diags, "handler_missing_operation", imp.line, &label, format!("implement required operation `{}`", op.name));
            }
        }
        if !missing {
            let mut names = HashSet::new();
            for method in &imp.methods {
                let op = effect.methods.iter().find(|op| op.name == method.name);
                let valid = names.insert(&method.name) && op.is_some_and(|op| {
                    method.ret == op.ret
                        && method.type_params.is_empty()
                        && method.params.len() == op.params.len() + 1
                        && method.params.first().is_some_and(|p| {
                            p.name == "self" && !p.is_mut && !p.is_move && p.access == ParamAccess::Legacy
                                && (p.ty == Type::Struct(provider.clone())
                                    || matches!(&p.ty, Type::Generic(name, _) if name == provider))
                        })
                        && method.params[1..].iter().zip(&op.params).all(|(a, b)| {
                            a.ty == b.ty && a.is_mut == b.is_mut && a.is_move == b.is_move && a.access == b.access
                        })
                });
                if !valid {
                    err(diags, "handler_signature", method.line, &label, format!("use the declared signature for operation `{}`, with an immutable `self` receiver", method.name));
                }
            }
        }
        let key = (effect.name.clone(), provider.clone());
        let mut impl_needs: Vec<String> = imp
            .methods
            .iter()
            .flat_map(|m| m.needs.iter().cloned())
            .collect();
        impl_needs.sort();
        impl_needs.dedup();
        if systems.implementations.insert(key, impl_needs.into()).is_some() {
            err(diags, "handler_signature", imp.line, &label, format!("provide only one implementation of `{}` for `{provider}`", effect.name));
        }
        for method in &mut imp.methods {
            let label = format!("{provider}.{}", method.name);
            method.name = operation_symbol(&effect.name, &method.name);
            systems.source_labels.insert(format!("{provider}__{}", method.name), label);
        }
        imp.trait_name = None;
    }
    let scopes: HashMap<_, _> = prog.structs.iter().map(|s| (&s.name, s)).collect();
    let mut invalid = HashSet::new();
    for f in &mut prog.funcs {
        let Some(target) = &f.drop_target else { continue };
        let label = format!("drop {}", target.display());
        systems.source_labels.insert(f.name.clone(), label.clone());
        let definition = if let Type::Struct(name) = target { scopes.get(name).copied() } else { None };
        let valid_param = f.params.len() == 1 && f.params[0].is_move && !f.params[0].is_mut
            && f.params[0].name != "_" && f.params[0].ty == *target;
        let Some(definition) = definition.filter(|s| {
            s.linear && s.module == f.module && s.source_file == f.source_file && valid_param && f.ret == Type::Void
        }) else {
            err(diags, "invalid_drop", f.line, &label, "declare a void finalizer with one named `move` parameter in the linear struct's defining module");
            invalid.insert(f.name.clone());
            continue;
        };
        if !definition.type_params.is_empty() {
            f.type_params = definition.type_params.clone();
            f.params[0].ty = Type::Generic(definition.name.clone(), f.type_params.iter().cloned().map(Type::Struct).collect());
        }
        if systems.finalizers.insert(definition.name.clone(), (f.name.clone(), f.needs.clone().into())).is_some() {
            err(diags, "duplicate_drop", f.line, &label, format!("declare only one finalizer for {}", target.display()));
        }
    }
    prog.funcs.retain(|f| !invalid.contains(&f.name));
    for f in prog.funcs.iter().filter(|f| f.name == "main") {
        for need in &f.needs {
            if systems.effects.contains_key(need) {
                err(diags, "unhandled_effect", f.line, "main", format!("install a `{need}` handler in `main` instead of declaring `needs {{ {need} }}`"));
            }
        }
    }
    systems.used = !systems.effects.is_empty() || !systems.finalizers.is_empty() || !invalid.is_empty();
    systems
}

fn builtin_capability(name: &str) -> bool {
    matches!(name, "io" | "clock" | "async" | "par" | "net" | "fs" | "env" | "exec" | "proc" | "rand" | "ffi")
}

fn check_needs(needs: &[String], line: usize, action: &str, ctx: &CheckCtx, diags: &mut Vec<Diagnostic>, info: &mut CheckInfo) {
    for need in needs {
        if !has_cap(ctx.needs, need, info) {
            err(diags, "missing_capability", line, ctx.func, format!("{action} requires `needs {{ {need} }}`"));
        }
    }
}

pub(super) fn check_scoped(expr: &Expr, ty: &Type, name: &str, ctx: &CheckCtx, diags: &mut Vec<Diagnostic>, info: &mut CheckInfo) {
    let registration = if let Type::Struct(name) = ty {
        let (base, args) = info.mono.reverse_struct.get(name).map_or((name, &[][..]), |(base, args)| (base, args.as_slice()));
        info.systems.finalizers.get(base).map(|(fname, needs)| (fname.clone(), Arc::clone(needs), args.to_vec()))
    } else {
        None
    };
    let Some((finalizer_name, finalizer_needs, args)) = registration else {
        err(diags, "missing_drop", expr.line, ctx.func, format!("declare a finalizer for {} before binding `{name}` with `scoped let`", ty.display()));
        return;
    };
    if name == "_" {
        err(diags, "scoped_move", expr.line, ctx.func, "give this scoped owner a name so its finalizer can consume it");
    }
    check_needs(&finalizer_needs, expr.line, &format!("finalizing `{name}`"), ctx, diags, info);
    let target = if args.is_empty() {
        finalizer_name
    } else {
        match info.mono.instantiate_func(&finalizer_name, &args, &mut info.info.expr_types) {
            Ok(target) => target,
            Err(message) => return err(diags, "invalid_drop", expr.line, ctx.func, message),
        }
    };
    info.insert_system_cleanup(expr.id, (target, ty.clone()));
}

pub(super) fn check_handle(
    effect: &str, provider: &Expr, env: &mut VarEnv,
    ctx: &CheckCtx, diags: &mut Vec<Diagnostic>, info: &mut CheckInfo,
) {
    info.systems.used = true;
    if ctx.in_spec {
        check_impure_spec_op("handle", provider.line, ctx, diags);
    }
    if !info.systems.effects.contains_key(effect) {
        err(diags, if builtin_capability(effect) { "unhandleable_capability" } else { "handler_type" },
            provider.line, ctx.func, format!("choose a declared user effect to handle instead of `{effect}`"));
    }
    let (ty, _) = check_expr(provider, None, env, ctx, diags, info);
    let provider_name = match &ty {
        Type::Struct(name) => info.mono.reverse_struct.get(name).map_or(name, |(base, _)| base),
        Type::Enum(name) => name,
        _ => return err(diags, "handler_type", provider.line, ctx.func, format!("choose a provider implementing `{effect}` for {}", ty.display())),
    };
    let Some(needs) = info.systems.implementations.get(&(effect.to_owned(), provider_name.clone())).cloned() else {
        if info.systems.effects.contains_key(effect) {
            err(diags, "handler_type", provider.line, ctx.func, format!("implement `{effect}` for {} or install a different provider", ty.display()));
        }
        return;
    };
    check_needs(&needs, provider.line, &format!("installing the `{effect}` handler"), ctx, diags, info);
}

pub(super) fn check_operation(
    effect: &str, method: &str, args: &[CallArg], expr: &Expr, env: &mut VarEnv,
    ctx: &CheckCtx, diags: &mut Vec<Diagnostic>, info: &mut CheckInfo,
) -> (Type, usize) {
    let label = format!("{effect}.{method}");
    let Some(mut operation) = info.systems.effects[effect].methods.iter().find(|op| op.name == method).cloned() else {
        err(diags, "unknown_operation", expr.line, ctx.func, format!("choose a declared operation on `{effect}` instead of `{method}`"));
        return (Type::Unknown, 0);
    };
    operation.needs.push(effect.into());
    for p in &mut operation.params {
        p.ty = info.resolve_ty(&p.ty, expr.line, ctx.func, diags);
    }
    operation.ret = info.resolve_ty(&operation.ret, expr.line, ctx.func, diags);
    info.insert_system_operation(expr.id, (effect.into(), method.into()));
    check_call_args_against_params(&label, &operation, None, args, expr.id, expr.line, env, ctx, diags, info)
}

#[derive(Clone)]
struct Provider {
    local: String,
    ty: Type,
    dependencies: Environment,
}

impl Provider {
    fn shape(&self) -> ProviderShape {
        ProviderShape {
            ty: self.ty.clone(),
            dependencies: self.dependencies.iter().map(|(name, provider)| (name.clone(), provider.shape())).collect(),
        }
    }

    fn capture_params(&self, params: &mut Vec<Param>) -> Self {
        let local = format!("\0provider_{}", params.len());
        params.push(Param {
            name: local.clone(), ty: self.ty.clone(), is_move: false, is_mut: false,
            access: ParamAccess::Legacy,
        });
        Provider {
            local, ty: self.ty.clone(),
            dependencies: self.dependencies.iter().map(|(name, provider)| (name.clone(), provider.capture_params(params))).collect(),
        }
    }
}

type Environment = BTreeMap<String, Provider>;
#[derive(PartialEq, Eq, Hash)]
struct ProviderShape {
    ty: Type,
    dependencies: Vec<(String, ProviderShape)>,
}

struct Elaboration<'a> {
    systems: &'a Systems,
    types: &'a mut TypeInfo,
    originals: HashMap<String, FuncDef>,
    specializations: HashMap<(String, Vec<ProviderShape>), String>,
    pending: VecDeque<(String, FuncDef, Environment)>,
    env: Environment,
    clone_ids: bool,
}

impl Systems {
    pub fn enabled(&self) -> bool {
        self.used
    }

    pub fn elaborate(&self, prog: &mut Program, types: &mut TypeInfo, diags: &mut Vec<Diagnostic>) -> usize {
        if !self.enabled() {
            return prog.funcs.len();
        }
        let mut originals: HashMap<_, _> = prog.funcs.iter().map(|f| (f.name.clone(), f.clone())).collect();
        for imp in &prog.impls {
            for m in &imp.methods {
                originals.insert(format!("{}__{}", imp.struct_name, m.name), m.clone());
            }
        }
        let ambient = |f: &FuncDef| f.needs.iter().any(|need| self.effects.contains_key(need));
        prog.funcs.retain(|f| !ambient(f));
        for imp in &mut prog.impls {
            imp.methods.retain(|m| !ambient(m));
        }
        let mut lowering = Elaboration {
            systems: self, types, originals, specializations: HashMap::new(),
            pending: VecDeque::new(), env: Environment::new(), clone_ids: false,
        };
        for f in prog.funcs.iter_mut().chain(prog.impls.iter_mut().flat_map(|i| &mut i.methods)) {
            lowering.func(f);
        }
        for test in &mut prog.tests {
            lowering.stmts(&mut test.body);
        }
        for fz in &mut prog.fuzzes {
            lowering.stmts(&mut fz.body);
        }
        lowering.clone_ids = true;
        while let Some((target, mut f, env)) = lowering.pending.pop_front() {
            lowering.env = env;
            lowering.func(&mut f);
            f.name = target;
            prog.funcs.push(f);
        }
        let executable = prog.funcs.len();
        let mut abstract_funcs: Vec<_> = lowering.originals.iter()
            .filter(|(_, f)| ambient(f))
            .map(|(name, f)| (name.clone(), f.clone()))
            .collect();
        abstract_funcs.sort_by(|a, b| a.0.cmp(&b.0));
        lowering.env.clear();
        lowering.clone_ids = false;
        for (name, mut f) in abstract_funcs {
            lowering.func(&mut f);
            f.name = name;
            prog.funcs.push(f);
        }
        while let Some((target, mut f, env)) = lowering.pending.pop_front() {
            lowering.env = env;
            lowering.clone_ids = true;
            lowering.func(&mut f);
            f.name = target;
            prog.funcs.push(f);
        }
        check_finalizer_cycles(prog, lowering.types, diags);
        executable
    }
}

impl Elaboration<'_> {
    fn new_expr(&mut self, kind: ExprKind, ty: Type, line: usize) -> Expr {
        let id = self.types.expr_types.len();
        self.types.set(id, ty);
        Expr { id, kind, line }
    }

    fn provider_arg(&mut self, provider: &Provider, line: usize) -> CallArg {
        CallArg {
            expr: self.new_expr(ExprKind::Var(provider.local.clone()), provider.ty.clone(), line),
            is_move: false,
            is_mut: false,
        }
    }

    fn append_provider_args(&mut self, provider: &Provider, args: &mut Vec<CallArg>, line: usize) {
        args.push(self.provider_arg(provider, line));
        for dependency in provider.dependencies.values() {
            self.append_provider_args(dependency, args, line);
        }
    }

    fn specialize(&mut self, target: &str, args: &mut Vec<CallArg>, line: usize) -> Option<String> {
        self.specialize_with(target, args, line, None)
    }

    fn specialize_with(
        &mut self,
        target: &str,
        args: &mut Vec<CallArg>,
        line: usize,
        captured: Option<&Environment>,
    ) -> Option<String> {
        let f = self.originals.get(target)?;
        let needs: Vec<_> = f.needs.iter().filter(|n| self.systems.effects.contains_key(*n)).cloned().collect();
        if needs.is_empty() {
            return None;
        }
        let providers: Option<Vec<_>> = needs.iter().map(|n| captured.unwrap_or(&self.env).get(n).cloned()).collect();
        let providers = providers?;
        let key = (target.to_owned(), providers.iter().map(Provider::shape).collect());
        if !self.specializations.contains_key(&key) {
            let mut f = f.clone();
            let name = format!("__mg_handler_{}_{}", self.specializations.len(), target);
            let env = needs.into_iter().zip(&providers).map(|(effect, provider)| {
                (effect, provider.capture_params(&mut f.params))
            }).collect();
            f.needs.retain(|n| !self.systems.effects.contains_key(n));
            f.is_priv = true;
            let label = self.types.source_labels.get(target).cloned().unwrap_or_else(|| demangle_module_name(target).to_owned());
            self.types.source_labels.insert(name.clone(), label);
            self.specializations.insert(key, name.clone());
            self.pending.push_back((name.clone(), f, env));
            for provider in &providers {
                self.append_provider_args(provider, args, line);
            }
            return Some(name);
        }
        let name = self.specializations[&key].clone();
        for provider in &providers {
            self.append_provider_args(provider, args, line);
        }
        Some(name)
    }

    fn dependencies(&self, effect: &str, ty: &Type) -> Environment {
        let (Type::Struct(name) | Type::Enum(name)) = ty else { return Environment::new() };
        let mut dependencies = Environment::new();
        for op in &self.systems.effects[effect].methods {
            let target = format!("{name}__{}", operation_symbol(effect, &op.name));
            if let Some(implementation) = self.originals.get(&target) {
                for need in &implementation.needs {
                    if let Some(provider) = self.env.get(need) {
                        dependencies.insert(need.clone(), provider.clone());
                    }
                }
            }
        }
        dependencies
    }

    fn remap(&mut self, expr: &mut Expr) {
        if !self.clone_ids {
            return;
        }
        let old = expr.id;
        let id = self.types.expr_types.len();
        self.types.set(id, self.types.expr_type(old).clone());
        if let Some(value) = self.types.call_targets.get(&old).cloned() {
            self.types.call_targets.insert(id, value);
        }
        if let Some(value) = self.types.method_targets.get(&old).cloned() {
            self.types.method_targets.insert(id, value);
        }
        if let Some(value) = self.types.struct_targets.get(&old).cloned() {
            self.types.struct_targets.insert(id, value);
        }
        if let Some(value) = self.types.text_ops.get(&old).copied() {
            self.types.text_ops.insert(id, value);
        }
        if self.types.pipe_as_method.contains(&old) {
            self.types.pipe_as_method.insert(id);
        }
        expr.id = id;
    }
}

impl AstVisitorMut for Elaboration<'_> {
    fn stmts(&mut self, stmts: &mut Vec<Stmt>) {
        let mut expanded = Vec::with_capacity(stmts.len());
        for mut stmt in std::mem::take(stmts) {
            if let StmtKind::ScopedLet(name, is_mut, ty, mut value) = stmt.kind {
                let cleanup = self.systems.cleanups.get(&value.id).cloned();
                self.expr(&mut value);
                let line = stmt.line;
                expanded.push(Stmt { kind: StmtKind::Let(name.clone(), is_mut, ty, value), line });
                if let Some((target, ty)) = cleanup {
                    let place = self.new_expr(ExprKind::Var(name), ty, line);
                    let mut args = vec![CallArg { expr: place, is_move: true, is_mut: false }];
                    let target = self.specialize(&target, &mut args, line).unwrap_or(target);
                    let call = self.new_expr(ExprKind::Call(target.clone(), Vec::new(), args), Type::Void, line);
                    self.types.call_targets.insert(call.id, target);
                    expanded.push(Stmt { kind: StmtKind::Defer(vec![Stmt { kind: StmtKind::Expr(call), line }]), line });
                }
            } else {
                self.stmt(&mut stmt);
                expanded.push(stmt);
            }
        }
        *stmts = expanded;
    }

    fn stmt(&mut self, stmt: &mut Stmt) {
        if let StmtKind::Handle(effect, provider, body) = &mut stmt.kind {
            self.expr(provider);
            let ty = self.types.expr_type(provider.id).clone();
            let local = format!("\0handler_{}", provider.id);
            let dependencies = self.dependencies(effect, &ty);
            let previous = self.env.insert(effect.clone(), Provider { local: local.clone(), ty, dependencies });
            self.stmts(body);
            if let Some(previous) = previous {
                self.env.insert(effect.clone(), previous);
            } else {
                self.env.remove(effect);
            }
            let value = std::mem::replace(provider, Expr { kind: ExprKind::Bool(false), id: 0, line: stmt.line });
            body.insert(0, Stmt { kind: StmtKind::Let(local, false, None, value), line: stmt.line });
            stmt.kind = StmtKind::Block(std::mem::take(body));
        } else {
            walk_stmt(self, stmt);
        }
    }

    fn expr(&mut self, expr: &mut Expr) {
        let op = self.systems.operations.get(&expr.id).cloned();
        let callback_arg = self.systems.callbacks.get(&expr.id).cloned();
        self.remap(expr);
        walk_expr(self, expr);
        if let Some(arg_ty) = callback_arg
            && let Some(target) = self.types.call_targets.get(&expr.id).cloned()
        {
            let param = format!("\0callback_{}", expr.id);
            let arg = self.new_expr(ExprKind::Var(param.clone()), arg_ty, expr.line);
            let mut args = vec![CallArg { expr: arg, is_move: false, is_mut: false }];
            if let Some(target) = self.specialize(&target, &mut args, expr.line) {
                let body = self.new_expr(ExprKind::Call(target.clone(), Vec::new(), args), self.types.expr_type(expr.id).clone(), expr.line);
                self.types.call_targets.remove(&expr.id);
                self.types.call_targets.insert(body.id, target);
                expr.kind = ExprKind::Lambda(vec![param], Box::new(body));
                return;
            }
        }
        if let ExprKind::Pipe(lhs, rhs) = &mut expr.kind {
            let method = self.types.method_targets.get(&expr.id).cloned();
            let target = method.as_ref().map(|m| m.func_name.clone()).or_else(|| self.types.call_targets.get(&expr.id).cloned());
            if let Some(target) = target
                && self.originals.get(&target).is_some_and(|f| f.needs.iter().any(|n| self.systems.effects.contains_key(n)))
            {
                let mut args = match &rhs.kind {
                    ExprKind::Call(_, _, args) => args.clone(),
                    _ => Vec::new(),
                };
                let receiver = (**lhs).clone();
                if method.is_none() {
                    args.insert(0, CallArg { expr: receiver.clone(), is_move: false, is_mut: false });
                }
                if let Some(target) = self.specialize(&target, &mut args, expr.line) {
                    self.types.pipe_as_method.remove(&expr.id);
                    if let Some(mut method) = method {
                        method.func_name = target;
                        self.types.method_targets.insert(expr.id, method);
                        expr.kind = ExprKind::MethodCall(Box::new(receiver), String::new(), args);
                    } else {
                        self.types.call_targets.insert(expr.id, target.clone());
                        expr.kind = ExprKind::Call(target, Vec::new(), args);
                    }
                    return;
                }
            }
        }
        if let Some((effect, operation)) = op
            && let ExprKind::MethodCall(_, _, args) = &mut expr.kind
            && let Some(provider) = self.env.get(&effect).cloned()
            && let Type::Struct(name) | Type::Enum(name) = &provider.ty
        {
            let target = format!("{name}__{}", operation_symbol(&effect, &operation));
            let mut args = std::mem::take(args);
            args.insert(0, self.provider_arg(&provider, expr.line));
            let target = self.specialize_with(&target, &mut args, expr.line, Some(&provider.dependencies)).unwrap_or(target);
            self.types.call_targets.insert(expr.id, target.clone());
            expr.kind = ExprKind::Call(target, Vec::new(), args);
            return;
        }
        if let ExprKind::Call(name, _, args) = &mut expr.kind
            && let Some(target) = self.types.call_targets.get(&expr.id).cloned()
            && let Some(specialized) = self.specialize(&target, args, expr.line)
        {
            *name = specialized.clone();
            self.types.call_targets.insert(expr.id, specialized);
        }
        if let ExprKind::MethodCall(_, _, args) = &mut expr.kind
            && let Some(mut method) = self.types.method_targets.get(&expr.id).cloned()
            && let Some(specialized) = self.specialize(&method.func_name, args, expr.line)
        {
            method.func_name = specialized;
            self.types.method_targets.insert(expr.id, method);
        }
    }
}

fn check_finalizer_cycles(prog: &Program, types: &TypeInfo, diags: &mut Vec<Diagnostic>) {
    struct Calls<'a> {
        types: &'a TypeInfo,
        targets: HashSet<String>,
    }
    impl AstVisitorMut for Calls<'_> {
        fn expr(&mut self, expr: &mut Expr) {
            if let Some(target) = self.types.call_targets.get(&expr.id) {
                self.targets.insert(target.clone());
            }
            if let Some(method) = self.types.method_targets.get(&expr.id) {
                self.targets.insert(method.func_name.clone());
            }
            walk_expr(self, expr);
        }
    }
    if !prog.funcs.iter().any(|f| f.drop_target.is_some()) {
        return;
    }
    let mut graph = HashMap::new();
    for (name, mut f) in prog.funcs.iter().map(|f| (f.name.clone(), f.clone())).chain(
        prog.impls.iter().flat_map(|imp| imp.methods.iter().map(|m| (format!("{}__{}", imp.struct_name, m.name), m.clone())))
    ) {
        let mut calls = Calls { types, targets: HashSet::new() };
        calls.func(&mut f);
        graph.insert(name, calls.targets);
    }
    for f in prog.funcs.iter().filter(|f| f.drop_target.is_some()) {
        let mut seen = HashSet::new();
        let mut pending: Vec<_> = graph[&f.name].iter().collect();
        while let Some(target) = pending.pop() {
            if target == &f.name {
                err(diags, "invalid_drop", f.line, &format!("drop {}", f.drop_target.as_ref().unwrap().display()), "remove the recursive cleanup path from this finalizer");
                break;
            }
            if seen.insert(target) && let Some(next) = graph.get(target) {
                pending.extend(next);
            }
        }
    }
}
