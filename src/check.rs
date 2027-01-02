mod systems;
mod command;
mod library;
mod alias;
mod suspend;
pub(crate) use command::Command;
pub(crate) use library::{TextOp, internal};

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::ast::*;
use crate::mono::{type_contains_param, type_has_unknown, MonoCheckpoint, MonoState};

#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub code: &'static str,
    pub line: usize,
    pub func: String,
    pub message: String,
    pub hint: Option<String>,
}

fn extract_between<'a>(text: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let rest = text.split_once(start)?.1;
    let value = rest.split_once(end)?.0.trim();
    if value.is_empty() { None } else { Some(value) }
}

pub fn diagnostic_hint(code: &str, message: &str) -> Option<String> {
    match code {
        "type_mismatch" => {
            if message.contains("must be bool") {
                Some("use a boolean expression such as `x == 0`, `x > 0`, or `not flag`".into())
            } else {
                Some("Magic has no implicit numeric coercion; use an explicit cast like `i32(x)`, `i64(x)`, or `f64(x)`, or align the expected type".into())
            }
        }
        "literal_out_of_range" => {
            if let Some(ty) = extract_between(message, "out of range for ", " (") {
                Some(format!("use a literal within `{ty}` bounds or widen the target type to `i64` or `u64`"))
            } else {
                Some("use a literal within the target integer width or widen the type to `i64` or `u64`".into())
            }
        }
        "missing_capability" => {
            if message.contains("needs { async }` or `needs { par }") {
                Some("add `needs { async }` or `needs { par }` to the enclosing function signature".into())
            } else if let Some(cap) = extract_between(message, "needs { ", " }") {
                Some(format!("add `needs {{ {cap} }}` to the enclosing function signature"))
            } else {
                Some("add the required `needs { ... }` capability to the enclosing function signature".into())
            }
        }
        "cannot_mutate_borrow" => {
            Some("declare the variable with `let mut` or the parameter with `mut`".into())
        }
        "readonly_mutation" => Some("take an independent copy (use `.to_owned()` for views), or change the parameter to allow writes".into()),
        "readonly_escape" => Some("return or store only owned data with no shared children from the readonly argument".into()),
        "noalias_overlap" => Some("pass separate allocations or remove the exclusive qualifier from the API".into()),
        "scoped_move" => Some("use a plain `let` for ownership that must be transferred explicitly".into()),
        "invalid_drop" => Some("define a non-recursive `drop Type(move binding)` beside the linear struct".into()),
        "duplicate_drop" => Some("retain one finalizer for this type".into()),
        "missing_drop" => Some("define a finalizer or use a plain `let` and consume the value explicitly".into()),
        "duplicate_effect" => Some("give each effect a distinct name".into()),
        "unknown_operation" => Some("check the name against the effect declaration".into()),
        "handler_missing_operation" | "handler_signature" => Some("match each effect operation and add an immutable provider receiver".into()),
        "handler_type" => Some("install a value of a type that implements this effect".into()),
        "unhandleable_capability" => Some("declare the built-in capability in the function's `needs` list".into()),
        "unhandled_effect" | "handler_escape" => Some("install a handler inside the entry or task body".into()),
        "mut_alias" => {
            Some("pass distinct variables or copy a scalar before calling a `mut` parameter".into())
        }
        "arena_required" => {
            Some("wrap this allocation inside an `arena { ... }` block".into())
        }
        "arena_escape" => {
            Some("keep arena data inside its `arena { ... }` block; copy scalars out or use `Pool<T>` for persistent state".into())
        }
        "arena_payload" => {
            Some("store a concrete drop-free struct of fixed-width fields, bool, SIMD vectors, masks, or arena handles in the arena".into())
        }
        "type_inference" => {
            Some("add a contextual list type such as `let xs: [i64] = arena.list(cap)`".into())
        }
        "linear_not_consumed" => {
            Some("move the linear value into a consuming function or return it along every branch".into())
        }
        "linear_branch_mismatch" => {
            Some("consume or return the linear value consistently across every branch".into())
        }
        "linear_moved_in_loop" => {
            Some("create and consume linear values inside each loop iteration, or consume outer linear values after the loop".into())
        }
        "linear_in_collection" => {
            Some("keep linear values in local variables, tuples, Option/Result, or structs instead of heap collections".into())
        }
        "linear_in_table" => {
            Some("keep linear values in local variables, tuples, Option/Result, or structs instead of `Table<T>`".into())
        }
        "view_escape" => Some("call `.to_owned()` before letting a view leave its lexical block".into()),
        "view_temporary" => Some("bind the owner to a local before borrowing it".into()),
        "invalid_array_length" => Some("use a positive decimal count and keep the array at or below 65,536 bytes".into()),
        "invalid_value_layout" => Some("use numeric, bool, value struct, or fixed array fields with a finite inline layout".into()),
        "view_loop_only" => {
            Some("use `.view(start, end)` directly as the iterable in `for x in xs.view(start, end)`, or use `xs[start..end]` for a copied slice".into())
        }
        "simd_type" => {
            Some("use a matching vector shape and lane type such as `u8x16`, `i64x4`, `f32x4`, or `f64x2`, and keep masks, vectors, and scalars distinct".into())
        }
        "cannot_mutate_viewed" => {
            Some("move the write after the view's block, or write to an independent owned copy".into())
        }
        "linear_field_move" => {
            Some("move and consume the enclosing struct or destructure tuples instead of moving a linear field".into())
        }
        "chan_shared_mut" => {
            Some("send immutable values, lists, maps, or structs without Pool<T> or StrBuf over channels".into())
        }
        "impure_contract" => {
            Some("contracts and invariants must be pure; avoid `mut` parameters, mutating methods, and `needs { ... }` effects".into())
        }
        "spawn_shared_mut" => {
            Some("pass immutable values, a Channel<T>, or a Mutex<T> instead of shared mutable collections".into())
        }
        "linear_in_mutex" => {
            Some("linear types cannot be shared inside a `Mutex<T>`; keep linear resources owned by a single task or transfer them via `move`".into())
        }
        "linear_moved_in_callback" => {
            Some("consume the linear value after the callback, or keep it inside a single-iteration construct".into())
        }
        "duplicate_trait_method" => {
            Some("rename the method in one of the traits so each trait contract has a distinct method on the type".into())
        }
        "reserved_name" => {
            Some("rename the item without the reserved `__` prefix used for compiler-generated symbols".into())
        }
        "mutex_reentrant_lock" => {
            Some("release the outer `lock` before locking the same mutex again, or pass the already-locked binding to a helper".into())
        }
        "suspend_in_lock" => {
            Some("compute the network, channel, sleep, or subprocess result before entering 'lock', then update locked state briefly".into())
        }
        "unused_need" => {
            Some("remove the unused capability from the function's `needs { ... }` clause".into())
        }
        "unused_result" => {
            Some("handle the Result with `?` or `match`, or explicitly discard it with `let _ = ...`".into())
        }
        "linear_param_needs_move" | "missing_move" => {
            if let Some(name) = extract_between(message, "parameter `", "`") {
                Some(format!("transfer ownership explicitly with `move {name}`"))
            } else {
                Some("transfer ownership explicitly with `move <name>`".into())
            }
        }
        "use_after_move" => {
            Some("value was already moved; read or copy needed fields before `move`".into())
        }
        "moved_borrow" => {
            Some("cannot move a borrowed parameter; mark the parameter `move` or read/copy needed fields before `move`".into())
        }
        "private_linear_consume" => {
            Some("call `consume(move x)` only inside the `module` that defines the linear struct".into())
        }
        "invalid_try" => {
            Some("`?` requires the enclosing function to return a matching `Result<T, E>` or `Option<T>`".into())
        }
        "invalid_old" => {
            Some("`old(...)` is only valid inside `ensures` and loop `invariant` clauses to reference pre-call values".into())
        }
        "non_exhaustive_match" => {
            if let Some(missing) = message.split_once("missing ").map(|(_, rest)| rest.trim()).filter(|s| !s.is_empty()) {
                Some(format!("add arm(s) for {missing} or a wildcard `_ {{ ... }}` arm"))
            } else {
                Some("add the missing variant arm(s) or a wildcard `_ { ... }` arm".into())
            }
        }
        "missing_return" => {
            Some("add an explicit `return <value>` along every code path".into())
        }
        "unbound_name" => {
            Some("check spelling, declare with `let`, or add `import <module>`".into())
        }
        "spawn_outside_scope" => {
            Some("wrap `spawn` inside a `scope { ... }` block and declare `needs { async }`".into())
        }
        "parallel_requires_pure" => {
            Some("remove `needs { ... }` from the worker function passed to `parallel_map` or `parallel_sum`".into())
        }
        "recursive_layout" => {
            Some("break direct value recursion with a slice `[T]`, `Table<T>` / `Idx<T>`, or generational `Pool<T>` / `Id<T>`".into())
        }
        "wasm_capability_denied" | "sandbox_capability_denied" => {
            Some("remove host-only capabilities (like `fs`, `net`, `env`, `rand`, `exec`, or `ffi`) or grant the capability explicitly".into())
        }
        "ffi_unsupported_type" => {
            Some("`extern \"C\"` supports primitive numeric types (`i8`..`u64`, `f32`, `f64`), `bool`, `str`, and `void` return".into())
        }
        "missing_trait_method" => {
            Some("implement every required method declared in the `trait` block with matching signature and capabilities".into())
        }
        "trait_signature_mismatch" => {
            Some("match the parameter types, `mut`/`move` modifiers, return type, and `needs { ... }` of the `trait` method".into())
        }
        "trait_bound_unsatisfied" => {
            if let Some(tr) = extract_between(message, "implement trait `", "`") {
                Some(format!("add `impl {tr} for <Type> {{ ... }}` implementing all required methods of `{tr}`"))
            } else {
                Some("implement the required trait for this type with `impl Trait for Type { ... }`".into())
            }
        }
        "unknown_trait" => {
            Some("declare the trait with `trait Name { ... }` or check spelling and imports".into())
        }
        "duplicate_trait" => {
            Some("rename one of the conflicting `trait` declarations".into())
        }
        "fuzz_only" => {
            Some("move calls to `fuzz_int` or `fuzz_slice` inside a `fuzz \"name\"(...) { ... }` block".into())
        }
        "invalid_fuzz_range" => {
            Some("use an inclusive `in <lo>..<hi>` range with `lo <= hi` on `i64` or `i32` fuzz parameters, and omit ranges on `bool`".into())
        }
        "missing_fuzz_range" => {
            Some("add an inclusive range such as `x: i64 in 0..100` to the integer fuzz parameter".into())
        }
        "missing_else" => {
            Some("add an `else { <value> }` branch so both paths produce a value, or use `if` as a statement".into())
        }
        "private_function" => {
            Some("remove `priv` to make the function public, or call it through a public wrapper in the same module/file".into())
        }
        "duplicate_symbol" => {
            if message.contains("type declaration") {
                Some("rename one of the duplicate type declarations".into())
            } else {
                Some("rename one function or mark internal helpers `priv fn`".into())
            }
        }
        "invalid_void_ok" => {
            Some("use `Ok()` for `Result<void, E>`".into())
        }
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub struct MethodResolution {
    pub func_name: String,
    pub has_self: bool,
}

#[derive(Debug, Clone)]
pub struct TypeInfo {
    pub expr_types: Vec<Type>,
    pub method_targets: HashMap<usize, MethodResolution>,
    pub(crate) text_ops: HashMap<usize, TextOp>,
    pub struct_targets: HashMap<usize, String>,
    pub call_targets: HashMap<usize, String>,
    pub pipe_as_method: HashSet<usize>,
    pub arg_mutations: HashMap<String, HashSet<usize>>,
    pub warnings: Vec<Diagnostic>,
    pub(crate) uses_systems: bool,
    source_labels: HashMap<String, String>,
}

impl TypeInfo {
    pub fn new(expr_count: usize) -> Self {
        Self {
            expr_types: vec![Type::Unknown; expr_count],
            method_targets: HashMap::new(),
            text_ops: HashMap::new(),
            struct_targets: HashMap::new(),
            call_targets: HashMap::new(),
            pipe_as_method: HashSet::new(),
            arg_mutations: HashMap::new(),
            warnings: Vec::new(),
            uses_systems: false,
            source_labels: HashMap::new(),
        }
    }

    pub fn set(&mut self, id: usize, ty: Type) {
        if id >= self.expr_types.len() {
            self.expr_types.resize(id + 1, Type::Unknown);
        }
        self.expr_types[id] = ty;
    }

    pub fn expr_type(&self, id: usize) -> &Type {
        self.expr_types.get(id).unwrap_or(&Type::Unknown)
    }
}

enum UndoEntry {
    ExprType(usize, Type),
    MethodTarget(usize, Option<MethodResolution>),
    TextOp(usize, Option<TextOp>),
    StructTarget(usize, Option<String>),
    CallTarget(usize, Option<String>),
    PipeAsMethod(usize),
    TextUse(usize, Option<library::Use>),
    CollectionOrigin(usize, Option<usize>),
    TupleElemOrigins(usize, Option<Vec<usize>>),
    ParentTupleOriginPush(usize, bool),
    RefinedType(usize, Option<Type>),
    UsedCap(String),
    ReadonlyLockBlock(usize),
    ViewLoopIter(usize),
    SystemCallback(usize, Option<Type>),
    SystemOperation(usize, Option<(String, String)>),
    SystemCleanup(usize, Option<(String, Type)>),
}

struct ProbeCheckpoint {
    undo_len: usize,
    expr_types_len: usize,
    warnings_len: usize,
    unresolved_chans_len: usize,
    locked_targets_len: usize,
    viewed_vars_len: usize,
    in_flight_linear_len: usize,
    next_block_id: usize,
    systems_used: bool,
    mono: MonoCheckpoint,
}

struct CheckInfo {
    text_uses: HashMap<usize, library::Use>,
    systems: systems::Systems,
    collection_origins: HashMap<usize, usize>,
    tuple_elem_origins: HashMap<usize, Vec<usize>>,
    parent_tuple_origin: HashMap<usize, Vec<(usize, usize)>>,
    refined_types: HashMap<usize, Type>,
    unresolved_chans: Vec<(usize, usize)>,
    scoped_priv_funcs: HashMap<(Option<String>, Option<String>, String), String>,
    priv_func_names: HashSet<String>,
    traits: HashMap<String, TraitDef>,
    trait_impls: HashSet<(String, String)>,
    generic_trait_impls: HashSet<(String, String)>,
    trait_impl_methods: HashSet<(String, String)>,
    used_caps: HashSet<String>,
    locked_targets: Vec<String>,
    readonly_lock_block_ids: HashSet<usize>,
    view_loop_iters: HashSet<usize>,
    viewed_vars: Vec<(String, usize)>,
    in_flight_linear: Vec<usize>,
    next_block_id: usize,
    info: TypeInfo,
    mono: MonoState,
    type_props: TypePropCache,
    probe_depth: usize,
    undo_log: Vec<UndoEntry>,
}

impl CheckInfo {
    fn begin_probe(&mut self) -> ProbeCheckpoint {
        self.probe_depth += 1;
        self.type_props.begin_probe();
        ProbeCheckpoint {
            undo_len: self.undo_log.len(),
            expr_types_len: self.info.expr_types.len(),
            warnings_len: self.info.warnings.len(),
            unresolved_chans_len: self.unresolved_chans.len(),
            locked_targets_len: self.locked_targets.len(),
            viewed_vars_len: self.viewed_vars.len(),
            in_flight_linear_len: self.in_flight_linear.len(),
            next_block_id: self.next_block_id,
            systems_used: self.systems.used,
            mono: self.mono.checkpoint(),
        }
    }

    fn rollback_probe(&mut self, cp: ProbeCheckpoint) {
        self.type_props.rollback_probe();
        self.mono.rollback(cp.mono);
        while self.undo_log.len() > cp.undo_len {
            if let Some(entry) = self.undo_log.pop() {
                match entry {
                    UndoEntry::ExprType(id, prev) => {
                        if id < self.info.expr_types.len() {
                            self.info.expr_types[id] = prev;
                        }
                    }
                    UndoEntry::MethodTarget(id, prev) => {
                        if let Some(v) = prev {
                            self.info.method_targets.insert(id, v);
                        } else {
                            self.info.method_targets.remove(&id);
                        }
                    }
                    UndoEntry::TextOp(id, prev) => {
                        if let Some(v) = prev {
                            self.info.text_ops.insert(id, v);
                        } else {
                            self.info.text_ops.remove(&id);
                        }
                    }
                    UndoEntry::StructTarget(id, prev) => {
                        if let Some(v) = prev {
                            self.info.struct_targets.insert(id, v);
                        } else {
                            self.info.struct_targets.remove(&id);
                        }
                    }
                    UndoEntry::CallTarget(id, prev) => {
                        if let Some(v) = prev {
                            self.info.call_targets.insert(id, v);
                        } else {
                            self.info.call_targets.remove(&id);
                        }
                    }
                    UndoEntry::PipeAsMethod(id) => {
                        self.info.pipe_as_method.remove(&id);
                    }
                    UndoEntry::TextUse(id, prev) => {
                        if let Some(v) = prev {
                            self.text_uses.insert(id, v);
                        } else {
                            self.text_uses.remove(&id);
                        }
                    }
                    UndoEntry::CollectionOrigin(id, prev) => {
                        if let Some(v) = prev {
                            self.collection_origins.insert(id, v);
                        } else {
                            self.collection_origins.remove(&id);
                        }
                    }
                    UndoEntry::TupleElemOrigins(id, prev) => {
                        if let Some(v) = prev {
                            self.tuple_elem_origins.insert(id, v);
                        } else {
                            self.tuple_elem_origins.remove(&id);
                        }
                    }
                    UndoEntry::ParentTupleOriginPush(co, was_absent) => {
                        if was_absent {
                            self.parent_tuple_origin.remove(&co);
                        } else if let Some(v) = self.parent_tuple_origin.get_mut(&co) {
                            v.pop();
                        }
                    }
                    UndoEntry::RefinedType(binding_id, prev) => {
                        if let Some(v) = prev {
                            self.refined_types.insert(binding_id, v);
                        } else {
                            self.refined_types.remove(&binding_id);
                        }
                    }
                    UndoEntry::UsedCap(cap) => {
                        self.used_caps.remove(&cap);
                    }
                    UndoEntry::ReadonlyLockBlock(id) => {
                        self.readonly_lock_block_ids.remove(&id);
                    }
                    UndoEntry::ViewLoopIter(id) => {
                        self.view_loop_iters.remove(&id);
                    }
                    UndoEntry::SystemCallback(id, prev) => {
                        if let Some(v) = prev {
                            self.systems.callbacks.insert(id, v);
                        } else {
                            self.systems.callbacks.remove(&id);
                        }
                    }
                    UndoEntry::SystemOperation(id, prev) => {
                        if let Some(v) = prev {
                            self.systems.operations.insert(id, v);
                        } else {
                            self.systems.operations.remove(&id);
                        }
                    }
                    UndoEntry::SystemCleanup(id, prev) => {
                        if let Some(v) = prev {
                            self.systems.cleanups.insert(id, v);
                        } else {
                            self.systems.cleanups.remove(&id);
                        }
                    }
                }
            }
        }
        self.info.expr_types.truncate(cp.expr_types_len);
        self.info.warnings.truncate(cp.warnings_len);
        self.unresolved_chans.truncate(cp.unresolved_chans_len);
        self.locked_targets.truncate(cp.locked_targets_len);
        self.viewed_vars.truncate(cp.viewed_vars_len);
        self.in_flight_linear.truncate(cp.in_flight_linear_len);
        self.next_block_id = cp.next_block_id;
        self.systems.used = cp.systems_used;
        self.probe_depth -= 1;
    }

    fn set(&mut self, id: usize, ty: Type) {
        if self.probe_depth > 0 && id < self.info.expr_types.len() {
            let prev = std::mem::replace(&mut self.info.expr_types[id], ty);
            self.undo_log.push(UndoEntry::ExprType(id, prev));
            return;
        }
        self.info.set(id, ty);
    }

    fn insert_method_target(&mut self, id: usize, val: MethodResolution) {
        let prev = self.info.method_targets.insert(id, val);
        if self.probe_depth > 0 {
            self.undo_log.push(UndoEntry::MethodTarget(id, prev));
        }
    }

    fn record_method_target_undo(&mut self, id: usize) {
        if self.probe_depth > 0 {
            let prev = self.info.method_targets.get(&id).cloned();
            self.undo_log.push(UndoEntry::MethodTarget(id, prev));
        }
    }

    fn record_text_op_undo(&mut self, id: usize) {
        if self.probe_depth > 0 {
            let prev = self.info.text_ops.get(&id).copied();
            self.undo_log.push(UndoEntry::TextOp(id, prev));
        }
    }

    fn insert_struct_target(&mut self, id: usize, val: String) {
        let prev = self.info.struct_targets.insert(id, val);
        if self.probe_depth > 0 {
            self.undo_log.push(UndoEntry::StructTarget(id, prev));
        }
    }

    fn insert_call_target(&mut self, id: usize, val: String) {
        let prev = self.info.call_targets.insert(id, val);
        if self.probe_depth > 0 {
            self.undo_log.push(UndoEntry::CallTarget(id, prev));
        }
    }

    fn insert_pipe_as_method(&mut self, id: usize) {
        if self.info.pipe_as_method.insert(id) && self.probe_depth > 0 {
            self.undo_log.push(UndoEntry::PipeAsMethod(id));
        }
    }

    fn insert_text_use(&mut self, id: usize, val: library::Use) {
        let prev = self.text_uses.insert(id, val);
        if self.probe_depth > 0 {
            self.undo_log.push(UndoEntry::TextUse(id, prev));
        }
    }

    fn insert_collection_origin(&mut self, id: usize, origin: usize) {
        let prev = self.collection_origins.insert(id, origin);
        if self.probe_depth > 0 {
            self.undo_log.push(UndoEntry::CollectionOrigin(id, prev));
        }
    }

    fn insert_tuple_elem_origins(&mut self, id: usize, origins: Vec<usize>) {
        let prev = self.tuple_elem_origins.insert(id, origins);
        if self.probe_depth > 0 {
            self.undo_log.push(UndoEntry::TupleElemOrigins(id, prev));
        }
    }

    fn push_parent_tuple_origin(&mut self, co: usize, item: (usize, usize)) {
        let was_absent = !self.parent_tuple_origin.contains_key(&co);
        self.parent_tuple_origin.entry(co).or_default().push(item);
        if self.probe_depth > 0 {
            self.undo_log
                .push(UndoEntry::ParentTupleOriginPush(co, was_absent));
        }
    }

    fn refine_binding_type(&mut self, binding_id: usize, ty: &Type) {
        if self.probe_depth > 0 {
            let prev = self.refined_types.get(&binding_id).cloned();
            let merged = match &prev {
                Some(existing) => merge_type(existing, ty),
                None => ty.clone(),
            };
            self.refined_types.insert(binding_id, merged);
            self.undo_log.push(UndoEntry::RefinedType(binding_id, prev));
        } else {
            let entry = self
                .refined_types
                .entry(binding_id)
                .or_insert_with(|| ty.clone());
            *entry = merge_type(entry, ty);
        }
    }

    fn mark_used_cap(&mut self, cap: &str) {
        if !self.used_caps.contains(cap) {
            let owned = cap.to_string();
            self.used_caps.insert(owned.clone());
            if self.probe_depth > 0 {
                self.undo_log.push(UndoEntry::UsedCap(owned));
            }
        }
    }

    fn insert_readonly_lock_block(&mut self, id: usize) {
        if self.readonly_lock_block_ids.insert(id) && self.probe_depth > 0 {
            self.undo_log.push(UndoEntry::ReadonlyLockBlock(id));
        }
    }

    fn insert_view_loop_iter(&mut self, id: usize) {
        if self.view_loop_iters.insert(id) && self.probe_depth > 0 {
            self.undo_log.push(UndoEntry::ViewLoopIter(id));
        }
    }

    fn insert_system_callback(&mut self, id: usize, ty: Type) {
        let prev = self.systems.callbacks.insert(id, ty);
        if self.probe_depth > 0 {
            self.undo_log.push(UndoEntry::SystemCallback(id, prev));
        }
    }

    fn insert_system_operation(&mut self, id: usize, val: (String, String)) {
        let prev = self.systems.operations.insert(id, val);
        if self.probe_depth > 0 {
            self.undo_log.push(UndoEntry::SystemOperation(id, prev));
        }
    }

    fn insert_system_cleanup(&mut self, id: usize, val: (String, Type)) {
        let prev = self.systems.cleanups.insert(id, val);
        if self.probe_depth > 0 {
            self.undo_log.push(UndoEntry::SystemCleanup(id, prev));
        }
    }

    fn alloc_block_id(&mut self) -> usize {
        let id = self.next_block_id;
        self.next_block_id += 1;
        id
    }

    fn alloc_binding_id(&mut self) -> usize {
        self.alloc_block_id()
    }

    fn resolve_func_name(&self, name: &str, ctx: &CheckCtx) -> Option<String> {
        if demangle_module_name(name).starts_with("__mg_drop_") {
            return None;
        }
        let key = (
            ctx.current_file.map(str::to_string),
            ctx.current_module.map(str::to_string),
            name.to_string(),
        );
        if let Some(mangled) = self.scoped_priv_funcs.get(&key) {
            return Some(mangled.clone());
        }
        if self.mono.concrete_funcs.contains_key(name) || self.mono.generic_funcs.contains_key(name) {
            return Some(name.to_string());
        }
        None
    }

    fn resolve_ty(&mut self, ty: &Type, line: usize, func: &str, diags: &mut Vec<Diagnostic>) -> Type {
        let resolved = match self.mono.resolve_type(ty, &mut self.info.expr_types) {
            Ok(t) => t,
            Err(msg) => {
                err(diags, "type_mismatch", line, func, msg);
                ty.clone()
            }
        };
        check_array_types(&resolved, &self.mono.concrete_structs, line, func, diags);
        check_no_linear_in_collection(
            &resolved,
            &self.mono.concrete_structs,
            &self.mono.concrete_enums,
            &self.type_props,
            line,
            func,
            diags,
        );
        check_chan_element_types(
            &resolved,
            &self.mono.concrete_structs,
            &self.mono.concrete_enums,
            &self.type_props,
            line,
            func,
            diags,
        );
        resolved
    }
}

#[derive(Clone)]
struct VarState {
    inferred_collection: Option<usize>,
    ty: Type,
    owned: bool,
    mutable: bool,
    moved: bool,
    linear: bool,
    region: usize,
    scope_depth: usize,
    created_block_id: usize,
    live_loop_depth: usize,
    deferred_moved: bool,
    assigned_linear_depth: usize,
    binding_id: usize,
    scoped: bool,
    readonly: bool,
}

#[cfg(test)]
thread_local! {
    static VAR_ENV_TX_CLONE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static VAR_ENV_TX_CLONE_BINDINGS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Default)]
struct VarEnv {
    map: HashMap<String, VarState>,
    undo: Vec<(String, Option<VarState>)>,
    tx_depth: usize,
}

impl Clone for VarEnv {
    fn clone(&self) -> Self {
        #[cfg(test)]
        if self.tx_depth > 0 {
            VAR_ENV_TX_CLONE_CALLS.with(|c| c.set(c.get() + 1));
            VAR_ENV_TX_CLONE_BINDINGS.with(|c| c.set(c.get() + self.map.len()));
        }
        Self {
            map: self.map.clone(),
            undo: Vec::new(),
            tx_depth: 0,
        }
    }
}

struct VarEnvTx {
    undo_len: usize,
}

impl VarEnv {
    fn new() -> Self {
        Self::default()
    }

    fn begin_tx(&mut self) -> VarEnvTx {
        self.tx_depth += 1;
        VarEnvTx {
            undo_len: self.undo.len(),
        }
    }

    fn rollback_tx(&mut self, tx: VarEnvTx) {
        while self.undo.len() > tx.undo_len {
            if let Some((k, prev)) = self.undo.pop() {
                if let Some(st) = prev {
                    self.map.insert(k, st);
                } else {
                    self.map.remove(&k);
                }
            }
        }
        self.tx_depth -= 1;
    }

    fn touched_keys_since(&self, tx: &VarEnvTx) -> Vec<String> {
        let slice = &self.undo[tx.undo_len..];
        if slice.is_empty() {
            return Vec::new();
        }
        let mut seen = HashSet::with_capacity(slice.len());
        let mut out = Vec::with_capacity(slice.len());
        for (k, _) in slice {
            if seen.insert(k.as_str()) {
                out.push(k.clone());
            }
        }
        out
    }

    fn get(&self, key: &str) -> Option<&VarState> {
        self.map.get(key)
    }

    fn get_mut(&mut self, key: &str) -> Option<&mut VarState> {
        if self.tx_depth > 0 {
            if let Some(prev) = self.map.get(key) {
                self.undo.push((key.to_string(), Some(prev.clone())));
            }
        }
        self.map.get_mut(key)
    }

    fn contains_key(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }

    fn insert(&mut self, key: String, val: VarState) -> Option<VarState> {
        let prev = self.map.insert(key.clone(), val);
        if self.tx_depth > 0 {
            self.undo.push((key, prev.clone()));
        }
        prev
    }

    fn iter(&self) -> std::collections::hash_map::Iter<'_, String, VarState> {
        self.map.iter()
    }
}

impl<'a> IntoIterator for &'a VarEnv {
    type Item = (&'a String, &'a VarState);
    type IntoIter = std::collections::hash_map::Iter<'a, String, VarState>;

    fn into_iter(self) -> Self::IntoIter {
        self.map.iter()
    }
}

impl std::ops::Index<&str> for VarEnv {
    type Output = VarState;

    fn index(&self, key: &str) -> &Self::Output {
        &self.map[key]
    }
}

impl std::ops::Index<&String> for VarEnv {
    type Output = VarState;

    fn index(&self, key: &String) -> &Self::Output {
        &self.map[key]
    }
}

struct CheckCtx<'a> {
    needs: &'a [String],
    ret_ty: &'a Type,
    func: &'a str,
    current_module: Option<&'a str>,
    current_file: Option<&'a str>,
    in_spec: bool,
    in_ensures: bool,
    in_fuzz: bool,
    in_parallel_callback: bool,
    in_test: bool,
    in_defer: bool,
    arena_depth: usize,
    scope_depth: usize,
    loop_depth: usize,
    break_depth: usize,
    block_id: usize,
    moved_outer: Option<&'a std::cell::RefCell<HashMap<usize, (String, bool)>>>,
    loop_breaks: Option<&'a std::cell::RefCell<HashMap<usize, (String, Type, bool)>>>,
    in_place_target: bool,
    old_env: Option<&'a VarEnv>,
}

fn check_visibility(callee_name: &str, callee: &FuncDef, line: usize, ctx: &CheckCtx, diags: &mut Vec<Diagnostic>) {
    if !callee.is_priv {
        return;
    }
    if callee.source_file.as_deref() != ctx.current_file || callee.module.as_deref() != ctx.current_module {
        let display_name = demangle_module_name(callee_name);
        err(
            diags,
            "private_function",
            line,
            ctx.func,
            format!("cannot call private function `{display_name}` outside its defining module"),
        );
    }
}

pub(crate) fn is_builtin_call(name: &str) -> bool {
    if Command::lookup(name).is_some() {
        return true;
    }
    matches!(
        name,
        "Ok" | "Err" | "Some" | "None"
            | "sqrt" | "sin" | "cos" | "abs" | "abs_f64" | "min" | "max" | "min_f64" | "max_f64" | "clamp" | "fma"
            | "wrapping_add" | "wrapping_sub" | "wrapping_mul"
            | "i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64" | "f32" | "f64"
            | "f32_from_bits" | "f64_from_bits"
            | "map_new" | "map_add" | "to_str" | "black_box" | "consume" | "print" | "host_log"
            | "str_eq" | "str_starts_with" | "str_len" | "parse_i64" | "str_byte_at" | "str_find_byte"
            | "fmt_f64" | "str_find" | "str_concat" | "str_slice" | "str_trim" | "str_contains" | "str_join" | "str_to_int" | "int_to_str"
            | "fs_open_write" | "fs_open_read" | "fs_open_rw" | "fs_pread" | "fs_pwrite" | "fs_size"
            | "fs_read_bytes" | "fs_write_bytes" | "env_get"
            | "fs_write_i64_buf" | "fs_read_i64_buf" | "fs_sync" | "fs_close" | "fs_remove"
            | "fs_mkdir_all" | "fs_list_dir" | "fs_is_dir" | "fs_stat_size"
            | "fs_chmod" | "fs_create_private" | "fs_write_atomic"
            | "str_to_bytes"
            | "sha256_bytes" | "sha512_bytes" | "sha256_hex" | "sha512_hex" | "argon2id_hash" | "argon2id_hash_ex" | "argon2id_verify" | "hmac_sha256" | "hmac_sha256_hex" | "const_time_eq"
            | "ed25519_public_key" | "ed25519_sign" | "ed25519_verify"
            | "hex_encode" | "hex_decode" | "base64_encode" | "base64_decode"
            | "base64url_encode" | "base64url_decode" | "url_encode" | "url_decode"
            | "rand_bytes" | "rand_u64" | "exec_run" | "exec_run_ex" | "exec_run_ctx" | "exec_spawn" | "exec_kill" | "proc_exec_kill" | "exec_wait"
            | "tcp_listen" | "tcp_local_port" | "tcp_accept" | "tcp_connect" | "tcp_read" | "tcp_close" | "tcp_write" | "tcp_set_timeout"
            | "http_respond" | "http_respond_bytes" | "http_respond_full" | "http_req_upgrade"
            | "http_listen" | "http_local_port" | "http_shards" | "http_accept" | "http_accept_timeout" | "http_close"
            | "http_next" | "http_listen_config" | "http_shutdown" | "http_dispatch_request" | "http_serve_start"
            | "ctx_background" | "ctx_with_cancel" | "ctx_with_timeout" | "ctx_cancel" | "ctx_is_done" | "ctx_err"
            | "ctx_remaining_ms" | "sleep_ctx" | "chan_recv_ctx" | "chan_send_ctx"
            | "http_request_ctx" | "http_request_ctx_bytes" | "tcp_connect_ctx" | "tcp_read_ctx" | "http_req_context"
            | "http_req_method" | "http_req_path" | "http_req_query" | "http_req_body" | "http_req_body_bytes" | "http_req_header" | "http_req_headers"
            | "http_stream_start" | "http_stream_start_keep_alive" | "http_stream_write" | "http_stream_write_bytes" | "http_stream_end" | "http_stream_finish"
            | "http_get" | "http_post" | "http_request" | "http_request_timeout"
            | "http_client_open" | "http_client_open_bytes" | "http_client_read" | "http_client_close"
            | "signal_should_stop"
            | "json_valid" | "json_get_str" | "json_get_i64" | "json_get_bool"
            | "json_get_raw" | "json_array_items" | "json_escape"
            | "json_parse_str" | "json_encode" | "json_decode"
            | "now_ms" | "sleep_ms" | "advance_clock" | "captured_output" | "fuzz_int" | "fuzz_slice"
            | "list" | "len" | "range" | "map" | "filter" | "any" | "sum"
            | "bytes" | "arena_bytes" | "slice" | "find_byte" | "bytes_eq" | "bytes_to_str"
            | "arena_pos" | "arena_resets" | "arena_heap_allocs" | "sched_executed" | "sched_stolen" | "sched_workers" | "cpu_threads" | "clock_us"
            | "bytes_view" | "str_view"
            | "runtime_stats"
            | "chan" | "chan_new" | "mutex_new" | "send" | "recv" | "recv_timeout" | "parallel_map" | "parallel_sum" | "parallel_map_with"
    )
}

fn is_known_free_callable(name: &str, ctx: &CheckCtx, info: &CheckInfo) -> bool {
    if info.resolve_func_name(name, ctx).is_some()
        || find_unique_variant(&info.mono.concrete_enums, name).is_some()
    {
        return true;
    }
    is_builtin_call(name)
}

fn display_diagnostic_names(text: &mut String) {
    if !text.contains("__mgm") {
        return;
    }
    let mut start = 0;
    let mut display = String::with_capacity(text.len());
    for (end, ch) in text.char_indices() {
        if ch == '_' || ch.is_alphanumeric() {
            continue;
        }
        display.push_str(demangle_module_name(&text[start..end]));
        display.push(ch);
        start = end + ch.len_utf8();
    }
    display.push_str(demangle_module_name(&text[start..]));
    *text = display;
}

fn err(diags: &mut Vec<Diagnostic>, code: &'static str, line: usize, func: &str, msg: impl Into<String>) {
    let message = msg.into();
    let hint = diagnostic_hint(code, &message);
    diags.push(Diagnostic {
        code,
        line,
        func: func.into(),
        message,
        hint,
    });
}

fn test_capability_hint(message: &str) -> String {
    if message.contains("needs { async }` or `needs { par }") {
        return "add `with async` or `with par` to the test declaration".into();
    }
    match extract_between(message, "needs { ", " }") {
        Some("clock") => "add `with fake_clock(0)` to the test declaration".into(),
        Some(cap) => format!("add `with {cap}` to the test declaration"),
        None => "add the required capability provider to the test declaration's `with` clause".into(),
    }
}

fn linear_error(
    diags: &mut Vec<Diagnostic>,
    line: usize,
    func: &str,
    module: Option<&str>,
    ty: &Type,
    info: &CheckInfo,
    message: String,
) {
    let mut outside_module = false;
    let mut finalizer = None;
    visit_private_linear_structs(ty, (module, None), info, &mut HashSet::new(), &mut |def| {
        outside_module = true;
        if def.opaque {
            finalizer = match demangle_module_name(&def.name) {
                "Listener" => Some("close_listener"),
                "Connection" => Some("close_connection"),
                _ => finalizer,
            };
        }
    });
    let hint = if let Some(close) = finalizer {
        format!("move the linear value into an exported consuming function from its defining module such as `{close}`, or return it along every branch")
    } else if outside_module {
        "move the linear value into an exported consuming function from its defining module or return it along every branch".into()
    } else if let Some(name) = extract_between(&message, "linear value `", "`") {
        format!("pass `{name}` to `consume(move {name})` or return it along every branch")
    } else {
        diagnostic_hint("linear_not_consumed", &message).unwrap()
    };
    diags.push(Diagnostic {
        code: "linear_not_consumed",
        line,
        func: func.into(),
        message,
        hint: Some(hint),
    });
}

fn is_untyped_int_expr(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Int(_) => true,
        ExprKind::Unary(UnOp::Neg, inner) => is_untyped_int_expr(inner),
        ExprKind::Binary(
            BinOp::Add
            | BinOp::Sub
            | BinOp::Mul
            | BinOp::Div
            | BinOp::Mod
            | BinOp::BitAnd
            | BinOp::BitOr
            | BinOp::BitXor
            | BinOp::Shl
            | BinOp::Shr,
            l,
            r,
        ) => is_untyped_int_expr(l) && is_untyped_int_expr(r),
        ExprKind::If(_, t, Some(el)) => is_untyped_int_expr(t) && is_untyped_int_expr(el),
        ExprKind::Match(_, arms) => {
            let mut saw_val = false;
            let all_ok = arms.iter().all(|a| match &a.value {
                Some(v) => {
                    saw_val = true;
                    is_untyped_int_expr(v)
                }
                None => !a.stmts.is_empty(),
            });
            saw_val && all_ok
        }
        _ => false,
    }
}

fn is_untyped_float_expr(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Float(_) => true,
        ExprKind::Unary(UnOp::Neg, inner) => is_untyped_float_expr(inner),
        ExprKind::Binary(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div, l, r) => {
            is_untyped_float_expr(l) && is_untyped_float_expr(r)
        }
        ExprKind::If(_, t, Some(el)) => is_untyped_float_expr(t) && is_untyped_float_expr(el),
        ExprKind::Match(_, arms) => {
            let mut saw_val = false;
            let all_ok = arms.iter().all(|a| match &a.value {
                Some(v) => {
                    saw_val = true;
                    is_untyped_float_expr(v)
                }
                None => !a.stmts.is_empty(),
            });
            saw_val && all_ok
        }
        _ => false,
    }
}

fn root_var_name(e: &Expr) -> Option<&str> {
    match &e.kind {
        ExprKind::Var(n) => Some(n.as_str()),
        ExprKind::Field(b, _) | ExprKind::Index(b, _) => root_var_name(b),
        _ => None,
    }
}

fn lock_target_key(e: &Expr) -> Option<String> {
    match &e.kind {
        ExprKind::Var(n) => Some(n.clone()),
        ExprKind::Field(b, f) => lock_target_key(b).map(|p| format!("{p}.{f}")),
        ExprKind::Index(b, _) => lock_target_key(b),
        _ => None,
    }
}

fn is_readonly_lock_place(e: &Expr, env: &VarEnv, info: &CheckInfo) -> bool {
    root_var_name(e)
        .and_then(|n| env.get(n))
        .is_some_and(|st| info.readonly_lock_block_ids.contains(&st.created_block_id))
}

fn is_viewed_name(name: &str, env: &VarEnv, info: &CheckInfo) -> bool {
    env.get(name)
        .is_some_and(|st| info.viewed_vars.iter().any(|(v, bid)| v == name && *bid == st.created_block_id))
}

fn is_viewed_place(e: &Expr, env: &VarEnv, info: &CheckInfo) -> bool {
    root_var_name(e).is_some_and(|n| is_viewed_name(n, env, info))
}

fn readonly_place(e: &Expr, env: &VarEnv) -> bool {
    root_var_name(e).and_then(|name| env.get(name)).is_some_and(|st| st.readonly)
}

fn is_mutable_place(e: &Expr, env: &VarEnv) -> bool {
    match &e.kind {
        ExprKind::Var(n) => env.get(n).is_some_and(|st| st.mutable),
        ExprKind::Field(b, _) | ExprKind::Index(b, _) => is_mutable_place(b, env),
        _ => false,
    }
}

fn simd_view_window(e: &Expr) -> Option<(&Expr, &Expr, &Expr)> {
    if let ExprKind::MethodCall(owner, method, vargs) = &e.kind
        && method == "view"
        && vargs.len() == 2
    {
        Some((owner, &vargs[0].expr, &vargs[1].expr))
    } else {
        None
    }
}

fn simd_bytes_subview(e: &Expr) -> Option<(&Expr, &Expr, &Expr)> {
    if let ExprKind::MethodCall(owner, method, vargs) = &e.kind
        && method == "slice"
        && vargs.len() == 2
        && matches!(owner.kind, ExprKind::Call(..))
    {
        Some((owner, &vargs[0].expr, &vargs[1].expr))
    } else {
        None
    }
}

fn check_simd_load_src(
    src: &Expr,
    kind: SimdKind,
    env: &mut VarEnv,
    ctx: &CheckCtx,
    diags: &mut Vec<Diagnostic>,
    info: &mut CheckInfo,
) {
    if let Some((owner, lo, hi)) = simd_view_window(src) {
        let (oty, _) = check_expr(owner, None, env, ctx, diags, info);
        if !matches!(&oty, Type::List(e) if **e == kind.lane()) && oty != Type::Unknown {
            err(diags, "simd_type", src.line, ctx.func, format!("simd load window must be a `[{}]` window, got {}", kind.lane().display(), oty.display()));
        }
        for a in [lo, hi] {
            let (at, _) = check_expr(a, Some(&Type::I64), env, ctx, diags, info);
            if !at.matches(&Type::I64) {
                err(diags, "simd_type", a.line, ctx.func, format!("simd load window bound must be i64, got {}", at.display()));
            }
        }
        return;
    }
    if let Some((owner, lo, hi)) = simd_bytes_subview(src) {
        let (oty, _) = check_expr(owner, None, env, ctx, diags, info);
        if oty != Type::BytesView && oty != Type::Unknown {
            err(diags, "simd_type", src.line, ctx.func, format!("simd load subview must come from a `BytesView`, got {}", oty.display()));
        }
        for a in [lo, hi] {
            let (at, _) = check_expr(a, Some(&Type::I64), env, ctx, diags, info);
            if !at.matches(&Type::I64) {
                err(diags, "simd_type", a.line, ctx.func, format!("simd load subview bound must be i64, got {}", at.display()));
            }
        }
        if !kind.is_byte() {
            err(diags, "simd_type", src.line, ctx.func, format!("only byte vectors accept a `BytesView` load source, got {}", kind.name()));
        }
        return;
    }
    let (sty, _) = check_expr(src, None, env, ctx, diags, info);
    match &sty {
        Type::List(e) if **e == kind.lane() => {}
        Type::Unknown => {}
        Type::BytesView if kind.is_byte() => {}
        other => err(diags, "simd_type", src.line, ctx.func, format!("simd load source must be `[{}]`, got {}", kind.lane().display(), other.display())),
    }
}

fn check_simd_store_target(
    arg: &CallArg,
    lane: &Type,
    env: &mut VarEnv,
    ctx: &CheckCtx,
    diags: &mut Vec<Diagnostic>,
    info: &mut CheckInfo,
) {
    if !arg.is_mut {
        err(diags, "simd_type", arg.expr.line, ctx.func, "simd store destination must be marked `mut`");
    }
    if let Some((owner, lo, hi)) = simd_view_window(&arg.expr) {
        let (oty, _) = check_expr(owner, None, env, ctx, diags, info);
        if !matches!(&oty, Type::List(e) if **e == *lane) && oty != Type::Unknown {
            err(diags, "simd_type", arg.expr.line, ctx.func, format!("simd store window must be a `[{}]` window, got {}", lane.display(), oty.display()));
        } else if readonly_place(owner, env) {
            err(diags, "readonly_mutation", arg.expr.line, ctx.func, "cannot store through a readonly window");
        } else if !ctx.in_spec && !is_mutable_place(owner, env) {
            err(diags, "cannot_mutate_borrow", arg.expr.line, ctx.func, "simd store window requires a mutable owner");
        }
        for a in [lo, hi] {
            let (at, _) = check_expr(a, Some(&Type::I64), env, ctx, diags, info);
            if !at.matches(&Type::I64) {
                err(diags, "simd_type", a.line, ctx.func, format!("simd store window bound must be i64, got {}", at.display()));
            }
        }
        return;
    }
    let (dty, _) = check_expr(&arg.expr, None, env, ctx, diags, info);
    match &dty {
        Type::List(e) if **e == *lane => {
            if readonly_place(&arg.expr, env) {
                err(diags, "readonly_mutation", arg.expr.line, ctx.func, "cannot store into a readonly slice");
            } else if !ctx.in_spec && !is_mutable_place(&arg.expr, env) {
                err(diags, "cannot_mutate_borrow", arg.expr.line, ctx.func, "simd store destination must be mutable");
            }
        }
        Type::Unknown => {}
        Type::BytesView => err(diags, "simd_type", arg.expr.line, ctx.func, "cannot store into a `BytesView`; byte views are read-only"),
        other => err(diags, "simd_type", arg.expr.line, ctx.func, format!("simd store destination must be `[{}]`, got {}", lane.display(), other.display())),
    }
}

fn check_simd_static(
    expr: &Expr,
    kind: SimdKind,
    method: &str,
    args: &[CallArg],
    env: &mut VarEnv,
    ctx: &CheckCtx,
    diags: &mut Vec<Diagnostic>,
    info: &mut CheckInfo,
) -> (Type, usize) {
    let vt = Type::Simd(kind);
    match method {
        "splat" => {
            if args.len() != 1 {
                err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{}.splat(x)` takes 1 argument", kind.name()));
                return (vt, 0);
            }
            let lane = kind.lane();
            let (aty, _) = check_expr(&args[0].expr, Some(&lane), env, ctx, diags, info);
            if aty != Type::Unknown && !lane.matches(&aty) {
                err(diags, "simd_type", args[0].expr.line, ctx.func, format!("`{}.splat` expects lane {}, got {}", kind.name(), lane.display(), aty.display()));
            }
            (vt, 0)
        }
        "load" => {
            if args.len() != 2 {
                err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{}.load(src, offset)` takes 2 arguments", kind.name()));
                return (vt, 0);
            }
            check_simd_load_src(&args[0].expr, kind, env, ctx, diags, info);
            let (ot, _) = check_expr(&args[1].expr, Some(&Type::I64), env, ctx, diags, info);
            if !ot.matches(&Type::I64) {
                err(diags, "simd_type", args[1].expr.line, ctx.func, format!("simd load offset must be i64, got {}", ot.display()));
            }
            (vt, 0)
        }
        _ => {
            err(diags, "simd_type", expr.line, ctx.func, format!("{} has no associated function `{method}`", kind.name()));
            (Type::Error, 0)
        }
    }
}

fn check_int_range(val: i128, target: &Type, line: usize, func: &str, diags: &mut Vec<Diagnostic>) {
    if let Some((lo, hi)) = target.int_bounds() {
        if val < lo || val > hi {
            err(
                diags,
                "literal_out_of_range",
                line,
                func,
                format!("integer literal {val} is out of range for {} ({lo}..={hi})", target.display()),
            );
        }
    }
}

pub fn check_program(prog: &Program, expr_count: usize) -> (Vec<Diagnostic>, TypeInfo, Program) {
    check_with_intrinsics(prog, expr_count, &[])
}

pub fn check_with_intrinsics(
    prog: &Program,
    expr_count: usize,
    intrinsics: &[(&str, &[Type], Type)],
) -> (Vec<Diagnostic>, TypeInfo, Program) {
    let mut diags = Vec::new();
    let mut prepared = prog.clone();
    let systems = systems::prepare(&mut prepared, &mut diags);
    if !diags.is_empty() {
        for diagnostic in &mut diags {
            display_diagnostic_names(&mut diagnostic.func);
            display_diagnostic_names(&mut diagnostic.message);
        }
        return (diags, TypeInfo::new(expr_count), prepared);
    }
    let source_labels = systems.source_labels.clone();
    let mut name_counts: HashMap<String, usize> = HashMap::new();
    let mut seen_public: HashSet<String> = HashSet::new();
    let mut seen_in_scope: HashSet<(Option<String>, Option<String>, String)> = HashSet::new();
    for f in &prepared.funcs {
        *name_counts.entry(f.name.clone()).or_insert(0) += 1;
        let scope_key = (f.source_file.clone(), f.module.clone(), f.name.clone());
        if !seen_in_scope.insert(scope_key) {
            err(
                &mut diags,
                "duplicate_symbol",
                f.line,
                &f.name,
                format!("duplicate function `{}` defined in the same module", f.name),
            );
        } else if !f.is_priv && !seen_public.insert(f.name.clone()) {
            err(
                &mut diags,
                "duplicate_symbol",
                f.line,
                &f.name,
                format!("duplicate public function `{}` imported into the same namespace", f.name),
            );
        }
    }
    for f in &prepared.funcs {
        if f.drop_target.is_none() && (crate::mono::is_reserved_internal_name(&f.name) || demangle_module_name(&f.name).starts_with("__mg_drop_") || f.name.starts_with("__mg_handler_")) {
            err(
                &mut diags,
                "reserved_name",
                f.line,
                &f.name,
                format!("function name `{}` uses a prefix reserved for compiler-generated symbols", f.name),
            );
        }
    }
    let mut seen_types: HashSet<&str> = HashSet::new();
    for s in &prepared.structs {
        if !seen_types.insert(s.name.as_str()) {
            err(
                &mut diags,
                "duplicate_symbol",
                s.line,
                &s.name,
                format!("duplicate type declaration `{}`", s.name),
            );
        }
        if crate::mono::is_reserved_internal_name(&s.name) {
            err(
                &mut diags,
                "reserved_name",
                s.line,
                &s.name,
                format!("struct name `{}` uses a prefix reserved for compiler-generated symbols", s.name),
            );
        }
        let mut seen_def_fields: HashSet<&str> = HashSet::new();
        for fd in &s.fields {
            if !seen_def_fields.insert(fd.name.as_str()) {
                err(
                    &mut diags,
                    "duplicate_field",
                    fd.line,
                    &s.name,
                    format!("duplicate field `{}` in struct `{}`", fd.name, s.name),
                );
            }
        }
    }
    for e in &prepared.enums {
        if !seen_types.insert(e.name.as_str()) {
            err(
                &mut diags,
                "duplicate_symbol",
                e.line,
                &e.name,
                format!("duplicate type declaration `{}`", e.name),
            );
        }
        if crate::mono::is_reserved_internal_name(&e.name) {
            err(
                &mut diags,
                "reserved_name",
                e.line,
                &e.name,
                format!("enum name `{}` uses a prefix reserved for compiler-generated symbols", e.name),
            );
        }
        let mut seen_variants: HashSet<&str> = HashSet::new();
        for vd in &e.variants {
            if !seen_variants.insert(vd.name.as_str()) {
                err(
                    &mut diags,
                    "duplicate_variant",
                    e.line,
                    &e.name,
                    format!("duplicate variant `{}` in enum `{}`", vd.name, e.name),
                );
            }
        }
    }
    let mut scoped_priv_funcs: HashMap<(Option<String>, Option<String>, String), String> = HashMap::new();
    let mut priv_func_names: HashSet<String> = HashSet::new();
    let mut scope_ids: HashMap<(Option<String>, Option<String>), usize> = HashMap::new();
    for f in &mut prepared.funcs {
        if f.is_priv {
            priv_func_names.insert(f.name.clone());
            let scope = (f.source_file.clone(), f.module.clone());
            let key = (f.source_file.clone(), f.module.clone(), f.name.clone());
            if name_counts.get(&f.name).copied().unwrap_or(0) > 1 {
                let next_id = scope_ids.len();
                let sid = *scope_ids.entry(scope).or_insert(next_id);
                let mangled = format!("__priv_{sid}__{}", f.name);
                scoped_priv_funcs.entry(key).or_insert_with(|| mangled.clone());
                f.name = mangled;
            } else {
                scoped_priv_funcs.entry(key).or_insert_with(|| f.name.clone());
            }
        }
    }
    let mut traits: HashMap<String, TraitDef> = HashMap::new();
    for tr in &prepared.traits {
        if traits.contains_key(&tr.name) {
            err(&mut diags, "duplicate_trait", tr.line, &tr.name, format!("duplicate trait `{}`", tr.name));
            continue;
        }
        let mut seen_methods = HashSet::new();
        for m in &tr.methods {
            if !seen_methods.insert(m.name.clone()) {
                err(
                    &mut diags,
                    "duplicate_symbol",
                    m.line,
                    &tr.name,
                    format!("duplicate method `{}` in trait `{}`", m.name, tr.name),
                );
            }
        }
        traits.insert(tr.name.clone(), tr.clone());
    }

    let mut info = CheckInfo {
        text_uses: HashMap::new(),
        systems,
        collection_origins: HashMap::new(),
        tuple_elem_origins: HashMap::new(),
        parent_tuple_origin: HashMap::new(),
        refined_types: HashMap::new(),
        unresolved_chans: Vec::new(),
        scoped_priv_funcs,
        priv_func_names,
        traits,
        trait_impls: HashSet::new(),
        generic_trait_impls: HashSet::new(),
        trait_impl_methods: HashSet::new(),
        used_caps: HashSet::new(),
        locked_targets: Vec::new(),
        readonly_lock_block_ids: HashSet::new(),
        view_loop_iters: HashSet::new(),
        viewed_vars: Vec::new(),
        in_flight_linear: Vec::new(),
        next_block_id: 1,
        info: TypeInfo { source_labels, ..TypeInfo::new(expr_count) },
        mono: MonoState::from_program(&prepared, expr_count),
        type_props: TypePropCache::new(),
        probe_depth: 0,
        undo_log: Vec::new(),
    };
    info.mono.resolve_existing_concrete_sigs(&mut info.info.expr_types);
    for &(name, args, ref ret) in intrinsics {
        let params = args.iter().enumerate().map(|(i, ty)| Param { access: ParamAccess::Legacy,
            name: format!("arg{i}"), ty: ty.clone(), is_move: false, is_mut: false,
        }).collect();
        info.mono.concrete_funcs.insert(name.into(), FuncDef {
            drop_target: None,
            name: name.into(), is_priv: false, extern_c: None, params, ret: ret.clone(), line: 0, module: None, source_file: None,
            type_params: vec![], type_bounds: vec![], needs: vec![], requires: vec![], ensures: vec![], body: vec![],
        });
    }

    for f in &prepared.funcs {
        for (_, bounds) in &f.type_bounds {
            for b in bounds {
                if !info.traits.contains_key(b) {
                    err(
                        &mut diags,
                        "unknown_trait",
                        f.line,
                        &f.name,
                        format!("unknown trait `{b}` in type bound on `{}`", f.name),
                    );
                }
            }
        }
    }

    let mut trait_method_owners: HashMap<(String, String), String> = HashMap::new();
    for imp in &prepared.impls {
        let valid_target = info.mono.concrete_structs.contains_key(&imp.struct_name)
            || info.mono.generic_structs.contains_key(&imp.struct_name)
            || info.mono.concrete_enums.contains_key(&imp.struct_name);
        if !valid_target {
            err(
                &mut diags,
                "unknown_struct",
                imp.line,
                &imp.struct_name,
                format!("impl target `{}` is not a defined struct or enum", imp.struct_name),
            );
        }
        if let Some(ref tr_name) = imp.trait_name {
            let Some(tr_def) = info.traits.get(tr_name).cloned() else {
                err(
                    &mut diags,
                    "unknown_trait",
                    imp.line,
                    &imp.struct_name,
                    format!("unknown trait `{tr_name}` in `impl {tr_name} for {}`", imp.struct_name),
                );
                continue;
            };
            let is_generic_target =
                !imp.type_params.is_empty() || info.mono.generic_structs.contains_key(&imp.struct_name);
            for im in &imp.methods {
                let mkey = (imp.struct_name.clone(), im.name.clone());
                if let Some(prev_trait) = trait_method_owners.get(&mkey) {
                    if prev_trait != tr_name {
                        err(
                            &mut diags,
                            "duplicate_trait_method",
                            im.line,
                            &imp.struct_name,
                            format!(
                                "method `{}` on `{}` is already provided by `impl {prev_trait}` and cannot also come from `impl {tr_name}`",
                                im.name, imp.struct_name
                            ),
                        );
                    }
                } else {
                    trait_method_owners.insert(mkey.clone(), tr_name.clone());
                }
                info.trait_impl_methods.insert(mkey);
            }
            let key = (imp.struct_name.clone(), tr_name.clone());
            let inserted = if is_generic_target {
                info.generic_trait_impls.insert(key)
            } else {
                info.trait_impls.insert(key)
            };
            if !inserted {
                err(
                    &mut diags,
                    "duplicate_symbol",
                    imp.line,
                    &imp.struct_name,
                    format!("duplicate `impl {tr_name} for {}`", imp.struct_name),
                );
            }
            let self_ty = if !imp.type_params.is_empty() {
                Type::Generic(
                    imp.struct_name.clone(),
                    imp.type_params.iter().map(|t| Type::Struct(t.clone())).collect(),
                )
            } else if info.mono.concrete_enums.contains_key(&imp.struct_name) {
                Type::Enum(imp.struct_name.clone())
            } else {
                Type::Struct(imp.struct_name.clone())
            };
            let mut self_map = HashMap::new();
            self_map.insert("Self".to_string(), self_ty);
            let label = format!("impl {tr_name} for {}", imp.struct_name);
            let impl_map: HashMap<&str, &FuncDef> = imp.methods.iter().map(|m| (m.name.as_str(), m)).collect();
            for tm in &tr_def.methods {
                let Some(im) = impl_map.get(tm.name.as_str()) else {
                    err(
                        &mut diags,
                        "missing_trait_method",
                        imp.line,
                        &label,
                        format!("`impl {tr_name} for {}` is missing required method `{}`", imp.struct_name, tm.name),
                    );
                    continue;
                };
                if im.params.len() != tm.params.len() {
                    err(
                        &mut diags,
                        "trait_signature_mismatch",
                        im.line,
                        &label,
                        format!(
                            "method `{}` in `impl {tr_name} for {}` expects {} parameter(s), found {}",
                            tm.name,
                            imp.struct_name,
                            tm.params.len(),
                            im.params.len()
                        ),
                    );
                } else {
                    for (idx, (tp, ip)) in tm.params.iter().zip(&im.params).enumerate() {
                        let exp_ty = crate::mono::subst_type(&tp.ty, &self_map);
                        if ip.ty != exp_ty || ip.is_mut != tp.is_mut || ip.is_move != tp.is_move {
                            err(
                                &mut diags,
                                "trait_signature_mismatch",
                                im.line,
                                &label,
                                format!(
                                    "method `{}` parameter {} in `impl {tr_name} for {}` does not match trait signature: expected {}, got {}",
                                    tm.name,
                                    idx + 1,
                                    imp.struct_name,
                                    exp_ty.display(),
                                    ip.ty.display()
                                ),
                            );
                        }
                    }
                }
                let exp_ret = crate::mono::subst_type(&tm.ret, &self_map);
                if im.ret != exp_ret {
                    err(
                        &mut diags,
                        "trait_signature_mismatch",
                        im.line,
                        &label,
                        format!(
                            "method `{}` return type in `impl {tr_name} for {}` expected {}, got {}",
                            tm.name,
                            imp.struct_name,
                            exp_ret.display(),
                            im.ret.display()
                        ),
                    );
                }
                let exp_needs: HashSet<&str> = tm.needs.iter().map(String::as_str).collect();
                let got_needs: HashSet<&str> = im.needs.iter().map(String::as_str).collect();
                if exp_needs != got_needs {
                    err(
                        &mut diags,
                        "trait_signature_mismatch",
                        im.line,
                        &label,
                        format!(
                            "method `{}` capabilities in `impl {tr_name} for {}` do not match trait `{tr_name}`",
                            tm.name, imp.struct_name
                        ),
                    );
                }
            }
            for im in &imp.methods {
                if !tr_def.methods.iter().any(|tm| tm.name == im.name) {
                    err(
                        &mut diags,
                        "trait_signature_mismatch",
                        im.line,
                        &label,
                        format!("method `{}` is not declared in trait `{tr_name}`", im.name),
                    );
                }
            }
        }
    }

    let mut generated_method_symbols: HashSet<String> = HashSet::new();
    for imp in &prepared.impls {
        for m in &imp.methods {
            generated_method_symbols.insert(format!("{}__{}", imp.struct_name, m.name));
        }
    }
    for f in &prepared.funcs {
        if generated_method_symbols.contains(&f.name) {
            err(
                &mut diags,
                "reserved_name",
                f.line,
                &f.name,
                format!(
                    "function `{}` collides with the symbol generated for a method of the same struct; rename the function",
                    f.name
                ),
            );
        }
    }
    let initial_funcs: Vec<String> = info.mono.concrete_func_order.clone();
    for fname in initial_funcs {
        if let Some(f) = info.mono.concrete_funcs.get_arc(&fname) {
            info.mono.checked_funcs.insert(fname.clone());
            check_func_def(&f, &f.name, false, &mut diags, &mut info);
        }
    }

    let initial_impls: Vec<(String, Vec<String>)> = info
        .mono
        .concrete_impls
        .iter()
        .map(|imp| (imp.struct_name.clone(), imp.methods.iter().map(|m| m.name.clone()).collect()))
        .collect();
    for (sname, mnames) in initial_impls {
        for mname in mnames {
            if let Some((m, _)) = info.mono.concrete_methods.get(&(sname.clone(), mname.clone())).cloned() {
                info.mono.checked_methods.insert((sname.clone(), mname.clone()));
                let label = info.info.source_labels.get(&format!("{sname}__{mname}")).cloned().unwrap_or_else(|| format!("{sname}.{mname}"));
                let base_struct = info
                    .mono
                    .reverse_struct
                    .get(&sname)
                    .map(|(b, _)| b.clone())
                    .unwrap_or_else(|| sname.clone());
                let is_trait_impl = info.trait_impl_methods.contains(&(sname.clone(), mname.clone()))
                    || info.trait_impl_methods.contains(&(base_struct, mname.clone()));
                check_func_def(&m, &label, is_trait_impl, &mut diags, &mut info);
            }
        }
    }

    for t in &prog.tests {
        let test_label = format!("test \"{}\"", t.name);
        let mut test_needs: Vec<String> = vec!["io".into()];
        let mut empty_env = VarEnv::new();
        let prov_ctx = CheckCtx {
            needs: &[],
            ret_ty: &Type::Void,
            func: &test_label,
            current_module: t.module.as_deref(),
            current_file: t.source_file.as_deref(),
            in_spec: false,
            in_ensures: false,
            in_fuzz: false,
        in_parallel_callback: false,
            in_test: false,
            in_defer: false,
            arena_depth: 0,
            scope_depth: 0,
            loop_depth: 0,
            break_depth: 0,
            block_id: 0,
            moved_outer: None,
            loop_breaks: None,
            in_place_target: false,
            old_env: None,
        };
        for p in &t.providers {
            match p.name.as_str() {
                "fake_clock" => {
                    if p.args.len() != 1 {
                        err(&mut diags, "arity_mismatch", p.line, &test_label, "`fake_clock(start_ms)` expects 1 argument");
                    } else {
                        let (ty, _) = check_expr(&p.args[0], Some(&Type::I64), &mut empty_env, &prov_ctx, &mut diags, &mut info);
                        if !ty.matches(&Type::I64) {
                            err(&mut diags, "type_mismatch", p.args[0].line, &test_label, format!("`fake_clock` start timestamp must be i64, got {}", ty.display()));
                        }
                    }
                    if !test_needs.iter().any(|c| c == "clock") {
                        test_needs.push("clock".into());
                    }
                }
                "capture_io" => {
                    if !p.args.is_empty() {
                        err(&mut diags, "arity_mismatch", p.line, &test_label, "`capture_io` takes 0 arguments");
                    }
                }
                "rand" => {
                    if p.args.len() > 1 {
                        err(&mut diags, "arity_mismatch", p.line, &test_label, "`rand` provider expects 0 or 1 argument");
                    } else if let Some(seed_expr) = p.args.first() {
                        let (ty, _) = check_expr(seed_expr, Some(&Type::I64), &mut empty_env, &prov_ctx, &mut diags, &mut info);
                        if !ty.matches(&Type::I64) {
                            err(&mut diags, "type_mismatch", seed_expr.line, &test_label, format!("`rand` seed must be i64, got {}", ty.display()));
                        }
                    }
                    if !test_needs.iter().any(|c| c == "rand") {
                        test_needs.push("rand".into());
                    }
                }
                "async" | "par" | "net" | "fs" | "env" | "exec" | "proc" | "ffi" => {
                    if !p.args.is_empty() {
                        err(&mut diags, "arity_mismatch", p.line, &test_label, format!("`{}` provider takes 0 arguments", p.name));
                    }
                    if !test_needs.iter().any(|c| c == &p.name) {
                        test_needs.push(p.name.clone());
                    }
                }
                other => {
                    err(&mut diags, "unknown_provider", p.line, &test_label, format!("unknown test capability provider `{other}`"));
                }
            }
        }
        let mut env = VarEnv::new();
        let test_block_id = info.alloc_block_id();
        let test_ctx = CheckCtx {
            needs: &test_needs,
            ret_ty: &Type::Void,
            func: &test_label,
            current_module: t.module.as_deref(),
            current_file: t.source_file.as_deref(),
            in_spec: false,
            in_ensures: false,
            in_fuzz: false,
        in_parallel_callback: false,
            in_test: true,
            in_defer: false,
            arena_depth: 0,
            scope_depth: 0,
            loop_depth: 0,
            break_depth: 0,
            block_id: test_block_id,
            moved_outer: None,
            loop_breaks: None,
            in_place_target: false,
            old_env: None,
        };
        let first_test_diag = diags.len();
        let returned = check_block(&t.body, &mut env, &test_ctx, &mut diags, &mut info);
        for diag in &mut diags[first_test_diag..] {
            if diag.code == "missing_capability" && diag.func == test_label {
                diag.hint = Some(test_capability_hint(&diag.message));
            }
        }
        check_unresolved_chans(&test_label, &mut diags, &mut info);
        if !returned {
            check_linear_consumed(&env, t.line, &test_ctx, &mut diags, &info);
        }
    }

    for fz in &prog.fuzzes {
        let fuzz_label = format!("fuzz \"{}\"", fz.name);
        let fuzz_needs: Vec<String> = vec!["io".into()];
        let mut env = VarEnv::new();
        for p in &fz.params {
            match p.ty {
                Type::Bool => {
                    if p.range.is_some() {
                        err(
                            &mut diags,
                            "invalid_fuzz_range",
                            p.line,
                            &fuzz_label,
                            format!("bool fuzz parameter `{}` cannot have an `in lo..hi` range", p.name),
                        );
                    }
                }
                Type::I64 | Type::I32 => match p.range {
                    Some((lo, hi)) => {
                        check_int_range(lo, &p.ty, p.line, &fuzz_label, &mut diags);
                        check_int_range(hi, &p.ty, p.line, &fuzz_label, &mut diags);
                        if lo > hi {
                            err(
                                &mut diags,
                                "invalid_fuzz_range",
                                p.line,
                                &fuzz_label,
                                format!("fuzz range lower bound {lo} exceeds upper bound {hi} for `{}`", p.name),
                            );
                        }
                    }
                    None => {
                        err(
                            &mut diags,
                            "missing_fuzz_range",
                            p.line,
                            &fuzz_label,
                            format!("integer fuzz parameter `{}` requires `in <lo>..<hi>`", p.name),
                        );
                    }
                },
                _ => {
                    err(
                        &mut diags,
                        "type_mismatch",
                        p.line,
                        &fuzz_label,
                        format!("fuzz parameter `{}` must be i64, i32, or bool, got {}", p.name, p.ty.display()),
                    );
                }
            }
            env.insert(
                p.name.clone(),
                VarState {
                    inferred_collection: None,
                    ty: p.ty.clone(),
                    owned: true,
                    mutable: false,
                    moved: false,
                    linear: false,
                    region: 0,
                    scope_depth: 0,
                    created_block_id: 0,
                    live_loop_depth: 0,
                deferred_moved: false,
                scoped: false,
                readonly: false,
                assigned_linear_depth: 0,
                    binding_id: info.alloc_binding_id(),
                },
            );
        }
        let fuzz_block_id = info.alloc_block_id();
        let fuzz_ctx = CheckCtx {
            needs: &fuzz_needs,
            ret_ty: &Type::Void,
            func: &fuzz_label,
            current_module: fz.module.as_deref(),
            current_file: fz.source_file.as_deref(),
            in_spec: false,
            in_ensures: false,
            in_fuzz: true,
            in_parallel_callback: false,
            in_test: false,
            in_defer: false,
            arena_depth: 0,
            scope_depth: 0,
            loop_depth: 0,
            break_depth: 0,
            block_id: fuzz_block_id,
            moved_outer: None,
            loop_breaks: None,
            in_place_target: false,
            old_env: None,
        };
        let returned = check_block(&fz.body, &mut env, &fuzz_ctx, &mut diags, &mut info);
        check_unresolved_chans(&fuzz_label, &mut diags, &mut info);
        if !returned {
            check_linear_consumed(&env, fz.line, &fuzz_ctx, &mut diags, &info);
        }
    }

    let mut steps = 0usize;
    while (!info.mono.pending_funcs.is_empty() || !info.mono.pending_methods.is_empty()) && steps < 512 {
        steps += 1;
        while let Some(fname) = info.mono.pending_funcs.pop_front() {
            if !info.mono.checked_funcs.insert(fname.clone()) {
                continue;
            }
            if let Some(f) = info.mono.concrete_funcs.get_arc(&fname) {
                check_func_def(&f, &f.name, false, &mut diags, &mut info);
            }
        }
        while let Some((sname, mname)) = info.mono.pending_methods.pop_front() {
            if !info.mono.checked_methods.insert((sname.clone(), mname.clone())) {
                continue;
            }
            if let Some((m, _)) = info.mono.concrete_methods.get(&(sname.clone(), mname.clone())).cloned() {
                let label = info.info.source_labels.get(&format!("{sname}__{mname}")).cloned().unwrap_or_else(|| format!("{sname}.{mname}"));
                let base_struct = info
                    .mono
                    .reverse_struct
                    .get(&sname)
                    .map(|(b, _)| b.clone())
                    .unwrap_or_else(|| sname.clone());
                let is_trait_impl = info.trait_impl_methods.contains(&(sname.clone(), mname.clone()))
                    || info.trait_impl_methods.contains(&(base_struct, mname.clone()));
                check_func_def(&m, &label, is_trait_impl, &mut diags, &mut info);
            }
        }
    }

    let concrete_struct_names: Vec<String> = info.mono.concrete_struct_order.clone();
    for sname in &concrete_struct_names {
        if let Some(sd) = info.mono.concrete_structs.get(sname).cloned() {
            check_struct_json_attrs(&sd, &mut diags, &mut info);
            if !sd.invariants.is_empty() {
                check_struct_invariants(&sd, &mut diags, &mut info);
            }
        }
    }

    for ed in &prepared.enums {
        check_enum_json_attr(ed, &mut diags);
    }

    let mut concrete_prog = info
        .mono
        .build_concrete_program(&prepared, &info.info.struct_targets, &info.info.call_targets);
    check_recursive_struct_invariants(
        &concrete_struct_names,
        &info.mono.concrete_structs,
        &info.mono.concrete_enums,
        &concrete_prog.funcs,
        &concrete_prog.impls,
        &info.info,
        &mut diags,
    );
    for sd in &concrete_prog.structs {
        for field in &sd.fields {
            info.resolve_ty(&field.ty, sd.line, &sd.name, &mut diags);
        }
    }
    for ed in &concrete_prog.enums {
        for v in &ed.variants {
            for ft in &v.fields {
                info.resolve_ty(ft, ed.line, &ed.name, &mut diags);
            }
        }
    }
    for (use_id, origin) in info.collection_origins {
        info.info.set(use_id, info.info.expr_type(origin).clone());
    }
    for sd in &concrete_prog.structs {
        if sd.value {
            let ty = Type::Struct(sd.name.clone());
            if let Err(code) = inline_layout(&ty, &info.mono.concrete_structs, &mut HashSet::new()) {
                err(&mut diags, code, sd.line, &sd.name, format!("value struct `{}` has no valid inline layout", sd.name));
            }
        }
    }
    info.info.uses_systems = info.systems.enabled();
    check_value_cycles(&concrete_prog, &mut diags);
    let executable = if diags.is_empty() {
        info.systems.elaborate(&mut concrete_prog, &mut info.info, &mut diags)
    } else {
        concrete_prog.funcs.len()
    };
    if !info.systems.enabled() || diags.is_empty() {
        suspend::check_suspend_in_lock(&concrete_prog, &info.info, &mut diags);
        info.info.arg_mutations = alias::check_mut_aliases(&concrete_prog, &info.info, &mut diags);
    }
    concrete_prog.funcs.truncate(executable);
    for diagnostic in &mut diags {
        display_diagnostic_names(&mut diagnostic.func);
        display_diagnostic_names(&mut diagnostic.message);
        if let Some(hint) = &mut diagnostic.hint {
            display_diagnostic_names(hint);
        }
    }
    (diags, info.info, concrete_prog)
}

const INLINE_LIMIT: usize = 65_536;

fn inline_layout(
    ty: &Type,
    structs: &HashMap<String, Arc<StructDef>>,
    active: &mut HashSet<String>,
) -> Result<(usize, usize), &'static str> {
    if ty.is_numeric() || *ty == Type::Bool {
        let size = ty.elem_byte_size();
        return Ok((size, size));
    }
    match ty {
        Type::Array(element, n) => {
            if !(1..=INLINE_LIMIT).contains(n) {
                return Err("invalid_array_length");
            }
            let (size, alignment) = inline_layout(element, structs, active)?;
            let size = size * n;
            if size > INLINE_LIMIT {
                return Err("invalid_array_length");
            }
            Ok((size, alignment))
        }
        Type::Struct(name) => {
            let Some(sd) = structs.get(name).filter(|sd| sd.value && !sd.linear) else {
                return Err("invalid_value_layout");
            };
            if !active.insert(name.clone()) {
                return Err("invalid_value_layout");
            }
            let mut offset = 0usize;
            let mut alignment = 1usize;
            for field in &sd.fields {
                let (size, align) = inline_layout(&field.ty, structs, active)?;
                offset = offset.next_multiple_of(align) + size;
                alignment = alignment.max(align);
                if offset > INLINE_LIMIT {
                    return Err("invalid_value_layout");
                }
            }
            active.remove(name);
            let size = offset.max(1).next_multiple_of(alignment);
            if size > INLINE_LIMIT {
                return Err("invalid_value_layout");
            }
            Ok((size, alignment))
        }
        _ => Err("invalid_value_layout"),
    }
}

fn check_array_types(ty: &Type, structs: &HashMap<String, Arc<StructDef>>, line: usize, func: &str, diags: &mut Vec<Diagnostic>) {
    match ty {
        Type::Array(_, _) => {
            if let Err(code) = inline_layout(ty, structs, &mut HashSet::new()) {
                err(diags, code, line, func, format!("{} has no valid inline array layout", ty.display()));
            }
        }
        Type::List(t) | Type::Option(t) | Type::Chan(t) | Type::Mutex(t) | Type::Pool(t)
        | Type::Table(t) | Type::Set(t) | Type::Idx(t) | Type::Id(t) => check_array_types(t, structs, line, func, diags),
        Type::Map(k, v) | Type::Result(k, v) => {
            check_array_types(k, structs, line, func, diags);
            check_array_types(v, structs, line, func, diags);
        }
        Type::Tuple(ts) | Type::Generic(_, ts) => {
            for t in ts {
                check_array_types(t, structs, line, func, diags);
            }
        }
        _ => {}
    }
}

fn collect_struct_deps<'a>(ty: &'a Type, out: &mut Vec<&'a str>) {
    match ty {
        Type::Struct(name) => out.push(name.as_str()),
        Type::Array(t, _) => collect_struct_deps(t, out),
        Type::Tuple(elems) => {
            for t in elems {
                collect_struct_deps(t, out);
            }
        }
        _ => {}
    }
}

fn check_value_cycles(prog: &Program, diags: &mut Vec<Diagnostic>) {
    let n = prog.structs.len();
    let mut idx_by_name: HashMap<&str, usize> = HashMap::with_capacity(n);
    for (i, sd) in prog.structs.iter().enumerate() {
        idx_by_name.entry(sd.name.as_str()).or_insert(i);
    }
    let mut pending = vec![0usize; n];
    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut complete = vec![false; n];
    let mut wl: Vec<usize> = Vec::new();
    for (i, sd) in prog.structs.iter().enumerate() {
        let mut deps = Vec::new();
        for field in &sd.fields {
            collect_struct_deps(&field.ty, &mut deps);
        }
        let mut unique_deps: HashSet<usize> = HashSet::new();
        let mut has_unknown = false;
        for dep_name in deps {
            if let Some(&dep_idx) = idx_by_name.get(dep_name) {
                if unique_deps.insert(dep_idx) {
                    dependents[dep_idx].push(i);
                }
            } else {
                has_unknown = true;
            }
        }
        if !has_unknown {
            pending[i] = unique_deps.len();
            if pending[i] == 0 {
                complete[i] = true;
                wl.push(i);
            }
        } else {
            pending[i] = usize::MAX;
        }
    }
    while let Some(done) = wl.pop() {
        for &parent in &dependents[done] {
            if !complete[parent] && pending[parent] > 0 && pending[parent] != usize::MAX {
                pending[parent] -= 1;
                if pending[parent] == 0 {
                    complete[parent] = true;
                    wl.push(parent);
                }
            }
        }
    }
    if let Some((i, sd)) = prog.structs.iter().enumerate().find(|(i, _)| !complete[*i]) {
        let _ = i;
        if diags.is_empty() {
            err(diags, "recursive_layout", sd.line, &sd.name,
                format!("struct `{}` contains a recursive value with no finite size", sd.name));
        }
    }
}

fn check_struct_invariants(
    sd: &StructDef,
    diags: &mut Vec<Diagnostic>,
    info: &mut CheckInfo,
) {
    let mut env = VarEnv::new();
    for fd in &sd.fields {
        let fty = info.resolve_ty(&fd.ty, fd.line, &sd.name, diags);
        env.insert(
            fd.name.clone(),
            VarState {
                inferred_collection: None,
                ty: fty,
                owned: false,
                mutable: false,
                moved: false,
                linear: false,
                region: 0,
                scope_depth: 0,
                created_block_id: 0,
                live_loop_depth: 0,
                deferred_moved: false,
                scoped: false,
                readonly: false,
                assigned_linear_depth: 0,
                binding_id: info.alloc_binding_id(),
            },
        );
    }
    if !env.contains_key("self") {
        env.insert(
            "self".into(),
            VarState {
                inferred_collection: None,
                ty: Type::Struct(sd.name.clone()),
                owned: false,
                mutable: false,
                moved: false,
                linear: false,
                region: 0,
                scope_depth: 0,
                created_block_id: 0,
                live_loop_depth: 0,
                deferred_moved: false,
                scoped: false,
                readonly: false,
                assigned_linear_depth: 0,
                binding_id: info.alloc_binding_id(),
            },
        );
    }
    let inv_ctx = CheckCtx {
        needs: &[],
        ret_ty: &Type::Void,
        func: &sd.name,
        current_module: sd.module.as_deref(),
        current_file: None,
        in_spec: true,
        in_ensures: false,
        in_fuzz: false,
        in_parallel_callback: false,
        in_test: false,
        in_defer: false,
        arena_depth: 0,
        scope_depth: 0,
        loop_depth: 0,
        break_depth: 0,
        block_id: 0,
        moved_outer: None,
            loop_breaks: None,
            in_place_target: false,
            old_env: None,
    };
    for inv in &sd.invariants {
        let (ty, _) = check_expr(inv, Some(&Type::Bool), &mut env, &inv_ctx, diags, info);
        if !ty.matches(&Type::Bool) {
            err(
                diags,
                "type_mismatch",
                inv.line,
                &sd.name,
                format!("struct invariant clause must be bool, got {}", ty.display()),
            );
        }
    }
}

fn collect_inv_deps_in_stmts(stmts: &[Stmt], type_info: &TypeInfo, out_structs: &mut Vec<String>, out_calls: &mut Vec<String>) {
    for stmt in stmts {
        match &stmt.kind {
            StmtKind::Let(_, _, _, e)
            | StmtKind::LetTuple(_, _, e)
            | StmtKind::ScopedLet(_, _, _, e)
            | StmtKind::Assign(_, e)
            | StmtKind::Expr(e)
            | StmtKind::Assert(e) => collect_inv_deps_in_expr(e, type_info, out_structs, out_calls),
            StmtKind::FieldAssign(b, _, r) => {
                collect_inv_deps_in_expr(b, type_info, out_structs, out_calls);
                collect_inv_deps_in_expr(r, type_info, out_structs, out_calls);
            }
            StmtKind::IndexAssign(b, i, r) => {
                collect_inv_deps_in_expr(b, type_info, out_structs, out_calls);
                collect_inv_deps_in_expr(i, type_info, out_structs, out_calls);
                collect_inv_deps_in_expr(r, type_info, out_structs, out_calls);
            }
            StmtKind::CompoundAssign(t, _, r) => {
                match t {
                    CompoundTarget::Var(_) => {}
                    CompoundTarget::Field(b, _) => collect_inv_deps_in_expr(b, type_info, out_structs, out_calls),
                    CompoundTarget::Index(b, i) => {
                        collect_inv_deps_in_expr(b, type_info, out_structs, out_calls);
                        collect_inv_deps_in_expr(i, type_info, out_structs, out_calls);
                    }
                }
                collect_inv_deps_in_expr(r, type_info, out_structs, out_calls);
            }
            StmtKind::Return(opt) => {
                if let Some(e) = opt {
                    collect_inv_deps_in_expr(e, type_info, out_structs, out_calls);
                }
            }
            StmtKind::If(c, t, e) => {
                collect_inv_deps_in_expr(c, type_info, out_structs, out_calls);
                collect_inv_deps_in_stmts(t, type_info, out_structs, out_calls);
                collect_inv_deps_in_stmts(e, type_info, out_structs, out_calls);
            }
            StmtKind::While(c, invs, b) => {
                collect_inv_deps_in_expr(c, type_info, out_structs, out_calls);
                for inv in invs {
                    collect_inv_deps_in_expr(inv, type_info, out_structs, out_calls);
                }
                collect_inv_deps_in_stmts(b, type_info, out_structs, out_calls);
            }
            StmtKind::WhileLet { expr, body, .. } => {
                collect_inv_deps_in_expr(expr, type_info, out_structs, out_calls);
                collect_inv_deps_in_stmts(body, type_info, out_structs, out_calls);
            }
            StmtKind::For(_, it, invs, b) => {
                collect_inv_deps_in_expr(it, type_info, out_structs, out_calls);
                for inv in invs {
                    collect_inv_deps_in_expr(inv, type_info, out_structs, out_calls);
                }
                collect_inv_deps_in_stmts(b, type_info, out_structs, out_calls);
            }
            StmtKind::ForRange(_, s, e, _, invs, b) => {
                collect_inv_deps_in_expr(s, type_info, out_structs, out_calls);
                collect_inv_deps_in_expr(e, type_info, out_structs, out_calls);
                for inv in invs {
                    collect_inv_deps_in_expr(inv, type_info, out_structs, out_calls);
                }
                collect_inv_deps_in_stmts(b, type_info, out_structs, out_calls);
            }
            StmtKind::Match(s, arms) => {
                collect_inv_deps_in_expr(s, type_info, out_structs, out_calls);
                for arm in arms {
                    collect_inv_deps_in_stmts(&arm.body, type_info, out_structs, out_calls);
                }
            }
            StmtKind::Handle(_, provider, body) => {
                collect_inv_deps_in_expr(provider, type_info, out_structs, out_calls);
                collect_inv_deps_in_stmts(body, type_info, out_structs, out_calls);
            }
            StmtKind::Arena(b) | StmtKind::Scope(b) | StmtKind::Defer(b) | StmtKind::Block(b) => {
                collect_inv_deps_in_stmts(b, type_info, out_structs, out_calls);
            }
            StmtKind::Lock { mutex, body, .. } => {
                collect_inv_deps_in_expr(mutex, type_info, out_structs, out_calls);
                collect_inv_deps_in_stmts(body, type_info, out_structs, out_calls);
            }
            StmtKind::Spawn(fname, args) => {
                out_calls.push(fname.clone());
                for a in args {
                    collect_inv_deps_in_expr(&a.expr, type_info, out_structs, out_calls);
                }
            }
            StmtKind::Break | StmtKind::Continue => {}
        }
    }
}

fn collect_inv_deps_in_expr(expr: &Expr, type_info: &TypeInfo, out_structs: &mut Vec<String>, out_calls: &mut Vec<String>) {
    match &expr.kind {
        ExprKind::StructLit(name, _, fields) => {
            if let Some(target) = type_info.struct_targets.get(&expr.id) {
                out_structs.push(target.clone());
            } else if let Type::Struct(resolved) = type_info.expr_type(expr.id) {
                out_structs.push(resolved.clone());
            } else {
                out_structs.push(name.clone());
            }
            for (_, v) in fields {
                collect_inv_deps_in_expr(v, type_info, out_structs, out_calls);
            }
        }
        ExprKind::Unary(_, i) | ExprKind::Field(i, _) | ExprKind::Old(i) | ExprKind::Try(i) => {
            collect_inv_deps_in_expr(i, type_info, out_structs, out_calls);
        }
        ExprKind::Binary(_, l, r) | ExprKind::Index(l, r) => {
            collect_inv_deps_in_expr(l, type_info, out_structs, out_calls);
            collect_inv_deps_in_expr(r, type_info, out_structs, out_calls);
        }
        ExprKind::Pipe(l, r) => {
            if let Some(target) = type_info.call_targets.get(&expr.id) {
                out_calls.push(target.clone());
            }
            if let Some(mres) = type_info.method_targets.get(&expr.id) {
                out_calls.push(mres.func_name.clone());
            }
            collect_inv_deps_in_expr(l, type_info, out_structs, out_calls);
            collect_inv_deps_in_expr(r, type_info, out_structs, out_calls);
        }
        ExprKind::Slice(b, s, e) => {
            collect_inv_deps_in_expr(b, type_info, out_structs, out_calls);
            if let Some(se) = s {
                collect_inv_deps_in_expr(se, type_info, out_structs, out_calls);
            }
            if let Some(ee) = e {
                collect_inv_deps_in_expr(ee, type_info, out_structs, out_calls);
            }
        }
        ExprKind::ListLit(items, _) | ExprKind::TupleLit(items) => {
            for item in items {
                collect_inv_deps_in_expr(item, type_info, out_structs, out_calls);
            }
        }
        ExprKind::MapLit(entries) => {
            for (k, v) in entries {
                collect_inv_deps_in_expr(k, type_info, out_structs, out_calls);
                collect_inv_deps_in_expr(v, type_info, out_structs, out_calls);
            }
        }
        ExprKind::Call(fname, _, args) => {
            if let Some(target) = type_info.call_targets.get(&expr.id) {
                out_calls.push(target.clone());
            } else {
                out_calls.push(fname.clone());
            }
            for a in args {
                collect_inv_deps_in_expr(&a.expr, type_info, out_structs, out_calls);
            }
        }
        ExprKind::MethodCall(b, _, args) => {
            if let Some(mres) = type_info.method_targets.get(&expr.id) {
                out_calls.push(mres.func_name.clone());
            }
            collect_inv_deps_in_expr(b, type_info, out_structs, out_calls);
            for a in args {
                collect_inv_deps_in_expr(&a.expr, type_info, out_structs, out_calls);
            }
        }
        ExprKind::Interp(parts) => {
            for p in parts {
                if let InterpPart::Expr(e) = p {
                    collect_inv_deps_in_expr(e, type_info, out_structs, out_calls);
                }
            }
        }
        ExprKind::If(c, t, e) => {
            collect_inv_deps_in_expr(c, type_info, out_structs, out_calls);
            collect_inv_deps_in_expr(t, type_info, out_structs, out_calls);
            if let Some(el) = e {
                collect_inv_deps_in_expr(el, type_info, out_structs, out_calls);
            }
        }
        ExprKind::Match(s, arms) => {
            collect_inv_deps_in_expr(s, type_info, out_structs, out_calls);
            for arm in arms {
                collect_inv_deps_in_stmts(&arm.stmts, type_info, out_structs, out_calls);
                if let Some(v) = &arm.value {
                    collect_inv_deps_in_expr(v, type_info, out_structs, out_calls);
                }
            }
        }
        ExprKind::Lock { mutex, stmts, value, .. } => {
            collect_inv_deps_in_expr(mutex, type_info, out_structs, out_calls);
            collect_inv_deps_in_stmts(stmts, type_info, out_structs, out_calls);
            if let Some(v) = value {
                collect_inv_deps_in_expr(v, type_info, out_structs, out_calls);
            }
        }
        ExprKind::Lambda(_, body) => {
            collect_inv_deps_in_expr(body, type_info, out_structs, out_calls);
        }
        ExprKind::Quantifier { start, end, body, .. } => {
            collect_inv_deps_in_expr(start, type_info, out_structs, out_calls);
            collect_inv_deps_in_expr(end, type_info, out_structs, out_calls);
            collect_inv_deps_in_expr(body, type_info, out_structs, out_calls);
        }
        ExprKind::Var(_) => {
            if let Some(target) = type_info.call_targets.get(&expr.id) {
                out_calls.push(target.clone());
            }
        }
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::RawStr(_, _)
        | ExprKind::TypeRef(_, _) => {}
    }
}

fn collect_structs_in_type(
    ty: &Type,
    structs: &HashMap<String, Arc<StructDef>>,
    enums: &HashMap<String, Arc<EnumDef>>,
    seen: &mut HashSet<String>,
    out: &mut Vec<String>,
) {
    match ty {
        Type::Struct(name) => {
            if seen.insert(format!("S:{name}")) {
                if let Some(sd) = structs.get(name) {
                    if !sd.invariants.is_empty() {
                        out.push(name.clone());
                    }
                    for f in &sd.fields {
                        collect_structs_in_type(&f.ty, structs, enums, seen, out);
                    }
                }
            }
        }
        Type::Enum(name) => {
            if seen.insert(format!("E:{name}")) {
                if let Some(ed) = enums.get(name) {
                    for v in &ed.variants {
                        for fty in &v.fields {
                            collect_structs_in_type(fty, structs, enums, seen, out);
                        }
                    }
                }
            }
        }
        Type::List(inner) | Type::Option(inner) | Type::Set(inner) | Type::Table(inner) | Type::Mutex(inner) | Type::Chan(inner) | Type::Pool(inner) => {
            collect_structs_in_type(inner, structs, enums, seen, out);
        }
        Type::Result(a, b) | Type::Map(a, b) => {
            collect_structs_in_type(a, structs, enums, seen, out);
            collect_structs_in_type(b, structs, enums, seen, out);
        }
        Type::Tuple(elems) => {
            for e in elems {
                collect_structs_in_type(e, structs, enums, seen, out);
            }
        }
        _ => {}
    }
}

fn check_recursive_struct_invariants(
    order: &[String],
    structs: &HashMap<String, Arc<StructDef>>,
    enums: &HashMap<String, Arc<EnumDef>>,
    functions: &[FuncDef],
    impls: &[ImplDef],
    type_info: &TypeInfo,
    diags: &mut Vec<Diagnostic>,
) {
    if !order
        .iter()
        .any(|s| structs.get(s).is_some_and(|sd| !sd.invariants.is_empty()))
    {
        return;
    }
    let mut fn_structs: HashMap<String, Vec<String>> = HashMap::new();
    let mut fn_calls: HashMap<String, Vec<String>> = HashMap::new();
    let mut record_fn = |fname: String, f: &FuncDef| {
        let mut s_deps = Vec::new();
        let mut c_deps = Vec::new();
        let mut seen_t = HashSet::new();
        for p in &f.params {
            collect_structs_in_type(&p.ty, structs, enums, &mut seen_t, &mut s_deps);
        }
        collect_structs_in_type(&f.ret, structs, enums, &mut seen_t, &mut s_deps);
        for req in &f.requires {
            collect_inv_deps_in_expr(req, type_info, &mut s_deps, &mut c_deps);
        }
        collect_inv_deps_in_stmts(&f.body, type_info, &mut s_deps, &mut c_deps);
        fn_structs.insert(fname.clone(), s_deps);
        fn_calls.insert(fname, c_deps);
    };
    for f in functions {
        record_fn(f.name.clone(), f);
    }
    for imp in impls {
        for m in &imp.methods {
            record_fn(format!("{}__{}", imp.struct_name, m.name), m);
        }
    }

    let mut edges: HashMap<String, Vec<String>> = HashMap::new();
    for sname in order {
        if let Some(sd) = structs.get(sname) {
            if sd.invariants.is_empty() {
                continue;
            }
            let mut s_deps = Vec::new();
            let mut c_stack = Vec::new();
            for inv in &sd.invariants {
                collect_inv_deps_in_expr(inv, type_info, &mut s_deps, &mut c_stack);
            }
            let mut seen_fns = HashSet::new();
            while let Some(fname) = c_stack.pop() {
                if !seen_fns.insert(fname.clone()) {
                    continue;
                }
                if let Some(fs) = fn_structs.get(&fname) {
                    s_deps.extend(fs.iter().cloned());
                }
                if let Some(fc) = fn_calls.get(&fname) {
                    c_stack.extend(fc.iter().cloned());
                }
            }
            edges.insert(sname.clone(), s_deps);
        }
    }
    for sname in order {
        let Some(sd) = structs.get(sname) else { continue };
        if sd.invariants.is_empty() {
            continue;
        }
        let mut visited = HashSet::new();
        let mut stack: Vec<String> = edges.get(sname).cloned().unwrap_or_default();
        let mut cyclic = false;
        while let Some(cur) = stack.pop() {
            if cur == *sname {
                cyclic = true;
                break;
            }
            if visited.insert(cur.clone()) {
                if let Some(nexts) = edges.get(&cur) {
                    stack.extend(nexts.iter().cloned());
                }
            }
        }
        if cyclic {
            err(
                diags,
                "recursive_invariant",
                sd.invariants[0].line,
                &sd.name,
                format!("struct `{}` invariant recursively invokes `{}`", sd.name, sd.name),
            );
        }
    }
}

fn check_func_def(
    f: &FuncDef,
    label: &str,
    is_trait_impl: bool,
    diags: &mut Vec<Diagnostic>,
    info: &mut CheckInfo,
) {
    let drop_label;
    let label = if let Some(target) = &f.drop_target {
        drop_label = format!("drop {}", target.display());
        drop_label.as_str()
    } else {
        label
    };
    if f.extern_c.is_some() {
        for p in &f.params {
            let pty = info.resolve_ty(&p.ty, f.line, label, diags);
            if p.is_mut || p.is_move || p.access != ParamAccess::Legacy {
                err(
                    diags,
                    "ffi_unsupported_type",
                    f.line,
                    label,
                    format!("`extern \"C\"` parameter `{}` cannot be `mut` or `move`", p.name),
                );
            }
            if !is_ffi_param_type(&pty) {
                err(
                    diags,
                    "ffi_unsupported_type",
                    f.line,
                    label,
                    format!("unsupported `extern \"C\"` parameter type `{}` for `{}`", pty.display(), p.name),
                );
            }
        }
        let ret_ty = info.resolve_ty(&f.ret, f.line, label, diags);
        if !is_ffi_ret_type(&ret_ty) {
            err(
                diags,
                "ffi_unsupported_type",
                f.line,
                label,
                format!("unsupported `extern \"C\"` return type `{}`", ret_ty.display()),
            );
        }
        return;
    }

    let mut env = VarEnv::new();
    let mut seen_params: HashSet<&str> = HashSet::new();
    for p in &f.params {
        let pty = info.resolve_ty(&p.ty, f.line, label, diags);
        if p.access != ParamAccess::Legacy && p.access != ParamAccess::NoaliasMut && (p.is_mut || p.is_move) {
            err(diags, "readonly_mutation", f.line, label, format!("readonly parameter `{}` cannot take mutable access or ownership", p.name));
        }
        let linear = is_linear(&pty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props);
        if linear && !p.is_move && !p.is_mut {
            err(
                diags,
                "linear_param_needs_move",
                f.line,
                label,
                format!("linear type {} parameter `{}` must be marked `move`", pty.display(), p.name),
            );
        }
        if p.name == "_" {
            if linear && p.is_move {
                linear_error(
                    diags,
                    f.line,
                    label,
                    f.module.as_deref(),
                    &pty,
                    info,
                    format!("cannot discard linear parameter ({}) with `_`", pty.display()),
                );
            }
            continue;
        }
        if !seen_params.insert(p.name.as_str()) {
            err(
                diags,
                "duplicate_binding",
                f.line,
                label,
                format!("duplicate parameter `{}`", p.name),
            );
            continue;
        }
        env.insert(
            p.name.clone(),
            VarState {
                inferred_collection: None,
                ty: pty,
                owned: p.is_move,
                mutable: p.is_move || p.is_mut || p.access == ParamAccess::NoaliasMut,
                moved: false,
                linear: linear && p.is_move,
                region: 0,
                scope_depth: 0,
                created_block_id: 0,
                live_loop_depth: 0,
                deferred_moved: false,
                scoped: false,
        readonly: matches!(p.access, ParamAccess::Readonly | ParamAccess::NoaliasReadonly),
                assigned_linear_depth: 0,
                binding_id: info.alloc_binding_id(),
            },
        );
    }

    let ret_ty = info.resolve_ty(&f.ret, f.line, label, diags);
    let entry_params = env.clone();
    let mut spec_env = env.clone();
    let req_ctx = CheckCtx {
        needs: &f.needs,
        ret_ty: &ret_ty,
        func: label,
        current_module: f.module.as_deref(),
        current_file: f.source_file.as_deref(),
        in_spec: true,
        in_ensures: false,
        in_fuzz: false,
        in_parallel_callback: false,
        in_test: false,
        in_defer: false,
        arena_depth: 0,
        scope_depth: 0,
        loop_depth: 0,
        break_depth: 0,
        block_id: 0,
        moved_outer: None,
            loop_breaks: None,
            in_place_target: false,
            old_env: Some(&entry_params),
    };
    for req in &f.requires {
        let (ty, _) = check_expr(req, Some(&Type::Bool), &mut spec_env, &req_ctx, diags, info);
        if !ty.matches(&Type::Bool) {
            err(diags, "type_mismatch", req.line, label, format!("requires clause must be bool, got {}", ty.display()));
        }
    }
    spec_env.insert(
        "result".into(),
        VarState {
            inferred_collection: None,
            ty: ret_ty.clone(),
            owned: true,
            mutable: false,
            moved: false,
            linear: false,
            region: 0,
            scope_depth: 0,
            created_block_id: 0,
            live_loop_depth: 0,
                deferred_moved: false,
                scoped: false,
                readonly: false,
                assigned_linear_depth: 0,
            binding_id: info.alloc_binding_id(),
        },
    );
    let ens_ctx = CheckCtx { in_ensures: true, ..req_ctx };
    for ens in &f.ensures {
        let (ty, _) = check_expr(ens, Some(&Type::Bool), &mut spec_env, &ens_ctx, diags, info);
        if !ty.matches(&Type::Bool) {
            err(diags, "type_mismatch", ens.line, label, format!("ensures clause must be bool, got {}", ty.display()));
        }
    }

    let body_block_id = info.alloc_block_id();
    let body_ctx = CheckCtx {
        needs: &f.needs,
        ret_ty: &ret_ty,
        func: label,
        current_module: f.module.as_deref(),
        current_file: f.source_file.as_deref(),
        in_spec: false,
        in_ensures: false,
        in_fuzz: false,
        in_parallel_callback: false,
        in_test: false,
        in_defer: false,
        arena_depth: 0,
        scope_depth: 0,
        loop_depth: 0,
        break_depth: 0,
        block_id: body_block_id,
        moved_outer: None,
            loop_breaks: None,
            in_place_target: false,
            old_env: Some(&entry_params),
    };
    info.used_caps.clear();
    let returned = check_block(&f.body, &mut env, &body_ctx, diags, info);
    debug_assert_eq!(env.tx_depth, 0);
    check_unresolved_chans(label, diags, info);
    if !is_trait_impl
        && !f.source_file.as_deref().is_some_and(|s| s.starts_with("std/"))
        && !f.needs.is_empty()
    {
        let display_fn = demangle_module_name(label);
        let mut seen_caps = HashSet::new();
        for cap in &f.needs {
            if seen_caps.insert(cap.as_str()) && !info.used_caps.contains(cap.as_str()) {
                let message = format!("function '{display_fn}' declares unused capability '{cap}'");
                let already = info
                    .info
                    .warnings
                    .iter()
                    .any(|w| w.code == "unused_need" && w.line == f.line && w.message == message);
                if !already {
                    let hint = diagnostic_hint("unused_need", &message);
                    info.info.warnings.push(Diagnostic {
                        code: "unused_need",
                        line: f.line,
                        func: display_fn.to_string(),
                        message,
                        hint,
                    });
                }
            }
        }
    }
    if !returned {
        check_linear_consumed(&env, f.line, &body_ctx, diags, info);
        if ret_ty != Type::Void {
            err(diags, "missing_return", f.line, label, format!("function `{label}` must return {}", ret_ty.display()));
        }
    }
}

fn check_unresolved_chans(label: &str, diags: &mut Vec<Diagnostic>, info: &mut CheckInfo) {
    let chans = std::mem::take(&mut info.unresolved_chans);
    for (id, line) in chans {
        if matches!(info.info.expr_type(id), Type::Chan(inner) if **inner == Type::Unknown) {
            err(
                diags,
                "type_inference",
                line,
                label,
                "cannot infer channel element type; annotate with `let ch: Channel<T> = chan(...)` or use in a typed context",
            );
        }
    }
}

fn check_enum_json_attr(ed: &EnumDef, diags: &mut Vec<Diagnostic>) {
    let Some(case) = ed.json_case else {
        return;
    };
    let line = ed.json_attr_line.unwrap_or(ed.line);
    if ed.variants.iter().any(|v| !v.fields.is_empty()) {
        err(
            diags,
            "type_mismatch",
            line,
            &ed.name,
            format!("`@json(...)` is only supported on unit enums; enum `{}` has payload variants", ed.name),
        );
        return;
    }
    let mut seen: HashMap<String, String> = HashMap::new();
    for v in &ed.variants {
        let wire = case.format_variant(&v.name);
        if let Some(prev) = seen.insert(wire.clone(), v.name.clone()) {
            err(
                diags,
                "type_mismatch",
                v.line,
                &ed.name,
                format!(
                    "enum `{}` variants `{prev}` and `{}` map to the same JSON string `\"{wire}\"`",
                    ed.name, v.name
                ),
            );
        }
    }
}

fn validate_json_default_expr(
    expr: &Expr,
    ty: &Type,
    enums: &HashMap<String, Arc<EnumDef>>,
) -> Result<(), String> {
    match &expr.kind {
        ExprKind::Int(_) => Ok(()),
        ExprKind::Float(_) => Ok(()),
        ExprKind::Bool(_) => Ok(()),
        ExprKind::Str(_) | ExprKind::RawStr(_, _) => Ok(()),
        ExprKind::Unary(UnOp::Neg, inner) => match &inner.kind {
            ExprKind::Int(_) | ExprKind::Float(_) => Ok(()),
            _ => Err("`@json` default must be a constant literal, unit enum variant, list/map literal, or Option wrapper".into()),
        },
        ExprKind::Field(base, vname) => {
            if let ExprKind::Var(ename) = &base.kind {
                if let Some(ed) = enums.get(ename.as_str()) {
                    if let Some(v) = ed.variants.iter().find(|v| v.name == *vname) {
                        if v.fields.is_empty() {
                            return Ok(());
                        }
                        return Err(format!("`@json` default enum variant `{ename}.{vname}` cannot have payload fields"));
                    }
                }
            }
            Err("`@json` default must be a constant literal, unit enum variant, list/map literal, or Option wrapper".into())
        }
        ExprKind::Var(name) => {
            if name == "None" {
                return Ok(());
            }
            if let Type::Enum(ename) = ty {
                if let Some(ed) = enums.get(ename.as_str()) {
                    if let Some(v) = ed.variants.iter().find(|v| v.name == *name) {
                        if v.fields.is_empty() {
                            return Ok(());
                        }
                    }
                }
            }
            Err("`@json` default must be a constant literal, unit enum variant, list/map literal, or Option wrapper".into())
        }
        ExprKind::Call(name, _, args) if name == "Some" && args.len() == 1 => {
            if let Type::Option(inner) = ty {
                validate_json_default_expr(&args[0].expr, inner, enums)
            } else {
                Ok(())
            }
        }
        ExprKind::ListLit(items, _) => {
            if let Type::List(inner) = ty {
                for item in items {
                    validate_json_default_expr(item, inner, enums)?;
                }
            }
            Ok(())
        }
        ExprKind::MapLit(entries) => {
            if let Type::Map(_, vty) = ty {
                for (k, v) in entries {
                    if !matches!(&k.kind, ExprKind::Str(_) | ExprKind::RawStr(_, _)) {
                        return Err("`@json` default map keys must be string literals".into());
                    }
                    validate_json_default_expr(v, vty, enums)?;
                }
            }
            Ok(())
        }
        _ => Err("`@json` default must be a constant literal, unit enum variant, list/map literal, or Option wrapper".into()),
    }
}

fn check_struct_json_attrs(
    sd: &StructDef,
    diags: &mut Vec<Diagnostic>,
    info: &mut CheckInfo,
) {
    let has_any = sd.fields.iter().any(|f| f.json.is_some());
    if !has_any {
        return;
    }
    let mut wire_seen: HashMap<String, String> = HashMap::new();
    let mut empty_env = VarEnv::new();
    let def_ctx = CheckCtx {
        needs: &[],
        ret_ty: &Type::Void,
        func: &sd.name,
        current_module: sd.module.as_deref(),
        current_file: None,
        in_spec: false,
        in_ensures: false,
        in_fuzz: false,
        in_parallel_callback: false,
        in_test: false,
        in_defer: false,
        arena_depth: 0,
        scope_depth: 0,
        loop_depth: 0,
        break_depth: 0,
        block_id: 0,
        moved_outer: None,
            loop_breaks: None,
            in_place_target: false,
            old_env: None,
    };
    for fd in &sd.fields {
        let wire = fd
            .json
            .as_ref()
            .and_then(|j| j.rename.as_deref())
            .unwrap_or(&fd.name)
            .to_string();
        if let Some(prev) = wire_seen.insert(wire.clone(), fd.name.clone()) {
            let line = fd.json.as_ref().map(|j| j.line).unwrap_or(fd.line);
            err(
                diags,
                "type_mismatch",
                line,
                &sd.name,
                format!(
                    "struct `{}` fields `{prev}` and `{}` map to duplicate JSON key `\"{wire}\"`",
                    sd.name, fd.name
                ),
            );
        }
        let Some(ref ja) = fd.json else {
            continue;
        };
        let Some(ref def_expr) = ja.default else {
            continue;
        };
        let fty = info.resolve_ty(&fd.ty, fd.line, &sd.name, diags);
        let (dt, _) = check_expr(def_expr, Some(&fty), &mut empty_env, &def_ctx, diags, info);
        if dt != Type::Unknown && fty != Type::Unknown && !dt.matches(&fty) {
            err(
                diags,
                "type_mismatch",
                def_expr.line,
                &sd.name,
                format!(
                    "`@json` default for field `{}` expects {}, got {}",
                    fd.name,
                    fty.display(),
                    dt.display()
                ),
            );
        } else if let Err(msg) = validate_json_default_expr(def_expr, &fty, &info.mono.concrete_enums) {
            err(diags, "type_mismatch", def_expr.line, &sd.name, msg);
        }
    }
}

fn validate_json_type(
    ty: &Type,
    structs: &HashMap<String, Arc<StructDef>>,
    enums: &HashMap<String, Arc<EnumDef>>,
    visiting: &mut HashSet<String>,
) -> Result<(), String> {
    match ty {
        Type::I8
        | Type::I16
        | Type::I32
        | Type::I64
        | Type::U8
        | Type::U16
        | Type::U32
        | Type::U64
        | Type::F32
        | Type::F64
        | Type::Bool
        | Type::Str
        | Type::Unknown => Ok(()),
        Type::Option(inner) | Type::List(inner) => validate_json_type(inner, structs, enums, visiting),
        Type::Map(k, v) => {
            if **k != Type::Str && **k != Type::Unknown {
                return Err(format!("JSON map keys must be `str`, got `{}`", k.display()));
            }
            validate_json_type(v, structs, enums, visiting)
        }
        Type::Enum(name) => match enums.get(name.as_str()) {
            Some(ed) => {
                if ed.variants.iter().any(|v| !v.fields.is_empty()) {
                    Err(format!("enum `{name}` has payload variants and is not supported by JSON encode/decode"))
                } else {
                    Ok(())
                }
            }
            None => Err(format!("unknown enum `{name}` in JSON codec")),
        },
        Type::Struct(name) => {
            if !visiting.insert(name.clone()) {
                return Ok(());
            }
            let res = match structs.get(name.as_str()) {
                Some(sd) if sd.opaque => Err(format!("opaque type `{}` has no JSON representation", demangle_module_name(name))),
                Some(sd) => {
                    let mut out = Ok(());
                    for f in &sd.fields {
                        if let Err(e) = validate_json_type(&f.ty, structs, enums, visiting) {
                            out = Err(e);
                            break;
                        }
                    }
                    out
                }
                None => Err(format!("unknown struct `{name}` in JSON codec")),
            };
            visiting.remove(name);
            res
        }
        _ => Err(format!("type `{}` is not supported by JSON encode/decode", ty.display())),
    }
}

fn is_untyped_chan_expr(e: &Expr) -> bool {
    matches!(&e.kind, ExprKind::Call(name, _, _) if name == "chan" || name == "chan_new")
}

fn is_ffi_param_type(ty: &Type) -> bool {
    matches!(
        ty,
        Type::I8
            | Type::I16
            | Type::I32
            | Type::I64
            | Type::U8
            | Type::U16
            | Type::U32
            | Type::U64
            | Type::F32
            | Type::F64
            | Type::Bool
            | Type::Str
    )
}

fn is_ffi_ret_type(ty: &Type) -> bool {
    *ty == Type::Void || is_ffi_param_type(ty)
}

const PROP_LINEAR: u8 = 0;
const PROP_ARENA_FORBIDDEN: u8 = 1;
const PROP_CHAN_UNCLONABLE: u8 = 2;
const PROP_SHARED_COLLECTION: u8 = 3;

struct TypePropCacheInner {
    struct_props: HashMap<String, u8>,
    enum_props: HashMap<String, u8>,
    probe_undo: Vec<Vec<(bool, String, Option<u8>)>>,
}

impl TypePropCacheInner {
    fn get(&self, is_enum: bool, name: &str, prop: u8) -> Option<bool> {
        let map = if is_enum {
            &self.enum_props
        } else {
            &self.struct_props
        };
        let byte = *map.get(name)?;
        if (byte & (1u8 << prop)) != 0 {
            Some((byte & (1u8 << (prop + 4))) != 0)
        } else {
            None
        }
    }

    fn set(&mut self, is_enum: bool, name: String, prop: u8, val: bool) {
        let map = if is_enum {
            &mut self.enum_props
        } else {
            &mut self.struct_props
        };
        let old = map.get(&name).copied();
        let cleared = old.unwrap_or(0) & !(1u8 << (prop + 4));
        let new_byte = cleared | (1u8 << prop) | if val { 1u8 << (prop + 4) } else { 0 };
        if old != Some(new_byte) {
            if let Some(frame) = self.probe_undo.last_mut() {
                frame.push((is_enum, name.clone(), old));
            }
            map.insert(name, new_byte);
        }
    }
}

struct TypePropCache(std::cell::RefCell<TypePropCacheInner>);

impl TypePropCache {
    fn new() -> Self {
        Self(std::cell::RefCell::new(TypePropCacheInner {
            struct_props: HashMap::new(),
            enum_props: HashMap::new(),
            probe_undo: Vec::new(),
        }))
    }

    fn begin_probe(&self) {
        self.0.borrow_mut().probe_undo.push(Vec::new());
    }

    fn rollback_probe(&self) {
        let mut inner = self.0.borrow_mut();
        if let Some(frame) = inner.probe_undo.pop() {
            for (is_enum, name, old) in frame.into_iter().rev() {
                let map = if is_enum {
                    &mut inner.enum_props
                } else {
                    &mut inner.struct_props
                };
                if let Some(b) = old {
                    map.insert(name, b);
                } else {
                    map.remove(&name);
                }
            }
        }
    }

    fn query_fast(
        inner: &TypePropCacheInner,
        prop: u8,
        ty: &Type,
        structs: &HashMap<String, Arc<StructDef>>,
        enums: &HashMap<String, Arc<EnumDef>>,
    ) -> Option<bool> {
        match prop {
            PROP_LINEAR => match ty {
                Type::Struct(name) => match inner.get(false, name.as_str(), prop) {
                    Some(v) => Some(v),
                    None if !structs.contains_key(name.as_str()) => Some(false),
                    None => None,
                },
                Type::Enum(name) => match inner.get(true, name.as_str(), prop) {
                    Some(v) => Some(v),
                    None if !enums.contains_key(name.as_str()) => Some(false),
                    None => None,
                },
                Type::Result(ok, err_t) => {
                    let a = Self::query_fast(inner, prop, ok, structs, enums)?;
                    if a {
                        return Some(true);
                    }
                    Self::query_fast(inner, prop, err_t, structs, enums)
                }
                Type::Option(sub) => Self::query_fast(inner, prop, sub, structs, enums),
                Type::Tuple(elems) => {
                    for t in elems {
                        if Self::query_fast(inner, prop, t, structs, enums)? {
                            return Some(true);
                        }
                    }
                    Some(false)
                }
                _ => Some(false),
            },
            PROP_ARENA_FORBIDDEN => match ty {
                Type::I8
                | Type::I16
                | Type::I32
                | Type::I64
                | Type::U8
                | Type::U16
                | Type::U32
                | Type::U64
                | Type::F32
                | Type::F64
                | Type::Bool
                | Type::Simd(_)
                | Type::Mask(_) => Some(false),
                Type::ArenaRef(sub) => {
                    if !matches!(sub.as_ref(), Type::Struct(_)) {
                        Some(true)
                    } else {
                        Self::query_fast(inner, prop, sub, structs, enums)
                    }
                }
                Type::Struct(name) => match inner.get(false, name.as_str(), prop) {
                    Some(v) => Some(v),
                    None if !structs.contains_key(name.as_str()) => Some(true),
                    None => None,
                },
                Type::Enum(name) => match inner.get(true, name.as_str(), prop) {
                    Some(v) => Some(v),
                    None if !enums.contains_key(name.as_str()) => Some(true),
                    None => None,
                },
                Type::Option(sub) | Type::Array(sub, _) => {
                    Self::query_fast(inner, prop, sub, structs, enums)
                }
                Type::Result(a, b) => {
                    let x = Self::query_fast(inner, prop, a, structs, enums)?;
                    if x {
                        return Some(true);
                    }
                    Self::query_fast(inner, prop, b, structs, enums)
                }
                Type::Tuple(elems) => {
                    for t in elems {
                        if Self::query_fast(inner, prop, t, structs, enums)? {
                            return Some(true);
                        }
                    }
                    Some(false)
                }
                _ => Some(true),
            },
            PROP_CHAN_UNCLONABLE => match ty {
                Type::Pool(_) | Type::StrBuf => Some(true),
                Type::List(sub) | Type::Set(sub) | Type::Table(sub) | Type::Option(sub) => {
                    Self::query_fast(inner, prop, sub, structs, enums)
                }
                Type::Map(k, v) | Type::Result(k, v) => {
                    let a = Self::query_fast(inner, prop, k, structs, enums)?;
                    if a {
                        return Some(true);
                    }
                    Self::query_fast(inner, prop, v, structs, enums)
                }
                Type::Tuple(elems) => {
                    for t in elems {
                        if Self::query_fast(inner, prop, t, structs, enums)? {
                            return Some(true);
                        }
                    }
                    Some(false)
                }
                Type::Struct(name) => match inner.get(false, name.as_str(), prop) {
                    Some(v) => Some(v),
                    None if !structs.contains_key(name.as_str()) => Some(false),
                    None => None,
                },
                Type::Enum(name) => match inner.get(true, name.as_str(), prop) {
                    Some(v) => Some(v),
                    None if !enums.contains_key(name.as_str()) => Some(false),
                    None => None,
                },
                _ => Some(false),
            },
            _ => match ty {
                Type::List(_)
                | Type::Map(_, _)
                | Type::Set(_)
                | Type::Pool(_)
                | Type::Table(_)
                | Type::StrBuf => Some(true),
                Type::Option(sub) => Self::query_fast(inner, prop, sub, structs, enums),
                Type::Result(a, b) => {
                    let x = Self::query_fast(inner, prop, a, structs, enums)?;
                    if x {
                        return Some(true);
                    }
                    Self::query_fast(inner, prop, b, structs, enums)
                }
                Type::Tuple(elems) => {
                    for t in elems {
                        if Self::query_fast(inner, prop, t, structs, enums)? {
                            return Some(true);
                        }
                    }
                    Some(false)
                }
                Type::Struct(name) => match inner.get(false, name.as_str(), prop) {
                    Some(v) => Some(v),
                    None if !structs.contains_key(name.as_str()) => Some(false),
                    None => None,
                },
                Type::Enum(name) => match inner.get(true, name.as_str(), prop) {
                    Some(v) => Some(v),
                    None if !enums.contains_key(name.as_str()) => Some(false),
                    None => None,
                },
                _ => Some(false),
            },
        }
    }

    fn query(
        &self,
        prop: u8,
        ty: &Type,
        structs: &HashMap<String, Arc<StructDef>>,
        enums: &HashMap<String, Arc<EnumDef>>,
    ) -> bool {
        {
            let inner = self.0.borrow();
            if let Some(ans) = Self::query_fast(&inner, prop, ty, structs, enums) {
                return ans;
            }
        }
        let mut inner = self.0.borrow_mut();
        let mut tarjan = PropTarjan {
            prop,
            structs,
            enums,
            cache: &mut inner,
            indices: HashMap::new(),
            nodes: Vec::new(),
            lowlink: Vec::new(),
            on_stack: Vec::new(),
            node_hazard: Vec::new(),
            node_incomplete: Vec::new(),
            node_result: Vec::new(),
            stack: Vec::new(),
        };
        tarjan.eval_type(ty, None)
    }
}

struct PropTarjan<'a> {
    prop: u8,
    structs: &'a HashMap<String, Arc<StructDef>>,
    enums: &'a HashMap<String, Arc<EnumDef>>,
    cache: &'a mut TypePropCacheInner,
    indices: HashMap<(bool, String), usize>,
    nodes: Vec<(bool, String)>,
    lowlink: Vec<usize>,
    on_stack: Vec<bool>,
    node_hazard: Vec<bool>,
    node_incomplete: Vec<bool>,
    node_result: Vec<bool>,
    stack: Vec<usize>,
}

impl<'a> PropTarjan<'a> {
    fn eval_node(&mut self, is_enum: bool, name: &str, caller: Option<usize>) -> bool {
        if let Some(v) = self.cache.get(is_enum, name, self.prop) {
            return v;
        }
        let missing = if is_enum {
            !self.enums.contains_key(name)
        } else {
            !self.structs.contains_key(name)
        };
        if missing {
            if let Some(ci) = caller {
                self.node_incomplete[ci] = true;
            }
            return self.prop == PROP_ARENA_FORBIDDEN;
        }
        let key = (is_enum, name.to_string());
        if let Some(&vi) = self.indices.get(&key) {
            if self.on_stack[vi] {
                if let Some(ci) = caller {
                    self.lowlink[ci] = self.lowlink[ci].min(vi);
                }
                return false;
            }
            if self.node_incomplete[vi] {
                if let Some(ci) = caller {
                    self.node_incomplete[ci] = true;
                }
            }
            return self.node_result[vi];
        }
        let vi = self.nodes.len();
        self.nodes.push(key.clone());
        self.indices.insert(key, vi);
        self.lowlink.push(vi);
        self.on_stack.push(true);
        self.node_hazard.push(false);
        self.node_incomplete.push(false);
        self.node_result.push(false);
        self.stack.push(vi);
        let mut hazard = false;
        if !is_enum {
            let sd = &self.structs[name];
            if (self.prop == PROP_LINEAR || self.prop == PROP_ARENA_FORBIDDEN) && sd.linear {
                hazard = true;
            }
            for f in &sd.fields {
                if self.eval_type(&f.ty, Some(vi)) {
                    hazard = true;
                }
            }
        } else {
            let ed = &self.enums[name];
            for v in &ed.variants {
                for f in &v.fields {
                    if self.eval_type(f, Some(vi)) {
                        hazard = true;
                    }
                }
            }
        }
        self.node_hazard[vi] = hazard;
        if let Some(ci) = caller {
            self.lowlink[ci] = self.lowlink[ci].min(self.lowlink[vi]);
        }
        if self.lowlink[vi] == vi {
            let mut scc_hazard = false;
            let mut scc_incomplete = false;
            let mut popped = Vec::new();
            while let Some(w) = self.stack.pop() {
                self.on_stack[w] = false;
                if self.node_hazard[w] {
                    scc_hazard = true;
                }
                if self.node_incomplete[w] {
                    scc_incomplete = true;
                }
                popped.push(w);
                if w == vi {
                    break;
                }
            }
            for w in popped {
                self.node_result[w] = scc_hazard;
                self.node_incomplete[w] = scc_incomplete;
                if !scc_incomplete {
                    let (w_enum, ref w_name) = self.nodes[w];
                    self.cache.set(w_enum, w_name.clone(), self.prop, scc_hazard);
                }
            }
            if scc_incomplete {
                if let Some(ci) = caller {
                    self.node_incomplete[ci] = true;
                }
            }
            scc_hazard
        } else {
            if self.node_incomplete[vi] {
                if let Some(ci) = caller {
                    self.node_incomplete[ci] = true;
                }
            }
            hazard
        }
    }

    fn eval_type(&mut self, ty: &Type, caller: Option<usize>) -> bool {
        match self.prop {
            PROP_LINEAR => match ty {
                Type::Struct(name) => self.eval_node(false, name.as_str(), caller),
                Type::Enum(name) => self.eval_node(true, name.as_str(), caller),
                Type::Result(ok, err_t) => {
                    let a = self.eval_type(ok, caller);
                    let b = self.eval_type(err_t, caller);
                    a || b
                }
                Type::Option(sub) => self.eval_type(sub, caller),
                Type::Tuple(elems) => {
                    let mut any = false;
                    for t in elems {
                        if self.eval_type(t, caller) {
                            any = true;
                        }
                    }
                    any
                }
                _ => false,
            },
            PROP_ARENA_FORBIDDEN => match ty {
                Type::I8
                | Type::I16
                | Type::I32
                | Type::I64
                | Type::U8
                | Type::U16
                | Type::U32
                | Type::U64
                | Type::F32
                | Type::F64
                | Type::Bool
                | Type::Simd(_)
                | Type::Mask(_) => false,
                Type::ArenaRef(inner) => {
                    !matches!(inner.as_ref(), Type::Struct(_)) || self.eval_type(inner, caller)
                }
                Type::Struct(name) => self.eval_node(false, name.as_str(), caller),
                Type::Enum(name) => self.eval_node(true, name.as_str(), caller),
                Type::Option(inner) | Type::Array(inner, _) => self.eval_type(inner, caller),
                Type::Result(a, b) => {
                    let x = self.eval_type(a, caller);
                    let y = self.eval_type(b, caller);
                    x || y
                }
                Type::Tuple(elems) => {
                    let mut any = false;
                    for t in elems {
                        if self.eval_type(t, caller) {
                            any = true;
                        }
                    }
                    any
                }
                _ => true,
            },
            PROP_CHAN_UNCLONABLE => match ty {
                Type::Pool(_) | Type::StrBuf => true,
                Type::List(inner)
                | Type::Set(inner)
                | Type::Table(inner)
                | Type::Option(inner) => self.eval_type(inner, caller),
                Type::Map(k, v) | Type::Result(k, v) => {
                    let a = self.eval_type(k, caller);
                    let b = self.eval_type(v, caller);
                    a || b
                }
                Type::Tuple(elems) => {
                    let mut any = false;
                    for t in elems {
                        if self.eval_type(t, caller) {
                            any = true;
                        }
                    }
                    any
                }
                Type::Struct(name) => self.eval_node(false, name.as_str(), caller),
                Type::Enum(name) => self.eval_node(true, name.as_str(), caller),
                _ => false,
            },
            _ => match ty {
                Type::List(_)
                | Type::Map(_, _)
                | Type::Set(_)
                | Type::Pool(_)
                | Type::Table(_)
                | Type::StrBuf => true,
                Type::Option(inner) => self.eval_type(inner, caller),
                Type::Result(a, b) => {
                    let x = self.eval_type(a, caller);
                    let y = self.eval_type(b, caller);
                    x || y
                }
                Type::Tuple(elems) => {
                    let mut any = false;
                    for t in elems {
                        if self.eval_type(t, caller) {
                            any = true;
                        }
                    }
                    any
                }
                Type::Struct(name) => self.eval_node(false, name.as_str(), caller),
                Type::Enum(name) => self.eval_node(true, name.as_str(), caller),
                _ => false,
            },
        }
    }
}

fn is_linear(
    ty: &Type,
    structs: &HashMap<String, Arc<StructDef>>,
    enums: &HashMap<String, Arc<EnumDef>>,
    cache: &TypePropCache,
) -> bool {
    cache.query(PROP_LINEAR, ty, structs, enums)
}

fn arena_payload_allowed(
    ty: &Type,
    structs: &HashMap<String, Arc<StructDef>>,
    enums: &HashMap<String, Arc<EnumDef>>,
    cache: &TypePropCache,
) -> bool {
    !cache.query(PROP_ARENA_FORBIDDEN, ty, structs, enums)
}

fn check_no_linear_in_collection(
    ty: &Type,
    structs: &HashMap<String, Arc<StructDef>>,
    enums: &HashMap<String, Arc<EnumDef>>,
    cache: &TypePropCache,
    line: usize,
    func: &str,
    diags: &mut Vec<Diagnostic>,
) {
    match ty {
        Type::List(inner) => {
            if is_linear(inner, structs, enums, cache) {
                err(
                    diags,
                    "linear_in_collection",
                    line,
                    func,
                    format!("cannot store linear type {} in list `[{}]`", inner.display(), inner.display()),
                );
            } else {
                check_no_linear_in_collection(inner, structs, enums, cache, line, func, diags);
            }
        }
        Type::Map(k, v) => {
            if is_linear(k, structs, enums, cache) || is_linear(v, structs, enums, cache) {
                err(
                    diags,
                    "linear_in_collection",
                    line,
                    func,
                    format!("cannot store linear type in map `Map<{}, {}>`", k.display(), v.display()),
                );
            } else {
                check_no_linear_in_collection(k, structs, enums, cache, line, func, diags);
                check_no_linear_in_collection(v, structs, enums, cache, line, func, diags);
            }
        }
        Type::Set(inner) => {
            if is_linear(inner, structs, enums, cache) {
                err(
                    diags,
                    "linear_in_collection",
                    line,
                    func,
                    format!("cannot store linear type {} in `Set<{}>`", inner.display(), inner.display()),
                );
            } else if !inner.is_map_key() {
                err(
                    diags,
                    "type_mismatch",
                    line,
                    func,
                    format!("set element must be int, bool, or str, got {}", inner.display()),
                );
            } else {
                check_no_linear_in_collection(inner, structs, enums, cache, line, func, diags);
            }
        }
        Type::Pool(inner) => {
            if is_linear(inner, structs, enums, cache) {
                err(
                    diags,
                    "linear_in_collection",
                    line,
                    func,
                    format!("cannot store linear type {} in `Pool<{}>`", inner.display(), inner.display()),
                );
            } else {
                check_no_linear_in_collection(inner, structs, enums, cache, line, func, diags);
            }
        }
        Type::Table(inner) => {
            if is_linear(inner, structs, enums, cache) {
                err(
                    diags,
                    "linear_in_table",
                    line,
                    func,
                    format!("cannot store linear type {} in `Table<{}>`", inner.display(), inner.display()),
                );
            } else {
                check_no_linear_in_collection(inner, structs, enums, cache, line, func, diags);
            }
        }
        Type::Mutex(inner) => {
            if is_linear(inner, structs, enums, cache) {
                err(
                    diags,
                    "linear_in_mutex",
                    line,
                    func,
                    format!("cannot store linear type {} in `Mutex<{}>`", inner.display(), inner.display()),
                );
            } else {
                check_no_linear_in_collection(inner, structs, enums, cache, line, func, diags);
            }
        }
        Type::Option(inner) | Type::Chan(inner) | Type::Id(inner) | Type::Idx(inner) => {
            check_no_linear_in_collection(inner, structs, enums, cache, line, func, diags);
        }
        Type::Result(ok, er) => {
            check_no_linear_in_collection(ok, structs, enums, cache, line, func, diags);
            check_no_linear_in_collection(er, structs, enums, cache, line, func, diags);
        }
        Type::Tuple(elems) => {
            for e in elems {
                check_no_linear_in_collection(e, structs, enums, cache, line, func, diags);
            }
        }
        _ => {}
    }
}

fn contains_unclonable_chan_mut(
    ty: &Type,
    structs: &HashMap<String, Arc<StructDef>>,
    enums: &HashMap<String, Arc<EnumDef>>,
    cache: &TypePropCache,
) -> bool {
    cache.query(PROP_CHAN_UNCLONABLE, ty, structs, enums)
}

fn check_chan_element_types(
    ty: &Type,
    structs: &HashMap<String, Arc<StructDef>>,
    enums: &HashMap<String, Arc<EnumDef>>,
    cache: &TypePropCache,
    line: usize,
    func: &str,
    diags: &mut Vec<Diagnostic>,
) {
    match ty {
        Type::Chan(inner) => {
            if contains_unclonable_chan_mut(inner, structs, enums, cache) {
                err(
                    diags,
                    "chan_shared_mut",
                    line,
                    func,
                    format!("cannot send `{}` (contains Pool or StrBuf) over a channel", inner.display()),
                );
            }
            check_chan_element_types(inner, structs, enums, cache, line, func, diags);
        }
        Type::List(inner) | Type::Set(inner) | Type::Table(inner) | Type::Option(inner) | Type::Pool(inner) | Type::Id(inner) | Type::Idx(inner) => {
            check_chan_element_types(inner, structs, enums, cache, line, func, diags);
        }
        Type::Map(k, v) => {
            check_chan_element_types(k, structs, enums, cache, line, func, diags);
            check_chan_element_types(v, structs, enums, cache, line, func, diags);
        }
        Type::Result(ok, er) => {
            check_chan_element_types(ok, structs, enums, cache, line, func, diags);
            check_chan_element_types(er, structs, enums, cache, line, func, diags);
        }
        Type::Tuple(elems) => {
            for e in elems {
                check_chan_element_types(e, structs, enums, cache, line, func, diags);
            }
        }
        _ => {}
    }
}

fn contains_shared_mut_collection(
    ty: &Type,
    structs: &HashMap<String, Arc<StructDef>>,
    enums: &HashMap<String, Arc<EnumDef>>,
    cache: &TypePropCache,
) -> bool {
    cache.query(PROP_SHARED_COLLECTION, ty, structs, enums)
}

#[allow(dead_code)]
fn visit_shared_collections<'a>(
    ty: &'a Type,
    structs: &'a HashMap<String, Arc<StructDef>>,
    enums: &'a HashMap<String, Arc<EnumDef>>,
    cache: &TypePropCache,
    visited: &mut HashSet<String>,
    visit: &mut impl FnMut(&'a Type) -> bool,
) -> bool {
    let shared = match ty {
        Type::List(_) | Type::Map(_, _) | Type::Set(_) | Type::Pool(_) | Type::Table(_) | Type::StrBuf => visit(ty),
        _ => false,
    };
    shared || match ty {
        Type::List(inner) | Type::Set(inner) | Type::Pool(inner) | Type::Table(inner) | Type::Option(inner) => {
            visit_shared_collections(inner, structs, enums, cache, visited, visit)
        }
        Type::Map(left, right) | Type::Result(left, right) => {
            visit_shared_collections(left, structs, enums, cache, visited, visit)
                || visit_shared_collections(right, structs, enums, cache, visited, visit)
        }
        Type::Tuple(elems) => elems
            .iter()
            .any(|t| visit_shared_collections(t, structs, enums, cache, visited, visit)),
        Type::Struct(name) => {
            if !cache.query(PROP_SHARED_COLLECTION, ty, structs, enums) {
                return false;
            }
            let key = format!("S:{name}");
            if !visited.insert(key.clone()) {
                return false;
            }
            let found = structs.get(name).is_some_and(|sd| {
                sd.fields
                    .iter()
                    .any(|f| visit_shared_collections(&f.ty, structs, enums, cache, visited, visit))
            });
            visited.remove(&key);
            found
        }
        Type::Enum(name) => {
            if !cache.query(PROP_SHARED_COLLECTION, ty, structs, enums) {
                return false;
            }
            let key = format!("E:{name}");
            if !visited.insert(key.clone()) {
                return false;
            }
            let found = enums.get(name).is_some_and(|ed| {
                ed.variants
                    .iter()
                    .flat_map(|v| &v.fields)
                    .any(|t| visit_shared_collections(t, structs, enums, cache, visited, visit))
            });
            visited.remove(&key);
            found
        }
        _ => false,
    }
}

fn indexed_storage(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Index(..) => true,
        ExprKind::Field(base, _) => indexed_storage(base),
        _ => false,
    }
}

fn check_impure_spec_op(what: &str, line: usize, ctx: &CheckCtx, diags: &mut Vec<Diagnostic>) {
    if ctx.in_spec {
        err(
            diags,
            "impure_contract",
            line,
            ctx.func,
            format!("cannot call mutating or impure `{what}` inside a contract or invariant"),
        );
    }
}

fn move_var_in_env(
    v: &str,
    line: usize,
    require_owned: bool,
    env: &mut VarEnv,
    ctx: &CheckCtx,
    diags: &mut Vec<Diagnostic>,
) {
    if let Some(st) = env.get_mut(v) {
        if st.scoped {
            err(diags, "scoped_move", line, ctx.func, format!("cannot transfer scoped owner `{v}`; its finalizer consumes it"));
            return;
        }
        if st.readonly {
            err(diags, "readonly_escape", line, ctx.func, format!("cannot transfer ownership of readonly parameter `{v}`"));
            return;
        }
        if require_owned && !st.owned {
            err(
                diags,
                "moved_borrow",
                line,
                ctx.func,
                format!("cannot move out of borrowed parameter `{v}`"),
            );
            return;
        }
        if st.linear && st.live_loop_depth < ctx.loop_depth {
            err(
                diags,
                "linear_moved_in_loop",
                line,
                ctx.func,
                format!(
                    "cannot move outer linear value `{v}` ({}) inside a loop",
                    st.ty.display()
                ),
            );
        }
        if let Some(track) = ctx.moved_outer {
            track.borrow_mut().insert(st.binding_id, (v.to_string(), true));
        }
        st.moved = true;
    }
}

fn display_var_name(name: &str) -> &str {
    name.strip_prefix('\0')
        .and_then(|s| s.splitn(3, '$').nth(2))
        .unwrap_or(name)
}

fn check_block_local_linear_touched(
    env: &VarEnv,
    touched: &[String],
    block_id: usize,
    line: usize,
    ctx: &CheckCtx,
    context_label: &str,
    diags: &mut Vec<Diagnostic>,
    info: &CheckInfo,
) {
    for k in touched {
        if let Some(st) = env.get(k) {
            if st.created_block_id == block_id && st.linear && !st.moved {
                let display = display_var_name(k);
                linear_error(
                    diags,
                    line,
                    ctx.func,
                    ctx.current_module,
                    &st.ty,
                    info,
                    format!(
                        "linear value `{display}` ({}) created in {context_label} was never consumed",
                        st.ty.display()
                    ),
                );
            }
        }
    }
}

fn check_loop_local_linear_touched(
    env: &VarEnv,
    touched: &[String],
    block_id: usize,
    loop_depth: usize,
    line: usize,
    ctx: &CheckCtx,
    context_label: &str,
    diags: &mut Vec<Diagnostic>,
    info: &CheckInfo,
) {
    for k in touched {
        if let Some(st) = env.get(k) {
            if st.linear && !st.moved && (st.created_block_id == block_id || st.live_loop_depth >= loop_depth) {
                let display = display_var_name(k);
                linear_error(
                    diags,
                    line,
                    ctx.func,
                    ctx.current_module,
                    &st.ty,
                    info,
                    format!(
                        "linear value `{display}` ({}) created in {context_label} was never consumed",
                        st.ty.display()
                    ),
                );
            }
        }
    }
}

fn uncovered_variants_have_linear(
    ty: &Type,
    covered: &HashSet<String>,
    structs: &HashMap<String, Arc<StructDef>>,
    enums: &HashMap<String, Arc<EnumDef>>,
    cache: &TypePropCache,
) -> bool {
    if !is_linear(ty, structs, enums, cache) {
        return false;
    }
    match ty {
        Type::Option(inner) => !covered.contains("Some") && is_linear(inner, structs, enums, cache),
        Type::Result(ok_ty, err_ty) => {
            (!covered.contains("Ok") && is_linear(ok_ty, structs, enums, cache))
                || (!covered.contains("Err") && is_linear(err_ty, structs, enums, cache))
        }
        Type::Enum(ename) => {
            if let Some(edef) = enums.get(ename.as_str()) {
                edef.variants.iter().any(|v| {
                    !covered.contains(&v.name)
                        && v.fields.iter().any(|f| is_linear(f, structs, enums, cache))
                })
            } else {
                true
            }
        }
        _ => true,
    }
}

fn check_inflight_linear(
    in_flight: &[usize],
    min_depth: usize,
    line: usize,
    func: &str,
    what: &str,
    diags: &mut Vec<Diagnostic>,
) {
    if in_flight.iter().any(|&d| d >= min_depth) {
        err(
            diags,
            "linear_not_consumed",
            line,
            func,
            format!("cannot {what} while a linear value is held in an unfinished expression"),
        );
    }
}

fn check_linear_shadow(
    env: &VarEnv,
    name: &str,
    block_id: usize,
    line: usize,
    ctx: &CheckCtx,
    diags: &mut Vec<Diagnostic>,
    info: &CheckInfo,
) {
    if let Some(st) = env.get(name) {
        if st.created_block_id == block_id && st.linear && !st.moved {
            linear_error(
                diags,
                line,
                ctx.func,
                ctx.current_module,
                &st.ty,
                info,
                format!(
                    "linear value `{name}` ({}) was shadowed before being consumed",
                    st.ty.display()
                ),
            );
        }
    }
}

fn is_partially_untyped_expr(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::ListLit(items, _) => items.is_empty(),
        ExprKind::MapLit(entries) => entries.is_empty(),
        ExprKind::Var(n) if n == "None" => true,
        ExprKind::Field(base, f) if matches!(&base.kind, ExprKind::Var(n) if n == "Option") && f == "None" => true,
        ExprKind::TupleLit(elems) => elems.iter().any(is_partially_untyped_expr),
        ExprKind::If(_, t, Some(el)) => is_partially_untyped_expr(t) && is_partially_untyped_expr(el),
        _ => false,
    }
}

fn propagate_concrete_branch_type(e: &Expr, concrete: &Type, info: &mut CheckInfo) {
    let cur = info.info.expr_type(e.id).clone();
    let next = merge_type(&cur, concrete);
    if next != cur && e.id < info.info.expr_types.len() {
        info.set(e.id, next);
    }
    match &e.kind {
        ExprKind::TupleLit(elems) => {
            if let Type::Tuple(tys) = concrete {
                for (el, ty) in elems.iter().zip(tys) {
                    propagate_concrete_branch_type(el, ty, info);
                }
            }
        }
        ExprKind::If(_, t, Some(el)) => {
            propagate_concrete_branch_type(t, concrete, info);
            propagate_concrete_branch_type(el, concrete, info);
        }
        ExprKind::Match(_, arms) => {
            for arm in arms {
                if let Some(v) = &arm.value {
                    propagate_concrete_branch_type(v, concrete, info);
                }
            }
        }
        _ => {}
    }
}

fn merge_type(existing: &Type, incoming: &Type) -> Type {
    match (existing, incoming) {
        (Type::Unknown, other) => other.clone(),
        (other, Type::Unknown) => other.clone(),
        (Type::List(a), Type::List(b)) => Type::List(Box::new(merge_type(a, b))),
        (Type::Map(k1, v1), Type::Map(k2, v2)) => {
            Type::Map(Box::new(merge_type(k1, k2)), Box::new(merge_type(v1, v2)))
        }
        (Type::Set(a), Type::Set(b)) => Type::Set(Box::new(merge_type(a, b))),
        (Type::Chan(a), Type::Chan(b)) => Type::Chan(Box::new(merge_type(a, b))),
        (Type::Mutex(a), Type::Mutex(b)) => Type::Mutex(Box::new(merge_type(a, b))),
        (Type::Option(a), Type::Option(b)) => Type::Option(Box::new(merge_type(a, b))),
        (Type::Pool(a), Type::Pool(b)) => Type::Pool(Box::new(merge_type(a, b))),
        (Type::Id(a), Type::Id(b)) => Type::Id(Box::new(merge_type(a, b))),
        (Type::Table(a), Type::Table(b)) => Type::Table(Box::new(merge_type(a, b))),
        (Type::Idx(a), Type::Idx(b)) => Type::Idx(Box::new(merge_type(a, b))),
        (Type::Result(a1, e1), Type::Result(a2, e2)) => {
            Type::Result(Box::new(merge_type(a1, a2)), Box::new(merge_type(e1, e2)))
        }
        (Type::Tuple(a), Type::Tuple(b)) if a.len() == b.len() => {
            Type::Tuple(a.iter().zip(b).map(|(x, y)| merge_type(x, y)).collect())
        }
        (Type::Generic(n1, a1), Type::Generic(n2, a2)) if n1 == n2 && a1.len() == a2.len() => {
            Type::Generic(n1.clone(), a1.iter().zip(a2).map(|(x, y)| merge_type(x, y)).collect())
        }
        _ => existing.clone(),
    }
}

fn has_cap(needs: &[String], cap: &str, info: &mut CheckInfo) -> bool {
    info.mark_used_cap(cap);
    needs.iter().any(|n| n == cap)
}

fn has_async_or_par(needs: &[String], info: &mut CheckInfo) -> bool {
    if needs.iter().any(|n| n == "async") {
        info.mark_used_cap("async");
        true
    } else if needs.iter().any(|n| n == "par") {
        info.mark_used_cap("par");
        true
    } else {
        false
    }
}

fn insert_var(env: &mut VarEnv, name: String, st: VarState) {
    let new_block = st.created_block_id;
    if let Some(old) = env.insert(name.clone(), st) {
        if old.linear && !old.moved && old.created_block_id != new_block {
            env.insert(format!("\0hidden${}${name}", old.binding_id), old);
        }
    }
}

fn check_linear_consumed(env: &VarEnv, line: usize, ctx: &CheckCtx, diags: &mut Vec<Diagnostic>, info: &CheckInfo) {
    for (name, st) in env {
        if st.linear && !st.moved {
            let display = display_var_name(name);
            linear_error(
                diags,
                line,
                ctx.func,
                ctx.current_module,
                &st.ty,
                info,
                format!("linear value `{display}` ({}) was never consumed (must be moved or returned)", st.ty.display()),
            );
        }
    }
}

fn find_unique_variant<'a>(
    enums: &'a HashMap<String, Arc<EnumDef>>,
    vname: &str,
) -> Option<(&'a str, &'a VariantDef)> {
    let mut found = None;
    for (ename, edef) in enums {
        if let Some(vdef) = edef.variants.iter().find(|v| v.name == vname) {
            if found.is_some() {
                return None;
            }
            found = Some((ename.as_str(), vdef));
        }
    }
    found
}

fn check_block(
    stmts: &[Stmt],
    env: &mut VarEnv,
    ctx: &CheckCtx,
    diags: &mut Vec<Diagnostic>,
    info: &mut CheckInfo,
) -> bool {
    check_block_inner(stmts, env, ctx, diags, info)
}

fn check_block_inner(
    stmts: &[Stmt],
    env: &mut VarEnv,
    ctx: &CheckCtx,
    diags: &mut Vec<Diagnostic>,
    info: &mut CheckInfo,
) -> bool {
    for stmt in stmts {
        if ctx.in_spec {
            match &stmt.kind {
                StmtKind::Let(_, false, _, _)
                | StmtKind::Expr(_)
                | StmtKind::If(_, _, _)
                | StmtKind::Match(_, _)
                | StmtKind::Block(_) => {}
                StmtKind::LetTuple(binds, _, _) => {
                    if binds.iter().any(|b| b.is_mut) {
                        err(diags, "impure_contract", stmt.line, ctx.func, "cannot bind mutable locals inside a contract or invariant");
                    }
                }
                StmtKind::Let(_, true, _, _) => {
                    err(diags, "impure_contract", stmt.line, ctx.func, "cannot declare `let mut` inside a contract or invariant");
                }
                StmtKind::Assign(..)
                | StmtKind::FieldAssign(..)
                | StmtKind::IndexAssign(..)
                | StmtKind::CompoundAssign(..) => {
                    err(diags, "impure_contract", stmt.line, ctx.func, "cannot mutate state inside a contract or invariant");
                }
                _ => {
                    err(diags, "impure_contract", stmt.line, ctx.func, "loops, returns, and stateful statements are not allowed inside a contract or invariant");
                }
            }
        }
        match &stmt.kind {
            StmtKind::Let(name, is_mut, ty_ann, expr) | StmtKind::ScopedLet(name, is_mut, ty_ann, expr) => {
                let scoped = matches!(stmt.kind, StmtKind::ScopedLet(..));
                let resolved_ann = ty_ann
                    .as_ref()
                    .map(|t| info.resolve_ty(t, stmt.line, ctx.func, diags));
                let (ty, region) = check_expr(expr, resolved_ann.as_ref(), env, ctx, diags, info);
                let final_ty = if let Some(ann) = &resolved_ann {
                    if !ann.matches(&ty) {
                        let code = if ann.is_simd() || ann.is_mask() || ty.is_simd() || ty.is_mask() {
                            "simd_type"
                        } else {
                            "type_mismatch"
                        };
                        err(
                            diags,
                            code,
                            stmt.line,
                            ctx.func,
                            format!("cannot initialize `{name}: {}` with {}", ann.display(), ty.display()),
                        );
                    }
                    merge_type(ann, &ty)
                } else {
                    ty
                };
                if scoped {
                    info.systems.used = true;
                    systems::check_scoped(expr, &final_ty, name, ctx, diags, info);
                }
                let linear = is_linear(&final_ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props);
                if linear && !ctx.in_spec {
                    if let ExprKind::Var(src) = &expr.kind {
                        move_var_in_env(src, stmt.line, true, env, ctx, diags);
                    }
                }
                if name == "_" {
                    if linear {
                        linear_error(
                            diags,
                            stmt.line,
                            ctx.func,
                            ctx.current_module,
                            &final_ty,
                            info,
                            format!("cannot discard linear value ({}) with `_`", final_ty.display()),
                        );
                    }
                    continue;
                }
                check_linear_shadow(env, name, ctx.block_id, stmt.line, ctx, diags, info);
                insert_var(
                    env,
                    name.clone(),
                    VarState {
                        inferred_collection: if type_has_unknown(&final_ty) {
                            Some(info.collection_origins.get(&expr.id).copied().unwrap_or(expr.id))
                        } else {
                            None
                        },
                        ty: final_ty,
                        owned: true,
                        mutable: !scoped || *is_mut,
                        moved: false,
                        linear: linear && !scoped,
                        region,
                        scope_depth: ctx.arena_depth,
                        created_block_id: ctx.block_id,
                        live_loop_depth: ctx.loop_depth,
                deferred_moved: false,
                scoped,
                readonly: false,
                assigned_linear_depth: 0,
                        binding_id: info.alloc_binding_id(),
                    },
                );
            }
            StmtKind::LetTuple(binds, ty_ann, expr) => {
                let resolved_ann = ty_ann
                    .as_ref()
                    .map(|t| info.resolve_ty(t, stmt.line, ctx.func, diags));
                let (ty, region) = check_expr(expr, resolved_ann.as_ref(), env, ctx, diags, info);
                let final_ty = if let Some(ann) = &resolved_ann {
                    if !ann.matches(&ty) {
                        err(
                            diags,
                            "type_mismatch",
                            stmt.line,
                            ctx.func,
                            format!("cannot destructure {} as {}", ty.display(), ann.display()),
                        );
                    }
                    merge_type(ann, &ty)
                } else {
                    ty
                };
                let elem_tys: Vec<Type> = match final_ty {
                    Type::Tuple(elems) => {
                        if elems.len() != binds.len() {
                            err(
                                diags,
                                "arity_mismatch",
                                stmt.line,
                                ctx.func,
                                format!("tuple pattern has {} bindings, but value has {} elements", binds.len(), elems.len()),
                            );
                        }
                        elems
                    }
                    other => {
                        if other != Type::Unknown {
                            err(
                                diags,
                                "type_mismatch",
                                stmt.line,
                                ctx.func,
                                format!("cannot tuple-destructure non-tuple type {}", other.display()),
                            );
                        }
                        vec![Type::Unknown; binds.len()]
                    }
                };
                if !ctx.in_spec && elem_tys.iter().any(|t| is_linear(t, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props)) {
                    if let ExprKind::Var(src) = &expr.kind {
                        move_var_in_env(src, stmt.line, true, env, ctx, diags);
                    }
                }
                let mut seen_names: HashSet<&str> = HashSet::new();
                for (idx, bind) in binds.iter().enumerate() {
                    let elem_ty = elem_tys.get(idx).cloned().unwrap_or(Type::Unknown);
                    let linear = is_linear(&elem_ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props);
                    if bind.name == "_" {
                        if linear {
                            linear_error(
                                diags,
                                stmt.line,
                                ctx.func,
                                ctx.current_module,
                                &elem_ty,
                                info,
                                format!("cannot discard linear tuple element ({}) with `_`", elem_ty.display()),
                            );
                        }
                        continue;
                    }
                    if !seen_names.insert(bind.name.as_str()) {
                        err(
                            diags,
                            "duplicate_binding",
                            stmt.line,
                            ctx.func,
                            format!("duplicate binding `{}` in tuple pattern", bind.name),
                        );
                    }
                    check_linear_shadow(env, &bind.name, ctx.block_id, stmt.line, ctx, diags, info);
                    let elem_reg = if elem_ty.is_scalar() { 0 } else { region };
                    let elem_origin = if type_has_unknown(&elem_ty) {
                        if let ExprKind::TupleLit(items) = &expr.kind {
                            items.get(idx).map(|it| info.collection_origins.get(&it.id).copied().unwrap_or(it.id))
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    insert_var(
                        env,
                        bind.name.clone(),
                        VarState {
                            inferred_collection: elem_origin,
                            ty: elem_ty,
                            owned: true,
                            mutable: true,
                            moved: false,
                            linear,
                            region: elem_reg,
                            scope_depth: ctx.arena_depth,
                            created_block_id: ctx.block_id,
                            live_loop_depth: ctx.loop_depth,
                deferred_moved: false,
                scoped: false,
                readonly: false,
                assigned_linear_depth: 0,
                            binding_id: info.alloc_binding_id(),
                        },
                    );
                }
            }
            StmtKind::Assign(name, expr) => {
                let expected_ty = env.get(name).map(|s| {
                    let mut cur = match info.refined_types.get(&s.binding_id) {
                        Some(prev) => merge_type(&s.ty, prev),
                        None => s.ty.clone(),
                    };
                    if let Some(origin) = s.inferred_collection {
                        cur = merge_type(info.info.expr_type(origin), &cur);
                    }
                    cur
                });
                let (ty, region) = check_expr(expr, expected_ty.as_ref(), env, ctx, diags, info);
                if !ctx.in_spec && is_linear(&ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                    if let ExprKind::Var(src) = &expr.kind {
                        if src != name {
                            move_var_in_env(src, stmt.line, true, env, ctx, diags);
                        }
                    }
                }
                let viewed = is_viewed_name(name, env, info);
                match env.get_mut(name) {
                    Some(st) => {
                        let shared_ty = info.refined_types.get(&st.binding_id).cloned();
                        let mut compat_ty = match &shared_ty {
                            Some(prev) => merge_type(&st.ty, prev),
                            None => st.ty.clone(),
                        };
                        if let Some(origin) = st.inferred_collection {
                            compat_ty = merge_type(info.info.expr_type(origin), &compat_ty);
                        }
                        if st.scoped {
                            err(diags, "scoped_move", stmt.line, ctx.func, format!("cannot overwrite scoped owner `{name}`"));
                        } else if st.readonly {
                            err(diags, "readonly_mutation", stmt.line, ctx.func, format!("cannot reassign readonly parameter `{name}`"));
                        } else if viewed {
                            err(diags, "cannot_mutate_viewed", stmt.line, ctx.func, format!("cannot reassign `{name}` while it is viewed in a `.view(...)` loop"));
                        } else if !st.mutable {
                            err(diags, "cannot_mutate_borrow", stmt.line, ctx.func, format!("cannot reassign borrowed parameter `{name}`"));
                        } else if !compat_ty.matches(&ty) {
                            err(diags, "type_mismatch", stmt.line, ctx.func, format!("cannot assign {} to `{name}` of type {}", ty.display(), compat_ty.display()));
                        } else if region > st.scope_depth {
                            err(diags, "arena_escape", stmt.line, ctx.func, format!("arena-allocated value cannot escape into outer variable `{name}`"));
                        } else {
                            if st.linear && st.deferred_moved {
                                err(
                                    diags,
                                    "use_after_move",
                                    stmt.line,
                                    ctx.func,
                                    format!("cannot reassign linear value `{name}` ({}) after it is moved in `defer`", st.ty.display()),
                                );
                            } else {
                                let was_linear = st.linear;
                                if was_linear
                                    && !st.moved
                                    && !matches!(&expr.kind, ExprKind::Var(src) if src == name)
                                {
                                    linear_error(
                                        diags,
                                        stmt.line,
                                        ctx.func,
                                        ctx.current_module,
                                        &st.ty,
                                        info,
                                        format!("cannot overwrite unconsumed linear value `{name}` ({})", st.ty.display()),
                                    );
                                }
                                update_var_type(st, &ty, info);
                                if !was_linear && st.linear {
                                    st.assigned_linear_depth = st.assigned_linear_depth.max(ctx.loop_depth);
                                }
                                if st.moved {
                                    st.live_loop_depth = ctx.loop_depth;
                                }
                                st.moved = false;
                                if let Some(track) = ctx.moved_outer {
                                    track.borrow_mut().insert(st.binding_id, (name.clone(), false));
                                }
                                st.region = region;
                            }
                        }
                    }
                    None => err(diags, "unbound_name", stmt.line, ctx.func, format!("unknown variable `{name}`")),
                }
            }
            StmtKind::FieldAssign(base, field, rhs) => {
                let place_ctx = CheckCtx { in_place_target: true, ..*ctx };
                let (bty, breg) = check_expr(base, None, env, &place_ctx, diags, info);
                if readonly_place(base, env) {
                    err(diags, "readonly_mutation", stmt.line, ctx.func, "cannot write through a readonly parameter");
                } else if is_viewed_place(base, env, info) {
                    err(diags, "cannot_mutate_viewed", stmt.line, ctx.func, format!("cannot mutate field `{field}` on a value viewed in a `.view(...)` loop"));
                } else if !is_mutable_place(base, env) {
                    err(diags, "cannot_mutate_borrow", stmt.line, ctx.func, format!("cannot mutate field `{field}` on immutable value"));
                }
                let mut field_ty = Type::Unknown;
                if let Type::Struct(sname) = &bty {
                    if let Some(sd) = info.mono.concrete_structs.get(sname.as_str()) {
                        check_opaque_access(sd, stmt.line, ctx, diags);
                        if let Some(fd) = sd.fields.iter().find(|f| f.name == *field) {
                            field_ty = fd.ty.clone();
                        } else {
                            err(diags, "unknown_field", stmt.line, ctx.func, format!("struct `{sname}` has no field `{field}`"));
                        }
                    }
                } else if let Type::Tuple(elems) = &bty {
                    if let Ok(idx) = field.parse::<usize>() && idx < elems.len() {
                        field_ty = elems[idx].clone();
                    } else {
                        err(diags, "unknown_field", stmt.line, ctx.func, format!("tuple {} has no field `.{field}`", bty.display()));
                    }
                } else {
                    err(diags, "type_mismatch", stmt.line, ctx.func, format!("cannot assign field `{field}` on {}", bty.display()));
                }
                let mut expected_field_ty = field_ty.clone();
                if let Some((root_name, mut chain)) = extract_field_chain(base) {
                    chain.push(field.as_str());
                    if let Some(st) = env.get(root_name) {
                        let mut root_ty = match info.refined_types.get(&st.binding_id) {
                            Some(prev) => merge_type(&st.ty, prev),
                            None => st.ty.clone(),
                        };
                        if let Some(origin) = st.inferred_collection {
                            root_ty = merge_type(info.info.expr_type(origin), &root_ty);
                        }
                        if let Some(ref_fty) = lookup_field_type(&root_ty, &chain, &info.mono.concrete_structs) {
                            expected_field_ty = merge_type(&expected_field_ty, &ref_fty);
                        }
                    }
                }
                let expected = if expected_field_ty == Type::Unknown { None } else { Some(&expected_field_ty) };
                let (rty, rreg) = check_expr(rhs, expected, env, ctx, diags, info);
                if !ctx.in_spec && is_linear(&rty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                    if let ExprKind::Var(src) = &rhs.kind {
                        move_var_in_env(src, rhs.line, true, env, ctx, diags);
                    }
                }
                let mut live_field_ty = field_ty.clone();
                let mut compat_field_ty = expected_field_ty.clone();
                let mut root_moved_after_rhs = false;
                let mut root_moved_name: Option<&str> = None;
                if let Some((root_name, mut chain)) = extract_field_chain(base) {
                    chain.push(field.as_str());
                    if let Some(st) = env.get(root_name) {
                        if !ctx.in_spec && st.moved {
                            root_moved_after_rhs = true;
                            root_moved_name = Some(root_name);
                        }
                        if let Some(path_fty) = lookup_field_type(&st.ty, &chain, &info.mono.concrete_structs) {
                            live_field_ty = path_fty;
                        }
                        let mut root_ty = match info.refined_types.get(&st.binding_id) {
                            Some(prev) => merge_type(&st.ty, prev),
                            None => st.ty.clone(),
                        };
                        if let Some(origin) = st.inferred_collection {
                            root_ty = merge_type(info.info.expr_type(origin), &root_ty);
                        }
                        if let Some(ref_fty) = lookup_field_type(&root_ty, &chain, &info.mono.concrete_structs) {
                            compat_field_ty = merge_type(&compat_field_ty, &ref_fty);
                        }
                    }
                } else if let Some(root_name) = root_var_name(base) {
                    if let Some(st) = env.get(root_name) {
                        if !ctx.in_spec && st.moved {
                            root_moved_after_rhs = true;
                            root_moved_name = Some(root_name);
                        }
                    }
                }
                if root_moved_after_rhs {
                    let rname = root_moved_name.unwrap_or("");
                    err(diags, "use_after_move", stmt.line, ctx.func, format!("cannot assign field `{field}` of moved value `{rname}`"));
                }
                if !ctx.in_spec && is_linear(&live_field_ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                    linear_error(
                        diags,
                        stmt.line,
                        ctx.func,
                        ctx.current_module,
                        &live_field_ty,
                        info,
                        format!("cannot overwrite unconsumed linear field `{field}` ({})", live_field_ty.display()),
                    );
                }
                if compat_field_ty != Type::Unknown && !compat_field_ty.matches(&rty) {
                    err(diags, "type_mismatch", stmt.line, ctx.func, format!("cannot assign {} to field `{field}` of type {}", rty.display(), compat_field_ty.display()));
                } else if let Some((root_name, mut chain)) = extract_field_chain(base) {
                    let base_chain_len = chain.len();
                    chain.push(field.as_str());
                    if let Some(root_st) = env.get_mut(root_name) {
                        let was_root_linear = root_st.linear;
                        let was_field_linear = is_linear(&live_field_ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props);
                        let now_field_linear = is_linear(&rty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props);
                        if let Some(new_root_ty) = refine_tuple_field_type(&root_st.ty, &chain, &rty) {
                            update_var_type(root_st, &new_root_ty, info);
                            update_field_chain_expr_types(base, &new_root_ty, &chain[..base_chain_len], info);
                        }
                        if let Some(origin) = root_st.inferred_collection {
                            if let Some(new_orig_ty) = refine_tuple_field_type(info.info.expr_type(origin), &chain, &rty) {
                                set_refined_origin(origin, &new_orig_ty, info);
                            }
                        }
                        if (!was_root_linear && root_st.linear) || (!was_field_linear && now_field_linear) {
                            root_st.assigned_linear_depth = root_st.assigned_linear_depth.max(ctx.loop_depth);
                        }
                    }
                }
                let base_depth = root_var_name(base)
                    .and_then(|n| env.get(n))
                    .map(|s| s.scope_depth)
                    .unwrap_or(breg);
                if rreg > base_depth && !rty.is_scalar() {
                    err(diags, "arena_escape", stmt.line, ctx.func, format!("arena-allocated value cannot escape into outer field `{field}`"));
                }
            }
            StmtKind::IndexAssign(base, idx, rhs) => {
                let place_ctx = CheckCtx { in_place_target: true, ..*ctx };
                let (bty, breg) = check_expr(base, None, env, &place_ctx, diags, info);
                if readonly_place(base, env) {
                    err(diags, "readonly_mutation", stmt.line, ctx.func, "cannot write through a readonly parameter");
                } else if is_viewed_place(base, env, info) {
                    err(diags, "cannot_mutate_viewed", stmt.line, ctx.func, "cannot mutate element of a list viewed in a `.view(...)` loop");
                } else if !bty.is_view() && !is_mutable_place(base, env) {
                    err(diags, "cannot_mutate_borrow", stmt.line, ctx.func, "cannot mutate element of immutable slice, list, or table");
                }
                let is_table = matches!(bty, Type::Table(_));
                let elem_ty = match bty {
                    Type::BytesView | Type::StrView => {
                        check_expr(idx, Some(&Type::I64), env, ctx, diags, info);
                        err(diags, "readonly_mutation", stmt.line, ctx.func, "cannot write through a view");
                        Type::U8
                    }
                    Type::List(elem) | Type::Array(elem, _) => {
                        let (ity, _) = check_expr(idx, None, env, ctx, diags, info);
                        if !ity.is_int() && ity != Type::Unknown {
                            err(diags, "type_mismatch", idx.line, ctx.func, format!("index must be integer, got {}", ity.display()));
                        }
                        *elem
                    }
                    Type::Table(elem) => {
                        let idx_hint = Type::Idx(elem.clone());
                        let (ity, _) = check_expr(idx, Some(&idx_hint), env, ctx, diags, info);
                        if !idx_hint.matches(&ity) {
                            err(diags, "type_mismatch", idx.line, ctx.func, format!("table index expects {}, got {}", idx_hint.display(), ity.display()));
                        }
                        *elem
                    }
                    other => {
                        let (ity, _) = check_expr(idx, None, env, ctx, diags, info);
                        if !ity.is_int() && ity != Type::Unknown {
                            err(diags, "type_mismatch", idx.line, ctx.func, format!("index must be integer, got {}", ity.display()));
                        }
                        err(diags, "type_mismatch", stmt.line, ctx.func, format!("cannot index-assign into {}", other.display()));
                        Type::Unknown
                    }
                };
                let expected = if elem_ty == Type::Unknown { None } else { Some(&elem_ty) };
                let (vty, vreg) = check_expr(rhs, expected, env, ctx, diags, info);
                if !ctx.in_spec {
                    if let Some(rname) = root_var_name(base) {
                        if env.get(rname).is_some_and(|st| st.moved) {
                            err(diags, "use_after_move", stmt.line, ctx.func, format!("cannot index-assign into moved value `{rname}`"));
                        }
                    }
                }
                if !ctx.in_spec && is_linear(&vty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                    let code = if is_table { "linear_in_table" } else { "linear_in_collection" };
                    let msg = if is_table {
                        format!("cannot store linear type {} in `Table<{}>`", vty.display(), vty.display())
                    } else {
                        format!("cannot store linear type {} in list `[{}]`", vty.display(), vty.display())
                    };
                    err(diags, code, rhs.line, ctx.func, msg);
                    if let ExprKind::Var(src) = &rhs.kind {
                        move_var_in_env(src, rhs.line, true, env, ctx, diags);
                    }
                }
                if elem_ty != Type::Unknown && !elem_ty.matches(&vty) {
                    let msg = if is_table {
                        format!("cannot assign {} to Table<{}> element", vty.display(), elem_ty.display())
                    } else {
                        format!("cannot assign {} to [{}] element", vty.display(), elem_ty.display())
                    };
                    err(diags, "type_mismatch", rhs.line, ctx.func, msg);
                }
                if is_table {
                    if vreg > 0 && !vty.is_scalar() {
                        err(diags, "arena_escape", rhs.line, ctx.func, "cannot store arena-allocated value in `Table`");
                    }
                } else {
                    let base_depth = root_var_name(base)
                        .and_then(|n| env.get(n))
                        .map(|s| s.scope_depth)
                        .unwrap_or(breg);
                    if vreg > base_depth && !vty.is_scalar() {
                        err(diags, "arena_escape", rhs.line, ctx.func, "arena-allocated value cannot escape into outer slice");
                    }
                }
            }
            StmtKind::CompoundAssign(target, op, rhs) => {
                let lhs_ty = match target {
                    CompoundTarget::Var(name) => {
                        match env.get(name).cloned() {
                            Some(st) => {
                                if st.scoped {
                                    err(diags, "scoped_move", stmt.line, ctx.func, format!("cannot overwrite scoped owner `{name}`"));
                                } else if st.readonly {
                                    err(diags, "readonly_mutation", stmt.line, ctx.func, format!("cannot change readonly parameter `{name}`"));
                                } else if is_viewed_name(name, env, info) {
                                    err(diags, "cannot_mutate_viewed", stmt.line, ctx.func, format!("cannot mutate `{name}` while it is viewed in a `.view(...)` loop"));
                                } else if !st.mutable {
                                    err(diags, "cannot_mutate_borrow", stmt.line, ctx.func, format!("cannot reassign borrowed parameter `{name}`"));
                                } else if st.moved {
                                    err(diags, "use_after_move", stmt.line, ctx.func, format!("value `{name}` was already moved"));
                                }
                                st.ty
                            }
                            None => {
                                err(diags, "unbound_name", stmt.line, ctx.func, format!("unknown variable `{name}`"));
                                Type::Error
                            }
                        }
                    }
                    CompoundTarget::Field(base, field) => {
                        let place_ctx = CheckCtx { in_place_target: true, ..*ctx };
                        let (bty, _) = check_expr(base, None, env, &place_ctx, diags, info);
                        if readonly_place(base, env) {
                            err(diags, "readonly_mutation", stmt.line, ctx.func, "cannot write through a readonly parameter");
                        } else if is_viewed_place(base, env, info) {
                            err(diags, "cannot_mutate_viewed", stmt.line, ctx.func, format!("cannot mutate field `{field}` on a value viewed in a `.view(...)` loop"));
                        } else if !is_mutable_place(base, env) {
                            err(diags, "cannot_mutate_borrow", stmt.line, ctx.func, format!("cannot mutate field `{field}` on immutable value"));
                        }
                        if let Type::Struct(sname) = &bty {
                            if let Some(sd) = info.mono.concrete_structs.get(sname.as_str()) {
                                check_opaque_access(sd, stmt.line, ctx, diags);
                                if let Some(fd) = sd.fields.iter().find(|f| f.name == *field) {
                                    fd.ty.clone()
                                } else {
                                    err(diags, "unknown_field", stmt.line, ctx.func, format!("struct `{sname}` has no field `{field}`"));
                                    Type::Unknown
                                }
                            } else {
                                Type::Unknown
                            }
                        } else if let Type::Tuple(elems) = &bty {
                            if let Ok(idx) = field.parse::<usize>() && idx < elems.len() {
                                elems[idx].clone()
                            } else {
                                err(diags, "unknown_field", stmt.line, ctx.func, format!("tuple {} has no field `.{field}`", bty.display()));
                                Type::Unknown
                            }
                        } else {
                            err(diags, "type_mismatch", stmt.line, ctx.func, format!("cannot assign field `{field}` on {}", bty.display()));
                            Type::Unknown
                        }
                    }
                    CompoundTarget::Index(base, idx) => {
                        let place_ctx = CheckCtx { in_place_target: true, ..*ctx };
                        let (bty, _) = check_expr(base, None, env, &place_ctx, diags, info);
                        if readonly_place(base, env) {
                            err(diags, "readonly_mutation", stmt.line, ctx.func, "cannot write through a readonly parameter");
                        } else if is_viewed_place(base, env, info) {
                            err(diags, "cannot_mutate_viewed", stmt.line, ctx.func, "cannot mutate element of a list viewed in a `.view(...)` loop");
                        } else if !bty.is_view() && !is_mutable_place(base, env) {
                            err(diags, "cannot_mutate_borrow", stmt.line, ctx.func, "cannot mutate element of immutable slice, list, or table");
                        }
                        match bty {
                            Type::BytesView | Type::StrView => {
                                check_expr(idx, Some(&Type::I64), env, ctx, diags, info);
                                err(diags, "readonly_mutation", stmt.line, ctx.func, "cannot write through a view");
                                Type::U8
                            }
                            Type::List(elem) | Type::Array(elem, _) => {
                                let (ity, _) = check_expr(idx, None, env, ctx, diags, info);
                                if !ity.is_int() && ity != Type::Unknown {
                                    err(diags, "type_mismatch", idx.line, ctx.func, format!("index must be integer, got {}", ity.display()));
                                }
                                *elem
                            }
                            Type::Table(elem) => {
                                let idx_hint = Type::Idx(elem.clone());
                                let (ity, _) = check_expr(idx, Some(&idx_hint), env, ctx, diags, info);
                                if !idx_hint.matches(&ity) {
                                    err(diags, "type_mismatch", idx.line, ctx.func, format!("table index expects {}, got {}", idx_hint.display(), ity.display()));
                                }
                                *elem
                            }
                            other => {
                                let (ity, _) = check_expr(idx, None, env, ctx, diags, info);
                                if !ity.is_int() && ity != Type::Unknown {
                                    err(diags, "type_mismatch", idx.line, ctx.func, format!("index must be integer, got {}", ity.display()));
                                }
                                err(diags, "type_mismatch", stmt.line, ctx.func, format!("cannot index-assign into {}", other.display()));
                                Type::Unknown
                            }
                        }
                    }
                };
                let expected = if lhs_ty == Type::Unknown { None } else { Some(&lhs_ty) };
                let (rty, _) = check_expr(rhs, expected, env, ctx, diags, info);
                if !ctx.in_spec {
                    let target_root = match target {
                        CompoundTarget::Var(name) => Some(name.as_str()),
                        CompoundTarget::Field(base, _) | CompoundTarget::Index(base, _) => root_var_name(base),
                    };
                    if let Some(rname) = target_root {
                        if env.get(rname).is_some_and(|st| st.moved) {
                            err(diags, "use_after_move", stmt.line, ctx.func, format!("value `{rname}` was already moved"));
                        }
                    }
                }
                if *op == BinOp::Add && (lhs_ty == Type::Str || rty == Type::Str) {
                    if !lhs_ty.matches(&Type::Str) || !rty.matches(&Type::Str) {
                        err(diags, "type_mismatch", stmt.line, ctx.func, format!("string concatenation expects str and str, got {} and {}", lhs_ty.display(), rty.display()));
                    }
                } else if lhs_ty != Type::Unknown {
                    let ok = lhs_ty.is_numeric() && (rty.is_numeric() || rty == Type::Unknown) && lhs_ty.matches(&rty);
                    if !ok {
                        let msg = if lhs_ty.is_simd() || rty.is_simd() {
                            format!("compound assignment is not supported for SIMD type {}", lhs_ty.display())
                        } else {
                            format!("compound assignment expects matching numeric types, got {} and {}", lhs_ty.display(), rty.display())
                        };
                        err(diags, "type_mismatch", stmt.line, ctx.func, msg);
                    }
                }
            }
            StmtKind::If(cond, then_b, else_b) => {
                let (cty, _) = check_expr(cond, Some(&Type::Bool), env, ctx, diags, info);
                if !cty.matches(&Type::Bool) {
                    err(diags, "type_mismatch", cond.line, ctx.func, format!("if condition must be bool, got {}", cty.display()));
                }
                let then_block_id = info.alloc_block_id();
                let else_block_id = info.alloc_block_id();
                let then_moved = std::cell::RefCell::new(HashMap::new());
                let else_moved = std::cell::RefCell::new(HashMap::new());
                let then_ctx = CheckCtx { block_id: then_block_id, moved_outer: Some(&then_moved), ..*ctx };
                let else_ctx = CheckCtx { block_id: else_block_id, moved_outer: Some(&else_moved), ..*ctx };
                let then_tx = env.begin_tx();
                let t_ret = check_block(then_b, env, &then_ctx, diags, info);
                let t_div = t_ret || block_does_not_fallthrough(then_b);
                let then_delta = if !t_div {
                    let touched = env.touched_keys_since(&then_tx);
                    check_block_local_linear_touched(env, &touched, then_block_id, stmt.line, ctx, "`if` branch", diags, info);
                    Some(capture_branch_delta_from_touched(env, touched, ctx.loop_depth))
                } else {
                    None
                };
                env.rollback_tx(then_tx);
                let else_tx = env.begin_tx();
                let e_ret = check_block(else_b, env, &else_ctx, diags, info);
                let e_div = e_ret || block_does_not_fallthrough(else_b);
                let else_delta = if !e_div {
                    let touched = env.touched_keys_since(&else_tx);
                    check_block_local_linear_touched(env, &touched, else_block_id, stmt.line, ctx, "`else` branch", diags, info);
                    Some(capture_branch_delta_from_touched(env, touched, ctx.loop_depth))
                } else {
                    None
                };
                env.rollback_tx(else_tx);
                if t_div && e_div {
                    return true;
                }
                if let Some(ref delta) = then_delta {
                    apply_branch_delta(env, delta, info);
                }
                if let Some(ref delta) = else_delta {
                    apply_branch_delta(env, delta, info);
                }
                merge_two_branch_moves(
                    env,
                    &then_moved.borrow(),
                    &else_moved.borrow(),
                    t_div,
                    e_div,
                    stmt.line,
                    ctx,
                    diags,
                );
            }
            StmtKind::While(cond, invariants, body) => {
                let cond_block_id = info.alloc_block_id();
                let cond_moved = std::cell::RefCell::new(HashMap::new());
                let loop_breaks = std::cell::RefCell::new(HashMap::new());
                let cond_ctx = CheckCtx {
                    loop_depth: ctx.loop_depth + 1,
                    block_id: cond_block_id,
                    moved_outer: Some(&cond_moved),
                    loop_breaks: Some(&loop_breaks),
                    ..*ctx
                };
                let loop_block_id = info.alloc_block_id();
                let loop_ctx = CheckCtx {
                    loop_depth: ctx.loop_depth + 1,
                    break_depth: ctx.break_depth + 1,
                    block_id: loop_block_id,
                    loop_breaks: Some(&loop_breaks),
                    ..*ctx
                };
                let cond_tx = env.begin_tx();
                let (cty, _) = check_expr(cond, Some(&Type::Bool), env, &cond_ctx, diags, info);
                if !cty.matches(&Type::Bool) {
                    err(diags, "type_mismatch", cond.line, ctx.func, format!("while condition must be bool, got {}", cty.display()));
                }
                let cond_touched = env.touched_keys_since(&cond_tx);
                check_loop_local_linear_touched(env, &cond_touched, cond_block_id, cond_ctx.loop_depth, cond.line, ctx, "`while` condition", diags, info);
                let cond_assigned = capture_assigned_linear_depths(env, &cond_touched, loop_ctx.loop_depth);
                let cond_delta = capture_branch_delta_from_touched(env, cond_touched, ctx.loop_depth);
                env.rollback_tx(cond_tx);
                apply_branch_delta(env, &cond_delta, info);
                apply_true_moves(env, &cond_moved.borrow(), ctx);
                let body_tx = env.begin_tx();
                apply_assigned_linear_depths(env, &cond_assigned);
                if !invariants.is_empty() {
                    let inv_ctx = CheckCtx { in_spec: true, in_ensures: true, ..*ctx };
                    let inv_tx = env.begin_tx();
                    for inv in invariants {
                        let (ity, _) = check_expr(inv, Some(&Type::Bool), env, &inv_ctx, diags, info);
                        if !ity.matches(&Type::Bool) {
                            err(diags, "type_mismatch", inv.line, ctx.func, format!("invariant clause must be bool, got {}", ity.display()));
                        }
                    }
                    env.rollback_tx(inv_tx);
                }
                let body_ret = check_block(body, env, &loop_ctx, diags, info);
                let body_delta = if !body_ret {
                    let body_touched = env.touched_keys_since(&body_tx);
                    check_loop_local_linear_touched(env, &body_touched, loop_block_id, loop_ctx.loop_depth, stmt.line, ctx, "`while` loop", diags, info);
                    if !block_always_exits_loop(body) {
                        check_loop_refined_linear_overwrite_touched(loop_ctx.loop_depth, env, &body_touched, stmt.line, ctx, diags, info);
                        Some(capture_branch_delta_from_touched(env, body_touched, ctx.loop_depth))
                    } else {
                        None
                    }
                } else {
                    None
                };
                env.rollback_tx(body_tx);
                if let Some(ref delta) = body_delta {
                    apply_branch_delta(env, delta, info);
                }
                propagate_loop_breaks(&loop_breaks, env, ctx, info);
            }
            StmtKind::WhileLet { pat, expr, body } => {
                let cond_block_id = info.alloc_block_id();
                let cond_moved = std::cell::RefCell::new(HashMap::new());
                let loop_breaks = std::cell::RefCell::new(HashMap::new());
                let cond_ctx = CheckCtx {
                    loop_depth: ctx.loop_depth + 1,
                    block_id: cond_block_id,
                    moved_outer: Some(&cond_moved),
                    loop_breaks: Some(&loop_breaks),
                    ..*ctx
                };
                let loop_block_id = info.alloc_block_id();
                let loop_ctx = CheckCtx {
                    loop_depth: ctx.loop_depth + 1,
                    break_depth: ctx.break_depth + 1,
                    block_id: loop_block_id,
                    loop_breaks: Some(&loop_breaks),
                    ..*ctx
                };
                let cond_tx = env.begin_tx();
                let (sty, sreg) = check_expr(expr, None, env, &cond_ctx, diags, info);
                if is_linear(&sty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                    if let ExprKind::Var(v) = &expr.kind {
                        move_var_in_env(v, stmt.line, true, env, &cond_ctx, diags);
                    }
                }
                let cond_touched = env.touched_keys_since(&cond_tx);
                check_loop_local_linear_touched(env, &cond_touched, cond_block_id, cond_ctx.loop_depth, expr.line, ctx, "`while let` condition", diags, info);
                let cond_assigned = capture_assigned_linear_depths(env, &cond_touched, loop_ctx.loop_depth);
                let cond_delta = capture_branch_delta_from_touched(env, cond_touched, ctx.loop_depth);
                env.rollback_tx(cond_tx);
                apply_branch_delta(env, &cond_delta, info);
                apply_true_moves(env, &cond_moved.borrow(), ctx);
                let body_tx = env.begin_tx();
                apply_assigned_linear_depths(env, &cond_assigned);
                match pat {
                    Pattern::Wildcard => {
                        if !ctx.in_spec && is_linear(&sty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                            linear_error(
                                diags,
                                stmt.line,
                                ctx.func,
                                ctx.current_module,
                                &sty,
                                info,
                                format!("cannot discard linear value ({}) with `_` in `while let`", sty.display()),
                            );
                        }
                    }
                    Pattern::Bool(_) => {
                        if !sty.matches(&Type::Bool) {
                            err(diags, "type_mismatch", stmt.line, ctx.func, format!("bool pattern on non-bool type {}", sty.display()));
                        }
                    }
                    Pattern::Int(n) => {
                        check_int_range(*n, &sty, stmt.line, ctx.func, diags);
                        if !sty.is_int() && sty != Type::Unknown {
                            err(diags, "type_mismatch", stmt.line, ctx.func, format!("int pattern on non-integer type {}", sty.display()));
                        }
                    }
                    Pattern::Variant(opt_e, vname, binds) => match &sty {
                        Type::Result(ok_ty, err_ty) => {
                            if let Some(given_e) = opt_e {
                                if given_e != "Result" {
                                    err(diags, "type_mismatch", stmt.line, ctx.func, format!("pattern `{given_e}.{vname}` does not match Result"));
                                }
                            }
                            let expected_ty = match vname.as_str() {
                                "Ok" => Some(ok_ty.as_ref()),
                                "Err" => Some(err_ty.as_ref()),
                                _ => None,
                            };
                            if let Some(bty) = expected_ty {
                                if binds.is_empty() && *bty == Type::Void {
                                } else if binds.len() != 1 {
                                    err(diags, "arity_mismatch", stmt.line, ctx.func, format!("variant `Result.{vname}` has 1 payload, pattern binds {}", binds.len()));
                                } else {
                                    let breg = if bty.is_scalar() { 0 } else { sreg };
                                    let linear = is_linear(bty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props);
                                    if binds[0] == "_" {
                                        if linear {
                                            linear_error(diags, stmt.line, ctx.func, ctx.current_module, bty, info, format!("cannot discard linear payload ({}) with `_`", bty.display()));
                                        }
                                    } else {
                                        insert_var(
                                            env,
                                            binds[0].clone(),
                                            VarState {
                                                inferred_collection: None,
                                                ty: bty.clone(),
                                                owned: true,
                                                mutable: true,
                                                moved: false,
                                                linear,
                                                region: breg,
                                                scope_depth: ctx.arena_depth,
                                                created_block_id: loop_block_id,
                                                live_loop_depth: ctx.loop_depth + 1,
                deferred_moved: false,
                scoped: false,
                readonly: false,
                assigned_linear_depth: 0,
                                                binding_id: info.alloc_binding_id(),
                                            },
                                        );
                                    }
                                }
                            } else {
                                err(diags, "unknown_variant", stmt.line, ctx.func, format!("Result has no variant `{vname}` (expected Ok or Err)"));
                            }
                        }
                        Type::Option(inner_ty) => {
                            if let Some(given_e) = opt_e {
                                if given_e != "Option" {
                                    err(diags, "type_mismatch", stmt.line, ctx.func, format!("pattern `{given_e}.{vname}` does not match Option"));
                                }
                            }
                            match vname.as_str() {
                                "Some" => {
                                    if binds.len() != 1 {
                                        err(diags, "arity_mismatch", stmt.line, ctx.func, format!("variant `Option.Some` has 1 payload, pattern binds {}", binds.len()));
                                    } else {
                                        let breg = if inner_ty.is_scalar() { 0 } else { sreg };
                                        let linear = is_linear(inner_ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props);
                                        if binds[0] == "_" {
                                            if linear {
                                                linear_error(diags, stmt.line, ctx.func, ctx.current_module, inner_ty, info, format!("cannot discard linear payload ({}) with `_`", inner_ty.display()));
                                            }
                                        } else {
                                            insert_var(
                                                env,
                                                binds[0].clone(),
                                                VarState {
                                                    inferred_collection: None,
                                                    ty: inner_ty.as_ref().clone(),
                                                    owned: true,
                                                    mutable: true,
                                                    moved: false,
                                                    linear,
                                                    region: breg,
                                                    scope_depth: ctx.arena_depth,
                                                    created_block_id: loop_block_id,
                                                    live_loop_depth: ctx.loop_depth + 1,
                deferred_moved: false,
                scoped: false,
                readonly: false,
                assigned_linear_depth: 0,
                                                    binding_id: info.alloc_binding_id(),
                                                },
                                            );
                                        }
                                    }
                                }
                                "None" => {
                                    if !binds.is_empty() {
                                        err(diags, "arity_mismatch", stmt.line, ctx.func, format!("variant `Option.None` has 0 payloads, pattern binds {}", binds.len()));
                                    }
                                }
                                _ => {
                                    err(diags, "unknown_variant", stmt.line, ctx.func, format!("Option has no variant `{vname}` (expected Some or None)"));
                                }
                            }
                        }
                        Type::Enum(ename) => {
                            if let Some(given_e) = opt_e {
                                if given_e != ename {
                                    err(diags, "type_mismatch", stmt.line, ctx.func, format!("pattern `{given_e}.{vname}` does not match enum `{ename}`"));
                                }
                            }
                            if let Some(edef) = info.mono.concrete_enums.get(ename.as_str()).cloned() {
                                if let Some(vdef) = edef.variants.iter().find(|v| v.name == *vname) {
                                    if binds.len() != vdef.fields.len() {
                                        err(
                                            diags,
                                            "arity_mismatch",
                                            stmt.line,
                                            ctx.func,
                                            format!("variant `{ename}.{vname}` has {} payload(s), pattern binds {}", vdef.fields.len(), binds.len()),
                                        );
                                    }
                                    let mut seen_binds: HashSet<&str> = HashSet::new();
                                    for (bname, bty) in binds.iter().zip(&vdef.fields) {
                                        let breg = if bty.is_scalar() { 0 } else { sreg };
                                        let linear = is_linear(bty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props);
                                        if bname == "_" {
                                            if linear {
                                                linear_error(diags, stmt.line, ctx.func, ctx.current_module, bty, info, format!("cannot discard linear payload ({}) with `_`", bty.display()));
                                            }
                                        } else if !seen_binds.insert(bname.as_str()) {
                                            err(diags, "duplicate_binding", stmt.line, ctx.func, format!("duplicate binding `{bname}` in pattern `{ename}.{vname}`"));
                                        } else {
                                            insert_var(
                                                env,
                                                bname.clone(),
                                                VarState {
                                                    inferred_collection: None,
                                                    ty: bty.clone(),
                                                    owned: true,
                                                    mutable: true,
                                                    moved: false,
                                                    linear,
                                                    region: breg,
                                                    scope_depth: ctx.arena_depth,
                                                    created_block_id: loop_block_id,
                                                    live_loop_depth: ctx.loop_depth + 1,
                deferred_moved: false,
                scoped: false,
                readonly: false,
                assigned_linear_depth: 0,
                                                    binding_id: info.alloc_binding_id(),
                                                },
                                            );
                                        }
                                    }
                                } else {
                                    err(diags, "unknown_variant", stmt.line, ctx.func, format!("enum `{ename}` has no variant `{vname}`"));
                                }
                            }
                        }
                        _ => {
                            err(diags, "type_mismatch", stmt.line, ctx.func, format!("variant pattern `{vname}` on non-enum type {}", sty.display()));
                        }
                    },
                }
                if !ctx.in_spec {
                    if let Pattern::Variant(_, vname, _) = pat {
                        let mut covered = HashSet::new();
                        covered.insert(vname.clone());
                        if uncovered_variants_have_linear(
                            &sty,
                            &covered,
                            &info.mono.concrete_structs,
                            &info.mono.concrete_enums,
                            &info.type_props,
                        ) {
                            linear_error(
                                diags,
                                stmt.line,
                                ctx.func,
                                ctx.current_module,
                                &sty,
                                info,
                                format!("non-matching `while let` edge would discard linear value ({})", sty.display()),
                            );
                        }
                    }
                }
                let body_ret = check_block(body, env, &loop_ctx, diags, info);
                let body_delta = if !body_ret {
                    let body_touched = env.touched_keys_since(&body_tx);
                    check_loop_local_linear_touched(env, &body_touched, loop_block_id, loop_ctx.loop_depth, stmt.line, ctx, "`while let` loop", diags, info);
                    if !block_always_exits_loop(body) {
                        check_loop_refined_linear_overwrite_touched(loop_ctx.loop_depth, env, &body_touched, stmt.line, ctx, diags, info);
                        Some(capture_branch_delta_from_touched(env, body_touched, ctx.loop_depth))
                    } else {
                        None
                    }
                } else {
                    None
                };
                env.rollback_tx(body_tx);
                if let Some(ref delta) = body_delta {
                    apply_branch_delta(env, delta, info);
                }
                propagate_loop_breaks(&loop_breaks, env, ctx, info);
            }
            StmtKind::For(var, iter, invariants, body) => {
                if matches!(iter.kind, ExprKind::MethodCall(..) | ExprKind::Pipe(..)) {
                    info.insert_text_use(iter.id, library::Use::Loop);
                }
                let viewed_target = if let ExprKind::MethodCall(base, method, _) = &iter.kind {
                    if method == "view" {
                        info.insert_view_loop_iter(iter.id);
                        root_var_name(base)
                            .and_then(|n| env.get(n).map(|st| (n.to_string(), st.created_block_id)))
                    } else {
                        None
                    }
                } else {
                    None
                };
                let (ity, ireg) = check_expr(iter, None, env, ctx, diags, info);
                let elem_ty = match ity {
                    Type::List(elem) | Type::Set(elem) | Type::Table(elem) => *elem,
                    other => {
                        err(diags, "type_mismatch", iter.line, ctx.func, format!("`for` loop expects list, set, table, or `range(...)`, got {}", other.display()));
                        Type::Unknown
                    }
                };
                let loop_block_id = info.alloc_block_id();
                let body_tx = env.begin_tx();
                let var_reg = if elem_ty.is_scalar() { 0 } else { ireg };
                insert_var(
                    env,
                    var.clone(),
                    VarState {
                        inferred_collection: None,
                        ty: elem_ty,
                        owned: false,
                        mutable: false,
                        moved: false,
                        linear: false,
                        region: var_reg,
                        scope_depth: ctx.arena_depth,
                        created_block_id: loop_block_id,
                        live_loop_depth: ctx.loop_depth + 1,
                deferred_moved: false,
                scoped: false,
                readonly: false,
                assigned_linear_depth: 0,
                        binding_id: info.alloc_binding_id(),
                    },
                );
                let loop_breaks = std::cell::RefCell::new(HashMap::new());
                let loop_ctx = CheckCtx {
                    loop_depth: ctx.loop_depth + 1,
                    break_depth: ctx.break_depth + 1,
                    block_id: loop_block_id,
                    loop_breaks: Some(&loop_breaks),
                    ..*ctx
                };
                if let Some(target) = viewed_target.clone() {
                    info.viewed_vars.push(target);
                }
                if !invariants.is_empty() {
                    let inv_ctx = CheckCtx { in_spec: true, in_ensures: true, ..*ctx };
                    let inv_tx = env.begin_tx();
                    for inv in invariants {
                        let (ity, _) = check_expr(inv, Some(&Type::Bool), env, &inv_ctx, diags, info);
                        if !ity.matches(&Type::Bool) {
                            err(diags, "type_mismatch", inv.line, ctx.func, format!("invariant clause must be bool, got {}", ity.display()));
                        }
                    }
                    env.rollback_tx(inv_tx);
                }
                let body_ret = check_block(body, env, &loop_ctx, diags, info);
                if viewed_target.is_some() {
                    info.viewed_vars.pop();
                }
                let body_delta = if !body_ret {
                    let body_touched = env.touched_keys_since(&body_tx);
                    check_loop_local_linear_touched(env, &body_touched, loop_block_id, loop_ctx.loop_depth, stmt.line, ctx, "`for` loop", diags, info);
                    if !block_always_exits_loop(body) {
                        check_loop_refined_linear_overwrite_touched(loop_ctx.loop_depth, env, &body_touched, stmt.line, ctx, diags, info);
                        Some(capture_branch_delta_from_touched(env, body_touched, ctx.loop_depth))
                    } else {
                        None
                    }
                } else {
                    None
                };
                env.rollback_tx(body_tx);
                if let Some(ref delta) = body_delta {
                    apply_branch_delta(env, delta, info);
                }
                propagate_loop_breaks(&loop_breaks, env, ctx, info);
            }
            StmtKind::ForRange(var, start, end, _, invariants, body) => {
                let (st, et) = if is_untyped_int_expr(start) && !is_untyped_int_expr(end) {
                    let (et, _) = check_expr(end, None, env, ctx, diags, info);
                    let sh = if et.is_int() { Some(&et) } else { None };
                    let (st, _) = check_expr(start, sh, env, ctx, diags, info);
                    (st, et)
                } else {
                    let (st, _) = check_expr(start, None, env, ctx, diags, info);
                    let eh = if st.is_int() { Some(&st) } else { None };
                    let (et, _) = check_expr(end, eh, env, ctx, diags, info);
                    (st, et)
                };
                if (!st.is_int() && st != Type::Unknown)
                    || (!et.is_int() && et != Type::Unknown)
                    || !st.matches(&et)
                {
                    err(
                        diags,
                        "type_mismatch",
                        stmt.line,
                        ctx.func,
                        format!("range bounds must be matching integer types, got {} and {}", st.display(), et.display()),
                    );
                }
                let elem_ty = if st.is_int() {
                    st
                } else if et.is_int() {
                    et
                } else {
                    Type::I64
                };
                let loop_block_id = info.alloc_block_id();
                let body_tx = env.begin_tx();
                insert_var(
                    env,
                    var.clone(),
                    VarState {
                        inferred_collection: None,
                        ty: elem_ty,
                        owned: false,
                        mutable: false,
                        moved: false,
                        linear: false,
                        region: 0,
                        scope_depth: ctx.arena_depth,
                        created_block_id: loop_block_id,
                        live_loop_depth: ctx.loop_depth + 1,
                deferred_moved: false,
                scoped: false,
                readonly: false,
                assigned_linear_depth: 0,
                        binding_id: info.alloc_binding_id(),
                    },
                );
                if !invariants.is_empty() {
                    let inv_ctx = CheckCtx { in_spec: true, in_ensures: true, ..*ctx };
                    let inv_tx = env.begin_tx();
                    for inv in invariants {
                        let (ity, _) = check_expr(inv, Some(&Type::Bool), env, &inv_ctx, diags, info);
                        if !ity.matches(&Type::Bool) {
                            err(diags, "type_mismatch", inv.line, ctx.func, format!("invariant clause must be bool, got {}", ity.display()));
                        }
                    }
                    env.rollback_tx(inv_tx);
                }
                let loop_breaks = std::cell::RefCell::new(HashMap::new());
                let loop_ctx = CheckCtx {
                    loop_depth: ctx.loop_depth + 1,
                    break_depth: ctx.break_depth + 1,
                    block_id: loop_block_id,
                    loop_breaks: Some(&loop_breaks),
                    ..*ctx
                };
                let body_ret = check_block(body, env, &loop_ctx, diags, info);
                let body_delta = if !body_ret {
                    let body_touched = env.touched_keys_since(&body_tx);
                    check_loop_local_linear_touched(env, &body_touched, loop_block_id, loop_ctx.loop_depth, stmt.line, ctx, "`for` loop", diags, info);
                    if !block_always_exits_loop(body) {
                        check_loop_refined_linear_overwrite_touched(loop_ctx.loop_depth, env, &body_touched, stmt.line, ctx, diags, info);
                        Some(capture_branch_delta_from_touched(env, body_touched, ctx.loop_depth))
                    } else {
                        None
                    }
                } else {
                    None
                };
                env.rollback_tx(body_tx);
                if let Some(ref delta) = body_delta {
                    apply_branch_delta(env, delta, info);
                }
                propagate_loop_breaks(&loop_breaks, env, ctx, info);
            }
            StmtKind::Break | StmtKind::Continue => {
                let is_continue = matches!(stmt.kind, StmtKind::Continue);
                let kw = if is_continue { "continue" } else { "break" };
                if ctx.break_depth == 0 {
                    err(diags, "invalid_control_flow", stmt.line, ctx.func, format!("`{kw}` can only be used inside a `while` or `for` loop"));
                } else {
                    for (name, st) in env.iter() {
                        let blocks_jump = st.live_loop_depth >= ctx.loop_depth
                            || (is_continue && st.assigned_linear_depth >= ctx.loop_depth);
                        if st.linear && !st.moved && blocks_jump {
                            let display = display_var_name(name);
                            linear_error(
                                diags,
                                stmt.line,
                                ctx.func,
                                ctx.current_module,
                                &st.ty,
                                info,
                                format!("linear value `{display}` ({}) was not consumed before `{kw}`", st.ty.display()),
                            );
                        } else if !is_continue && st.linear && !st.moved {
                            if let Some(breaks) = ctx.loop_breaks {
                                let written_here = st.assigned_linear_depth >= ctx.loop_depth;
                                breaks
                                    .borrow_mut()
                                    .entry(st.binding_id)
                                    .and_modify(|e| {
                                        e.1 = merge_type(&e.1, &st.ty);
                                        e.2 = e.2 || written_here;
                                    })
                                    .or_insert_with(|| (display_var_name(name).to_owned(), st.ty.clone(), written_here));
                            }
                        }
                    }
                    check_inflight_linear(&info.in_flight_linear, ctx.loop_depth, stmt.line, ctx.func, kw, diags);
                }
                return true;
            }
            StmtKind::Assert(e) => {
                let (ty, _) = check_expr(e, Some(&Type::Bool), env, ctx, diags, info);
                if !ty.matches(&Type::Bool) {
                    err(diags, "type_mismatch", e.line, ctx.func, format!("assert condition must be bool, got {}", ty.display()));
                }
            }
            StmtKind::Match(scrutinee, arms) => {
                let (sty, sreg) = check_expr(scrutinee, None, env, ctx, diags, info);
                if is_linear(&sty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                    if let ExprKind::Var(v) = &scrutinee.kind {
                        move_var_in_env(v, stmt.line, true, env, ctx, diags);
                    }
                }
                let mut covered_variants: HashSet<String> = HashSet::new();
                let mut covered_bools: HashSet<bool> = HashSet::new();
                let mut has_wildcard = false;
                let mut all_ret = !arms.is_empty();
                let mut non_ret_moves: Vec<HashMap<usize, (String, bool)>> = Vec::new();
                let mut fallthrough_deltas: Vec<BranchDelta> = Vec::new();

                for arm in arms {
                    let arm_block_id = info.alloc_block_id();
                    let arm_moved = std::cell::RefCell::new(HashMap::new());
                    let arm_ctx = CheckCtx { block_id: arm_block_id, moved_outer: Some(&arm_moved), ..*ctx };
                    let arm_tx = env.begin_tx();
                    match &arm.pattern {
                        Pattern::Wildcard => {
                            if !ctx.in_spec
                                && uncovered_variants_have_linear(
                                    &sty,
                                    &covered_variants,
                                    &info.mono.concrete_structs,
                                    &info.mono.concrete_enums,
                                    &info.type_props,
                                )
                            {
                                linear_error(
                                    diags,
                                    arm.line,
                                    ctx.func,
                                    ctx.current_module,
                                    &sty,
                                    info,
                                    format!("cannot discard linear value ({}) with `_`", sty.display()),
                                );
                            }
                            has_wildcard = true;
                        }
                        Pattern::Bool(b) => {
                            if !sty.matches(&Type::Bool) {
                                err(diags, "type_mismatch", arm.line, ctx.func, format!("bool pattern on non-bool type {}", sty.display()));
                            }
                            covered_bools.insert(*b);
                        }
                        Pattern::Int(n) => {
                            check_int_range(*n, &sty, arm.line, ctx.func, diags);
                            if !sty.is_int() && sty != Type::Unknown {
                                err(diags, "type_mismatch", arm.line, ctx.func, format!("int pattern on non-integer type {}", sty.display()));
                            }
                        }
                        Pattern::Variant(opt_e, vname, binds) => match &sty {
                            Type::Result(ok_ty, err_ty) => {
                                if let Some(given_e) = opt_e {
                                    if given_e != "Result" {
                                        err(diags, "type_mismatch", arm.line, ctx.func, format!("pattern `{given_e}.{vname}` does not match Result"));
                                    }
                                }
                                let expected_ty = match vname.as_str() {
                                    "Ok" => Some(ok_ty.as_ref()),
                                    "Err" => Some(err_ty.as_ref()),
                                    _ => None,
                                };
                                if let Some(bty) = expected_ty {
                                    if binds.is_empty() && *bty == Type::Void {
                                    } else if binds.len() != 1 {
                                        err(diags, "arity_mismatch", arm.line, ctx.func, format!("variant `Result.{vname}` has 1 payload, pattern binds {}", binds.len()));
                                    } else {
                                        let breg = if bty.is_scalar() { 0 } else { sreg };
                                        let linear = is_linear(bty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props);
                                        if binds[0] == "_" {
                                            if linear {
                                                linear_error(diags, arm.line, ctx.func, ctx.current_module, bty, info, format!("cannot discard linear payload ({}) with `_`", bty.display()));
                                            }
                                        } else {
                                            insert_var(
                                                env,
                                                binds[0].clone(),
                                                VarState {
                                                    inferred_collection: None,
                                                    ty: bty.clone(),
                                                    owned: true,
                                                    mutable: true,
                                                    moved: false,
                                                    linear,
                                                    region: breg,
                                                    scope_depth: ctx.arena_depth,
                                                    created_block_id: arm_block_id,
                                                    live_loop_depth: ctx.loop_depth,
                deferred_moved: false,
                scoped: false,
                readonly: false,
                assigned_linear_depth: 0,
                                                    binding_id: info.alloc_binding_id(),
                                                },
                                            );
                                        }
                                    }
                                    covered_variants.insert(vname.clone());
                                } else {
                                    err(diags, "unknown_variant", arm.line, ctx.func, format!("Result has no variant `{vname}` (expected Ok or Err)"));
                                }
                            }
                            Type::Option(inner_ty) => {
                                if let Some(given_e) = opt_e {
                                    if given_e != "Option" {
                                        err(diags, "type_mismatch", arm.line, ctx.func, format!("pattern `{given_e}.{vname}` does not match Option"));
                                    }
                                }
                                match vname.as_str() {
                                    "Some" => {
                                        if binds.len() != 1 {
                                            err(diags, "arity_mismatch", arm.line, ctx.func, format!("variant `Option.Some` has 1 payload, pattern binds {}", binds.len()));
                                        } else {
                                            let breg = if inner_ty.is_scalar() { 0 } else { sreg };
                                            let linear = is_linear(inner_ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props);
                                            if binds[0] == "_" {
                                                if linear {
                                                    linear_error(diags, arm.line, ctx.func, ctx.current_module, inner_ty, info, format!("cannot discard linear payload ({}) with `_`", inner_ty.display()));
                                                }
                                            } else {
                                                insert_var(
                                                    env,
                                                    binds[0].clone(),
                                                    VarState {
                                                        inferred_collection: None,
                                                        ty: inner_ty.as_ref().clone(),
                                                        owned: true,
                                                        mutable: true,
                                                        moved: false,
                                                        linear,
                                                        region: breg,
                                                        scope_depth: ctx.arena_depth,
                                                        created_block_id: arm_block_id,
                                                        live_loop_depth: ctx.loop_depth,
                deferred_moved: false,
                scoped: false,
                readonly: false,
                assigned_linear_depth: 0,
                                                        binding_id: info.alloc_binding_id(),
                                                    },
                                                );
                                            }
                                        }
                                        covered_variants.insert("Some".into());
                                    }
                                    "None" => {
                                        if !binds.is_empty() {
                                            err(diags, "arity_mismatch", arm.line, ctx.func, format!("variant `Option.None` has 0 payloads, pattern binds {}", binds.len()));
                                        }
                                        covered_variants.insert("None".into());
                                    }
                                    _ => {
                                        err(diags, "unknown_variant", arm.line, ctx.func, format!("Option has no variant `{vname}` (expected Some or None)"));
                                    }
                                }
                            }
                            Type::Enum(ename) => {
                                if let Some(given_e) = opt_e {
                                    if given_e != ename {
                                        err(diags, "type_mismatch", arm.line, ctx.func, format!("pattern `{given_e}.{vname}` does not match enum `{ename}`"));
                                    }
                                }
                                if let Some(edef) = info.mono.concrete_enums.get(ename.as_str()).cloned() {
                                    if let Some(vdef) = edef.variants.iter().find(|v| v.name == *vname) {
                                        if binds.len() != vdef.fields.len() {
                                            err(
                                                diags,
                                                "arity_mismatch",
                                                arm.line,
                                                ctx.func,
                                                format!("variant `{ename}.{vname}` has {} payload(s), pattern binds {}", vdef.fields.len(), binds.len()),
                                            );
                                        }
                                        let mut seen_binds: HashSet<&str> = HashSet::new();
                                        for (bname, bty) in binds.iter().zip(&vdef.fields) {
                                            let breg = if bty.is_scalar() { 0 } else { sreg };
                                            let linear = is_linear(bty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props);
                                            if bname == "_" {
                                                if linear {
                                                    linear_error(diags, arm.line, ctx.func, ctx.current_module, bty, info, format!("cannot discard linear payload ({}) with `_`", bty.display()));
                                                }
                                            } else if !seen_binds.insert(bname.as_str()) {
                                                err(diags, "duplicate_binding", arm.line, ctx.func, format!("duplicate binding `{bname}` in pattern `{ename}.{vname}`"));
                                            } else {
                                                insert_var(
                                                    env,
                                                    bname.clone(),
                                                    VarState {
                                                        inferred_collection: None,
                                                        ty: bty.clone(),
                                                        owned: true,
                                                        mutable: true,
                                                        moved: false,
                                                        linear,
                                                        region: breg,
                                                        scope_depth: ctx.arena_depth,
                                                        created_block_id: arm_block_id,
                                                        live_loop_depth: ctx.loop_depth,
                deferred_moved: false,
                scoped: false,
                readonly: false,
                assigned_linear_depth: 0,
                                                        binding_id: info.alloc_binding_id(),
                                                    },
                                                );
                                            }
                                        }
                                        covered_variants.insert(vname.clone());
                                    } else {
                                        err(diags, "unknown_variant", arm.line, ctx.func, format!("enum `{ename}` has no variant `{vname}`"));
                                    }
                                }
                            }
                            _ => {
                                err(diags, "type_mismatch", arm.line, ctx.func, format!("variant pattern `{vname}` on non-enum type {}", sty.display()));
                            }
                        },
                    }
                    let arm_ret = check_block(&arm.body, env, &arm_ctx, diags, info);
                    let arm_div = arm_ret || block_does_not_fallthrough(&arm.body);
                    if !arm_div {
                        let touched = env.touched_keys_since(&arm_tx);
                        check_block_local_linear_touched(env, &touched, arm_block_id, arm.line, ctx, "`match` arm", diags, info);
                        all_ret = false;
                        non_ret_moves.push(arm_moved.into_inner());
                        fallthrough_deltas.push(capture_branch_delta_from_touched(env, touched, ctx.loop_depth));
                    }
                    env.rollback_tx(arm_tx);
                }

                if !has_wildcard {
                    match &sty {
                        Type::Result(_, _) => {
                            let missing: Vec<&str> = ["Ok", "Err"].into_iter().filter(|v| !covered_variants.contains(*v)).collect();
                            if !missing.is_empty() {
                                err(diags, "non_exhaustive_match", stmt.line, ctx.func, format!("non-exhaustive match on `Result`: missing {}", missing.join(", ")));
                            }
                        }
                        Type::Option(_) => {
                            let missing: Vec<&str> = ["Some", "None"].into_iter().filter(|v| !covered_variants.contains(*v)).collect();
                            if !missing.is_empty() {
                                err(diags, "non_exhaustive_match", stmt.line, ctx.func, format!("non-exhaustive match on `Option`: missing {}", missing.join(", ")));
                            }
                        }
                        Type::Enum(ename) => {
                            if let Some(edef) = info.mono.concrete_enums.get(ename.as_str()) {
                                let missing: Vec<&str> = edef
                                    .variants
                                    .iter()
                                    .filter(|v| !covered_variants.contains(&v.name))
                                    .map(|v| v.name.as_str())
                                    .collect();
                                if !missing.is_empty() {
                                    err(diags, "non_exhaustive_match", stmt.line, ctx.func, format!("non-exhaustive match on `{ename}`: missing {}", missing.join(", ")));
                                }
                            }
                        }
                        Type::Bool => {
                            if !covered_bools.contains(&true) || !covered_bools.contains(&false) {
                                err(diags, "non_exhaustive_match", stmt.line, ctx.func, "non-exhaustive match on `bool`");
                            }
                        }
                        _ => {
                            err(diags, "non_exhaustive_match", stmt.line, ctx.func, format!("non-exhaustive match on `{}`: add `_` arm", sty.display()));
                        }
                    }
                }

                if all_ret {
                    return true;
                }
                for delta in &fallthrough_deltas {
                    apply_branch_delta(env, delta, info);
                }
                merge_multi_branch_moves(env, &non_ret_moves, stmt.line, ctx, "only some `match` arms", diags);
            }
            StmtKind::Arena(body) | StmtKind::Handle(_, _, body) | StmtKind::Block(body) => {
                let mut needs = ctx.needs.to_vec();
                let arena = matches!(stmt.kind, StmtKind::Arena(_));
                if let StmtKind::Handle(effect, provider, _) = &stmt.kind {
                    systems::check_handle(effect, provider, env, ctx, diags, info);
                    needs.push(effect.clone());
                }
                let inner_block_id = info.alloc_block_id();
                let inner_moved = std::cell::RefCell::new(HashMap::new());
                let inner_ctx = CheckCtx { needs: &needs, arena_depth: ctx.arena_depth + usize::from(arena), block_id: inner_block_id, moved_outer: Some(&inner_moved), ..*ctx };
                let inner_tx = env.begin_tx();
                let ret = check_block(body, env, &inner_ctx, diags, info);
                if ret {
                    env.rollback_tx(inner_tx);
                    return true;
                }
                let touched = env.touched_keys_since(&inner_tx);
                check_block_local_linear_touched(env, &touched, inner_block_id, stmt.line, ctx, if arena { "`arena` block" } else { "`handle` block" }, diags, info);
                let delta = if !block_does_not_fallthrough(body) {
                    Some(capture_branch_delta_from_touched(env, touched, ctx.loop_depth))
                } else {
                    None
                };
                env.rollback_tx(inner_tx);
                if let Some(ref delta) = delta {
                    apply_branch_delta(env, delta, info);
                }
                apply_single_block_moves(env, &inner_moved.borrow(), ctx);
            }
            StmtKind::Scope(body) => {
                if !has_async_or_par(ctx.needs, info) {
                    err(diags, "missing_capability", stmt.line, ctx.func, "a `scope` block requires `needs { async }` or `needs { par }` on enclosing function");
                }
                let inner_block_id = info.alloc_block_id();
                let inner_moved = std::cell::RefCell::new(HashMap::new());
                let inner_ctx = CheckCtx { scope_depth: ctx.scope_depth + 1, block_id: inner_block_id, moved_outer: Some(&inner_moved), ..*ctx };
                let inner_tx = env.begin_tx();
                let ret = check_block(body, env, &inner_ctx, diags, info);
                if ret {
                    env.rollback_tx(inner_tx);
                    return true;
                }
                let touched = env.touched_keys_since(&inner_tx);
                check_block_local_linear_touched(env, &touched, inner_block_id, stmt.line, ctx, "`scope` block", diags, info);
                let delta = if !block_does_not_fallthrough(body) {
                    Some(capture_branch_delta_from_touched(env, touched, ctx.loop_depth))
                } else {
                    None
                };
                env.rollback_tx(inner_tx);
                if let Some(ref delta) = delta {
                    apply_branch_delta(env, delta, info);
                }
                apply_single_block_moves(env, &inner_moved.borrow(), ctx);
            }
            StmtKind::Lock { mutex, binding, is_mut, body } => {
                if ctx.in_spec {
                    err(diags, "impure_contract", stmt.line, ctx.func, "cannot use `lock` inside a contract or invariant");
                }
                let (mty, _) = check_expr(mutex, None, env, ctx, diags, info);
                let inner_ty = match mty {
                    Type::Mutex(inner) => *inner,
                    Type::Unknown => Type::Unknown,
                    other => {
                        err(
                            diags,
                            "type_mismatch",
                            mutex.line,
                            ctx.func,
                            format!("`lock` expects a `Mutex<T>`, got {}", other.display()),
                        );
                        Type::Unknown
                    }
                };
                let lock_key = lock_target_key(mutex);
                let pushed = if let Some(ref key) = lock_key {
                    if info.locked_targets.iter().any(|k| k == key) {
                        err(
                            diags,
                            "mutex_reentrant_lock",
                            stmt.line,
                            ctx.func,
                            format!("cannot lock `{key}` while it is already locked in an enclosing `lock` block"),
                        );
                        false
                    } else {
                        info.locked_targets.push(key.clone());
                        true
                    }
                } else {
                    false
                };
                let bind_block_id = info.alloc_block_id();
                let body_block_id = info.alloc_block_id();
                if !*is_mut {
                    info.insert_readonly_lock_block(bind_block_id);
                }
                let inner_moved = std::cell::RefCell::new(HashMap::new());
                let inner_ctx = CheckCtx { block_id: body_block_id, moved_outer: Some(&inner_moved), ..*ctx };
                let inner_tx = env.begin_tx();
                insert_var(
                    env,
                    binding.clone(),
                    VarState {
                        inferred_collection: None,
                        ty: inner_ty,
                        owned: false,
                        mutable: *is_mut,
                        moved: false,
                        linear: false,
                        region: 0,
                        scope_depth: ctx.arena_depth,
                        created_block_id: bind_block_id,
                        live_loop_depth: ctx.loop_depth,
                deferred_moved: false,
                scoped: false,
                readonly: false,
                assigned_linear_depth: 0,
                        binding_id: info.alloc_binding_id(),
                    },
                );
                let ret = check_block(body, env, &inner_ctx, diags, info);
                if pushed {
                    info.locked_targets.pop();
                }
                if ret {
                    env.rollback_tx(inner_tx);
                    return true;
                }
                let touched = env.touched_keys_since(&inner_tx);
                check_block_local_linear_touched(env, &touched, body_block_id, stmt.line, ctx, "`lock` block", diags, info);
                let delta = if !block_does_not_fallthrough(body) {
                    Some(capture_branch_delta_from_touched(env, touched, ctx.loop_depth))
                } else {
                    None
                };
                env.rollback_tx(inner_tx);
                if let Some(ref delta) = delta {
                    apply_branch_delta(env, delta, info);
                }
                apply_single_block_moves(env, &inner_moved.borrow(), ctx);
            }
            StmtKind::Spawn(fname, args) => {
                if ctx.scope_depth == 0 {
                    err(diags, "spawn_outside_scope", stmt.line, ctx.func, "`spawn` can only be used inside a `scope` block");
                }
                if !has_async_or_par(ctx.needs, info) {
                    err(diags, "missing_capability", stmt.line, ctx.func, "`spawn` requires `needs { async }` or `needs { par }` on enclosing function");
                }
                let resolved = info.resolve_func_name(fname, ctx);
                let Some(callee) = resolved.as_deref().and_then(|r| info.mono.concrete_funcs.get_arc(r)) else {
                    if info.priv_func_names.contains(fname) {
                        err(diags, "private_function", stmt.line, ctx.func, format!("cannot call private function `{fname}` outside its defining module"));
                    } else {
                        err(diags, "unbound_name", stmt.line, ctx.func, format!("unknown function `{fname}` in `spawn`"));
                    }
                    continue;
                };
                check_visibility(fname, &callee, stmt.line, ctx, diags);
                for req_cap in &callee.needs {
                    if info.systems.effects.contains_key(req_cap) {
                        err(diags, "handler_escape", stmt.line, ctx.func, format!("spawned function `{fname}` must install its own `{req_cap}` handler"));
                    } else if !has_cap(ctx.needs, req_cap, info) {
                        err(diags, "missing_capability", stmt.line, ctx.func, format!("spawning `{fname}` requires `needs {{ {req_cap} }}`"));
                    }
                }
                if args.len() != callee.params.len() {
                    err(diags, "arity_mismatch", stmt.line, ctx.func, format!("`{fname}` expects {} args, got {}", callee.params.len(), args.len()));
                }
                let inflight_mark = info.in_flight_linear.len();
                for (arg, param) in args.iter().zip(&callee.params) {
                    let (aty, areg) = check_expr(&arg.expr, Some(&param.ty), env, ctx, diags, info);
                    if areg > 0 {
                        err(diags, "arena_escape", arg.expr.line, ctx.func, "cannot pass arena-allocated value to `spawn`ed task");
                    }
                    if !aty.matches(&param.ty) {
                        err(diags, "type_mismatch", arg.expr.line, ctx.func, format!("arg `{}` to `{fname}` expects {}, got {}", param.name, param.ty.display(), aty.display()));
                    }
                    if param.is_mut
                        || contains_shared_mut_collection(&aty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props)
                        || contains_shared_mut_collection(&param.ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props)
                    {
                        err(
                            diags,
                            "spawn_shared_mut",
                            arg.expr.line,
                            ctx.func,
                            format!(
                                "cannot pass `{}` (shared mutable collection or `mut` parameter) to `spawn`ed `{fname}`",
                                param.ty.display()
                            ),
                        );
                    }
                    refine_var_type(&arg.expr, &param.ty, env, info);
                    if param.is_move {
                        if !arg.is_move {
                            err(diags, "missing_move", arg.expr.line, ctx.func, format!("parameter `{}` of `{fname}` takes ownership: write `move ...`", param.name));
                        }
                        if let ExprKind::Var(v) = &arg.expr.kind {
                            move_var_in_env(v, arg.expr.line, true, env, ctx, diags);
                        }
                        if !ctx.in_spec && is_linear(&aty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                            info.in_flight_linear.push(ctx.loop_depth);
                        }
                    }
                }
                info.in_flight_linear.truncate(inflight_mark);
            }
            StmtKind::Defer(body) => {
                let defer_block_id = info.alloc_block_id();
                let moved_track = std::cell::RefCell::new(HashMap::new());
                let defer_ctx = CheckCtx {
                    in_defer: true,
                    break_depth: 0,
                    block_id: defer_block_id,
                    moved_outer: Some(&moved_track),
                    ..*ctx
                };
                let defer_tx = env.begin_tx();
                let _ = check_block(body, env, &defer_ctx, diags, info);
                let touched = env.touched_keys_since(&defer_tx);
                check_block_local_linear_touched(env, &touched, defer_block_id, stmt.line, ctx, "`defer`", diags, info);
                let delta = capture_branch_delta_from_touched(env, touched, ctx.loop_depth);
                env.rollback_tx(defer_tx);
                apply_branch_delta(env, &delta, info);
                let moved_map = moved_track.borrow();
                if !moved_map.is_empty() {
                    let mut affected: Vec<(usize, String, bool)> = moved_map
                        .iter()
                        .filter(|(_, (name, _))| !name.starts_with('\0'))
                        .map(|(&id, (name, m))| (id, name.clone(), *m))
                        .collect();
                    affected.sort_unstable_by_key(|(id, _, _)| *id);
                    for (orig_id, name, m) in affected {
                        let Some((is_lin, orig_moved, orig_deferred, ty_clone)) = env
                            .get(&name)
                            .filter(|st| st.binding_id == orig_id)
                            .map(|st| (st.linear, st.moved, st.deferred_moved, st.ty.clone()))
                        else {
                            continue;
                        };
                        let next_moved = if is_lin && !m {
                            linear_error(
                                diags,
                                stmt.line,
                                ctx.func,
                                ctx.current_module,
                                &ty_clone,
                                info,
                                format!("linear value `{name}` ({}) reassigned in `defer` was never consumed", ty_clone.display()),
                            );
                            true
                        } else {
                            m
                        };
                        let needs_deferred = is_lin && !orig_deferred;
                        let needs_moved = next_moved != orig_moved;
                        if needs_deferred || needs_moved {
                            if let Some(st) = env.get_mut(&name) {
                                if needs_deferred {
                                    st.deferred_moved = true;
                                }
                                if needs_moved {
                                    st.moved = next_moved;
                                }
                            }
                        }
                        if let Some(parent) = ctx.moved_outer {
                            parent.borrow_mut().insert(orig_id, (name, next_moved));
                        }
                    }
                }
            }
            StmtKind::Return(opt) => {
                if ctx.in_defer {
                    err(diags, "invalid_control_flow", stmt.line, ctx.func, "cannot use `return` inside `defer`");
                }
                let (ty, region) = match opt {
                    Some(e) => {
                        let (t, r) = check_expr(e, Some(ctx.ret_ty), env, ctx, diags, info);
                        if !ctx.in_spec && is_linear(&t, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                            if let ExprKind::Var(v) = &e.kind {
                                if let Some(st) = env.get_mut(v) {
                                    if st.scoped {
                                        err(diags, "scoped_move", e.line, ctx.func, format!("cannot return scoped owner `{v}`"));
                                    } else if !st.owned {
                                        err(
                                            diags,
                                            "moved_borrow",
                                            e.line,
                                            ctx.func,
                                            format!("cannot move out of borrowed parameter `{v}`"),
                                        );
                                    } else {
                                        if let Some(track) = ctx.moved_outer {
                                            track.borrow_mut().insert(st.binding_id, (v.clone(), true));
                                        }
                                        st.moved = true;
                                    }
                                }
                            }
                        }
                        (t, r)
                    }
                    None => (Type::Void, 0),
                };
                if region > 0 {
                    err(diags, "arena_escape", stmt.line, ctx.func, "cannot return arena-allocated value outside its `arena` block");
                }
                if !ty.matches(ctx.ret_ty) {
                    err(diags, "type_mismatch", stmt.line, ctx.func, format!("return type mismatch: expected {}, got {}", ctx.ret_ty.display(), ty.display()));
                }
                if let Some(e) = opt {
                    refine_var_type(e, ctx.ret_ty, env, info);
                }
                check_linear_consumed(env, stmt.line, ctx, diags, info);
                check_inflight_linear(&info.in_flight_linear, 0, stmt.line, ctx.func, "return", diags);
                return true;
            }
            StmtKind::Expr(e) => {
                let (ty, _) = check_expr(e, None, env, ctx, diags, info);
                if is_linear(&ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                    linear_error(diags, stmt.line, ctx.func, ctx.current_module, &ty, info, format!("discarded linear value of type {}", ty.display()));
                } else if matches!(ty, Type::Result(_, _)) {
                    let message = format!("unused Result value of type {} must be handled", ty.display());
                    let already = info
                        .info
                        .warnings
                        .iter()
                        .any(|w| w.code == "unused_result" && w.line == stmt.line && w.message == message);
                    if !already {
                        let hint = diagnostic_hint("unused_result", &message);
                        info.info.warnings.push(Diagnostic {
                            code: "unused_result",
                            line: stmt.line,
                            func: ctx.func.to_string(),
                            message,
                            hint,
                        });
                    }
                }
            }
        }
    }
    false
}

fn set_refined_origin(origin: usize, ty: &Type, info: &mut CheckInfo) {
    let prev = info.info.expr_type(origin).clone();
    let merged = merge_type(&prev, ty);
    if merged == prev {
        return;
    }
    info.set(origin, merged.clone());
    if let Type::Tuple(elems) = &merged {
        if let Some(child_origins) = info.tuple_elem_origins.get(&origin).cloned() {
            for (co, ety) in child_origins.into_iter().zip(elems.iter()) {
                set_refined_origin(co, ety, info);
            }
        }
    }
    if let Some(parents) = info.parent_tuple_origin.get(&origin).cloned() {
        for (parent_id, elem_idx) in parents {
            if let Type::Tuple(mut pelems) = info.info.expr_type(parent_id).clone() {
                if elem_idx < pelems.len() {
                    pelems[elem_idx] = merge_type(&pelems[elem_idx], &merged);
                    set_refined_origin(parent_id, &Type::Tuple(pelems), info);
                }
            }
        }
    }
}

fn block_does_not_fallthrough(stmts: &[Stmt]) -> bool {
    for stmt in stmts {
        match &stmt.kind {
            StmtKind::Return(_) | StmtKind::Break | StmtKind::Continue => return true,
            StmtKind::Let(_, _, _, e)
            | StmtKind::ScopedLet(_, _, _, e)
            | StmtKind::LetTuple(_, _, e)
            | StmtKind::Assign(_, e)
            | StmtKind::Assert(e)
            | StmtKind::Expr(e)
            | StmtKind::For(_, e, _, _) => {
                if expr_always_diverges(e) {
                    return true;
                }
            }
            StmtKind::FieldAssign(base, _, val) | StmtKind::ForRange(_, base, val, _, _, _) => {
                if expr_always_diverges(base) || expr_always_diverges(val) {
                    return true;
                }
            }
            StmtKind::IndexAssign(base, idx, val) => {
                if expr_always_diverges(base) || expr_always_diverges(idx) || expr_always_diverges(val) {
                    return true;
                }
            }
            StmtKind::CompoundAssign(target, _, val) => {
                let target_div = match target {
                    CompoundTarget::Var(_) => false,
                    CompoundTarget::Field(base, _) => expr_always_diverges(base),
                    CompoundTarget::Index(base, idx) => expr_always_diverges(base) || expr_always_diverges(idx),
                };
                if target_div || expr_always_diverges(val) {
                    return true;
                }
            }
            StmtKind::Spawn(_, args) => {
                if args.iter().any(|a| expr_always_diverges(&a.expr)) {
                    return true;
                }
            }
            StmtKind::If(cond, tb, eb) => {
                if expr_always_diverges(cond)
                    || (!eb.is_empty() && block_does_not_fallthrough(tb) && block_does_not_fallthrough(eb))
                {
                    return true;
                }
            }
            StmtKind::Match(scrut, arms) => {
                if expr_always_diverges(scrut)
                    || (!arms.is_empty() && arms.iter().all(|a| block_does_not_fallthrough(&a.body)))
                {
                    return true;
                }
            }
            StmtKind::Handle(_, provider, b) => {
                if expr_always_diverges(provider) || block_does_not_fallthrough(b) {
                    return true;
                }
            }
            StmtKind::Lock { mutex, body: b, .. } => {
                if expr_always_diverges(mutex) || block_does_not_fallthrough(b) {
                    return true;
                }
            }
            StmtKind::Arena(b) | StmtKind::Scope(b) | StmtKind::Block(b) => {
                if block_does_not_fallthrough(b) {
                    return true;
                }
            }
            StmtKind::While(..) | StmtKind::WhileLet { .. } | StmtKind::Defer(_) => {}
        }
    }
    false
}

fn expr_always_diverges(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::If(c, t, e) => {
            expr_always_diverges(c)
                || e.as_deref().is_some_and(|el| expr_always_diverges(t) && expr_always_diverges(el))
        }
        ExprKind::Match(s, arms) => {
            expr_always_diverges(s)
                || (!arms.is_empty()
                    && arms.iter().all(|a| {
                        block_does_not_fallthrough(&a.stmts)
                            || a.value.as_deref().is_some_and(expr_always_diverges)
                    }))
        }
        ExprKind::Lock { mutex, stmts, value, .. } => {
            expr_always_diverges(mutex)
                || block_does_not_fallthrough(stmts)
                || value.as_deref().is_some_and(expr_always_diverges)
        }
        ExprKind::Binary(op, lhs, rhs) => {
            expr_always_diverges(lhs)
                || (!matches!(op, BinOp::And | BinOp::Or | BinOp::Implies) && expr_always_diverges(rhs))
        }
        ExprKind::Unary(_, inner)
        | ExprKind::Field(inner, _)
        | ExprKind::Try(inner)
        | ExprKind::Old(inner) => expr_always_diverges(inner),
        ExprKind::Index(base, idx) => expr_always_diverges(base) || expr_always_diverges(idx),
        ExprKind::Slice(base, start, end) => {
            expr_always_diverges(base)
                || start.as_deref().is_some_and(expr_always_diverges)
                || end.as_deref().is_some_and(expr_always_diverges)
        }
        ExprKind::Call(_, _, args) => args.iter().any(|a| expr_always_diverges(&a.expr)),
        ExprKind::MethodCall(base, method, args) => {
            expr_always_diverges(base)
                || (method != "unwrap_or" && args.iter().any(|a| expr_always_diverges(&a.expr)))
        }
        ExprKind::Pipe(lhs, rhs) => {
            expr_always_diverges(lhs)
                || (!matches!(&rhs.kind, ExprKind::Call(n, _, _) if n == "unwrap_or")
                    && expr_always_diverges(rhs))
        }
        ExprKind::ListLit(items, _) | ExprKind::TupleLit(items) => items.iter().any(expr_always_diverges),
        ExprKind::MapLit(entries) => {
            entries.iter().any(|(k, v)| expr_always_diverges(k) || expr_always_diverges(v))
        }
        ExprKind::StructLit(_, _, fields) => fields.iter().any(|(_, v)| expr_always_diverges(v)),
        ExprKind::Interp(parts) => parts.iter().any(|p| match p {
            InterpPart::Expr(sub) => expr_always_diverges(sub),
            InterpPart::Text(_) => false,
        }),
        _ => false,
    }
}

fn extract_field_chain(expr: &Expr) -> Option<(&str, Vec<&str>)> {
    match &expr.kind {
        ExprKind::Var(name) => Some((name.as_str(), Vec::new())),
        ExprKind::Field(inner, field) => {
            let (root, mut chain) = extract_field_chain(inner)?;
            chain.push(field.as_str());
            Some((root, chain))
        }
        _ => None,
    }
}

fn lookup_field_type(
    ty: &Type,
    fields: &[&str],
    structs: &HashMap<String, Arc<StructDef>>,
) -> Option<Type> {
    if fields.is_empty() {
        return Some(ty.clone());
    }
    match ty {
        Type::Tuple(elems) => {
            let idx = fields[0].parse::<usize>().ok()?;
            if idx < elems.len() {
                lookup_field_type(&elems[idx], &fields[1..], structs)
            } else {
                None
            }
        }
        Type::Struct(sname) => {
            let sd = structs.get(sname.as_str())?;
            let fd = sd.fields.iter().find(|f| f.name == fields[0])?;
            lookup_field_type(&fd.ty, &fields[1..], structs)
        }
        _ => None,
    }
}

fn update_field_chain_expr_types(
    expr: &Expr,
    root_ty: &Type,
    chain: &[&str],
    info: &mut CheckInfo,
) {
    if let Some(ty) = lookup_field_type(root_ty, chain, &info.mono.concrete_structs) {
        info.set(expr.id, ty);
    }
    if let ExprKind::Field(inner, _) = &expr.kind {
        if !chain.is_empty() {
            update_field_chain_expr_types(inner, root_ty, &chain[..chain.len() - 1], info);
        }
    }
}

fn refine_tuple_field_type(ty: &Type, fields: &[&str], leaf: &Type) -> Option<Type> {
    if fields.is_empty() {
        let merged = merge_type(ty, leaf);
        return if merged != *ty { Some(merged) } else { None };
    }
    if let Type::Tuple(elems) = ty {
        let idx = fields[0].parse::<usize>().ok()?;
        if idx < elems.len() {
            let updated = refine_tuple_field_type(&elems[idx], &fields[1..], leaf)?;
            let mut next = elems.clone();
            next[idx] = updated;
            return Some(Type::Tuple(next));
        }
    }
    None
}

struct BranchDelta {
    touched: Vec<String>,
    by_id: HashMap<usize, (Type, bool, usize)>,
}

fn capture_branch_delta(env: &VarEnv, tx: &VarEnvTx, max_depth: usize) -> BranchDelta {
    let touched = env.touched_keys_since(tx);
    capture_branch_delta_from_touched(env, touched, max_depth)
}

fn capture_branch_delta_from_touched(
    env: &VarEnv,
    touched: Vec<String>,
    max_depth: usize,
) -> BranchDelta {
    if touched.is_empty() {
        return BranchDelta {
            touched,
            by_id: HashMap::new(),
        };
    }
    let mut by_id: HashMap<usize, (Type, bool, usize)> = HashMap::with_capacity(touched.len());
    for k in &touched {
        if let Some(st) = env.get(k) {
            let depth = if max_depth > 0 { st.assigned_linear_depth.min(max_depth) } else { 0 };
            by_id
                .entry(st.binding_id)
                .and_modify(|e| {
                    e.0 = merge_type(&e.0, &st.ty);
                    e.1 = e.1 || st.linear;
                    e.2 = e.2.max(depth);
                })
                .or_insert((st.ty.clone(), st.linear, depth));
        }
    }
    BranchDelta { touched, by_id }
}

fn apply_branch_delta(env: &mut VarEnv, delta: &BranchDelta, info: &mut CheckInfo) {
    if delta.by_id.is_empty() {
        return;
    }
    for k in &delta.touched {
        if let Some(st) = env.get(k) {
            if let Some((sty, slinear, sdepth)) = delta.by_id.get(&st.binding_id) {
                let merged = merge_type(&st.ty, sty);
                let needs_ty = merged != st.ty;
                let needs_linear = *slinear && !st.linear;
                let needs_depth = *sdepth > st.assigned_linear_depth;
                if needs_ty || needs_linear || needs_depth {
                    if let Some(dst) = env.get_mut(k) {
                        if needs_ty {
                            dst.ty = merged;
                            if let Some(origin) = dst.inferred_collection {
                                set_refined_origin(origin, &dst.ty, info);
                            }
                        }
                        if needs_linear {
                            dst.linear = true;
                        }
                        if needs_depth {
                            dst.assigned_linear_depth = *sdepth;
                        }
                    }
                }
            }
        }
    }
}

struct AssignedDepthDelta {
    touched: Vec<String>,
    by_id: HashMap<usize, usize>,
}

fn capture_assigned_linear_depths(
    env: &VarEnv,
    touched: &[String],
    max_depth: usize,
) -> AssignedDepthDelta {
    if max_depth == 0 || touched.is_empty() {
        return AssignedDepthDelta {
            touched: Vec::new(),
            by_id: HashMap::new(),
        };
    }
    let mut by_id: HashMap<usize, usize> = HashMap::new();
    for k in touched {
        if let Some(st) = env.get(k) {
            if st.assigned_linear_depth > 0 {
                let clamped = st.assigned_linear_depth.min(max_depth);
                let e = by_id.entry(st.binding_id).or_insert(0);
                *e = (*e).max(clamped);
            }
        }
    }
    if by_id.is_empty() {
        return AssignedDepthDelta {
            touched: Vec::new(),
            by_id,
        };
    }
    AssignedDepthDelta {
        touched: touched.to_vec(),
        by_id,
    }
}

fn apply_assigned_linear_depths(env: &mut VarEnv, delta: &AssignedDepthDelta) {
    if delta.by_id.is_empty() {
        return;
    }
    for k in &delta.touched {
        if let Some(st) = env.get(k) {
            if let Some(&d) = delta.by_id.get(&st.binding_id) {
                if d > st.assigned_linear_depth {
                    if let Some(dst) = env.get_mut(k) {
                        dst.assigned_linear_depth = dst.assigned_linear_depth.max(d);
                    }
                }
            }
        }
    }
}

fn merge_two_branch_moves(
    env: &mut VarEnv,
    t_map: &HashMap<usize, (String, bool)>,
    e_map: &HashMap<usize, (String, bool)>,
    t_div: bool,
    e_div: bool,
    line: usize,
    ctx: &CheckCtx,
    diags: &mut Vec<Diagnostic>,
) {
    if t_map.is_empty() && e_map.is_empty() {
        return;
    }
    let mut affected: Vec<(usize, String)> = Vec::with_capacity(t_map.len() + e_map.len());
    for (&id, (k, _)) in t_map {
        if !k.starts_with('\0') {
            affected.push((id, k.clone()));
        }
    }
    for (&id, (k, _)) in e_map {
        if !k.starts_with('\0') && !t_map.contains_key(&id) {
            affected.push((id, k.clone()));
        }
    }
    affected.sort_unstable_by_key(|(id, _)| *id);
    for (orig_id, k) in affected {
        let Some((orig_moved, is_lin)) = env
            .get(&k)
            .filter(|st| st.binding_id == orig_id)
            .map(|st| (st.moved, st.linear))
        else {
            continue;
        };
        let tm = t_map.get(&orig_id).map(|(_, m)| *m).unwrap_or(orig_moved);
        let em = e_map.get(&orig_id).map(|(_, m)| *m).unwrap_or(orig_moved);
        if !t_div && !e_div && tm != em && is_lin {
            err(diags, "linear_branch_mismatch", line, ctx.func, format!("linear value `{k}` consumed in only one branch of `if`"));
        }
        let merged = if t_div { em } else if e_div { tm } else { tm || em };
        if merged != orig_moved {
            if let Some(st) = env.get_mut(&k) {
                if orig_moved && !merged {
                    st.live_loop_depth = ctx.loop_depth;
                }
                st.moved = merged;
            }
        }
        if let Some(parent) = ctx.moved_outer {
            parent.borrow_mut().insert(orig_id, (k, merged));
        }
    }
}

fn merge_multi_branch_moves(
    env: &mut VarEnv,
    non_ret_moves: &[HashMap<usize, (String, bool)>],
    line: usize,
    ctx: &CheckCtx,
    msg_suffix: &str,
    diags: &mut Vec<Diagnostic>,
) {
    if non_ret_moves.is_empty() || non_ret_moves.iter().all(|m| m.is_empty()) {
        return;
    }
    let mut seen: HashSet<usize> = HashSet::new();
    let mut affected: Vec<(usize, String)> = Vec::new();
    for m in non_ret_moves {
        for (&id, (k, _)) in m {
            if !k.starts_with('\0') && seen.insert(id) {
                affected.push((id, k.clone()));
            }
        }
    }
    affected.sort_unstable_by_key(|(id, _)| *id);
    for (orig_id, k) in affected {
        let Some((orig_moved, is_lin)) = env
            .get(&k)
            .filter(|st| st.binding_id == orig_id)
            .map(|st| (st.moved, st.linear))
        else {
            continue;
        };
        let mut any_m = false;
        let mut all_m = true;
        for m in non_ret_moves {
            let v = m.get(&orig_id).map(|(_, mv)| *mv).unwrap_or(orig_moved);
            any_m = any_m || v;
            all_m = all_m && v;
        }
        if any_m != all_m && is_lin {
            err(
                diags,
                "linear_branch_mismatch",
                line,
                ctx.func,
                format!("linear value `{k}` consumed in {msg_suffix}"),
            );
        }
        if any_m != orig_moved {
            if let Some(st) = env.get_mut(&k) {
                if orig_moved && !any_m {
                    st.live_loop_depth = ctx.loop_depth;
                }
                st.moved = any_m;
            }
        }
        if let Some(parent) = ctx.moved_outer {
            parent.borrow_mut().insert(orig_id, (k, any_m));
        }
    }
}

fn merge_conditional_moves(
    env: &mut VarEnv,
    r_map: &HashMap<usize, (String, bool)>,
    line: usize,
    ctx: &CheckCtx,
    msg_suffix: &str,
    diags: &mut Vec<Diagnostic>,
) {
    if r_map.is_empty() {
        return;
    }
    let mut affected: Vec<(usize, String, bool)> = r_map
        .iter()
        .filter(|(_, (k, _))| !k.starts_with('\0'))
        .map(|(&id, (k, m))| (id, k.clone(), *m))
        .collect();
    affected.sort_unstable_by_key(|(id, _, _)| *id);
    for (orig_id, k, rm) in affected {
        let Some((orig_moved, is_lin)) = env
            .get(&k)
            .filter(|st| st.binding_id == orig_id)
            .map(|st| (st.moved, st.linear))
        else {
            continue;
        };
        if rm != orig_moved && is_lin {
            err(
                diags,
                "linear_branch_mismatch",
                line,
                ctx.func,
                format!("linear value `{k}` {msg_suffix}"),
            );
        }
        let merged = orig_moved || rm;
        if merged != orig_moved {
            if let Some(st) = env.get_mut(&k) {
                st.moved = merged;
            }
        }
        if let Some(parent) = ctx.moved_outer {
            parent.borrow_mut().insert(orig_id, (k, merged));
        }
    }
}

fn apply_single_block_moves(
    env: &mut VarEnv,
    imap: &HashMap<usize, (String, bool)>,
    ctx: &CheckCtx,
) {
    if imap.is_empty() {
        return;
    }
    let mut affected: Vec<(usize, String, bool)> = imap
        .iter()
        .filter(|(_, (k, _))| !k.starts_with('\0'))
        .map(|(&id, (k, m))| (id, k.clone(), *m))
        .collect();
    affected.sort_unstable_by_key(|(id, _, _)| *id);
    for (orig_id, k, m) in affected {
        let Some(orig_moved) = env
            .get(&k)
            .filter(|st| st.binding_id == orig_id)
            .map(|st| st.moved)
        else {
            continue;
        };
        if m != orig_moved {
            if let Some(outer_st) = env.get_mut(&k) {
                if orig_moved && !m {
                    outer_st.live_loop_depth = ctx.loop_depth;
                }
                outer_st.moved = m;
            }
        }
        if let Some(parent) = ctx.moved_outer {
            parent.borrow_mut().insert(orig_id, (k, m));
        }
    }
}

fn apply_true_moves(
    env: &mut VarEnv,
    mmap: &HashMap<usize, (String, bool)>,
    ctx: &CheckCtx,
) {
    if mmap.is_empty() {
        return;
    }
    let mut affected: Vec<(usize, String)> = mmap
        .iter()
        .filter(|(_, (k, m))| *m && !k.starts_with('\0'))
        .map(|(&id, (k, _))| (id, k.clone()))
        .collect();
    affected.sort_unstable_by_key(|(id, _)| *id);
    for (orig_id, k) in affected {
        let Some(orig_moved) = env
            .get(&k)
            .filter(|st| st.binding_id == orig_id)
            .map(|st| st.moved)
        else {
            continue;
        };
        if !orig_moved {
            if let Some(st) = env.get_mut(&k) {
                st.moved = true;
            }
        }
        if let Some(parent) = ctx.moved_outer {
            parent.borrow_mut().insert(orig_id, (k, true));
        }
    }
}

fn propagate_loop_breaks(
    loop_breaks: &std::cell::RefCell<HashMap<usize, (String, Type, bool)>>,
    env: &mut VarEnv,
    ctx: &CheckCtx,
    info: &mut CheckInfo,
) {
    let breaks = loop_breaks.borrow();
    if breaks.is_empty() {
        return;
    }
    let mut affected: Vec<(usize, String, Type, bool)> = breaks
        .iter()
        .map(|(&id, (k, ty, w))| (id, k.clone(), ty.clone(), *w))
        .collect();
    affected.sort_unstable_by_key(|(id, _, _, _)| *id);
    for (orig_id, k, bty, written_here) in affected {
        let Some((needs_ty, merged, needs_linear, needs_depth)) = env
            .get(&k)
            .filter(|st| st.binding_id == orig_id)
            .map(|st| {
                let merged = merge_type(&st.ty, &bty);
                let needs_ty = merged != st.ty;
                let needs_linear = !st.linear;
                let needs_depth = written_here && ctx.loop_depth > st.assigned_linear_depth;
                (needs_ty, merged, needs_linear, needs_depth)
            })
        else {
            continue;
        };
        if needs_ty || needs_linear || needs_depth {
            if let Some(st) = env.get_mut(&k) {
                if needs_ty {
                    st.ty = merged;
                    if let Some(origin) = st.inferred_collection {
                        set_refined_origin(origin, &st.ty, info);
                    }
                }
                if needs_linear {
                    st.linear = true;
                }
                if needs_depth {
                    st.assigned_linear_depth = st.assigned_linear_depth.max(ctx.loop_depth);
                }
            }
        }
    }
}

fn block_always_exits_loop(stmts: &[Stmt]) -> bool {
    for stmt in stmts {
        match &stmt.kind {
            StmtKind::Return(_) | StmtKind::Break => return true,
            StmtKind::If(_, tb, eb) if !eb.is_empty() => {
                if block_always_exits_loop(tb) && block_always_exits_loop(eb) {
                    return true;
                }
            }
            StmtKind::Match(_, arms) if !arms.is_empty() => {
                if arms.iter().all(|a| block_always_exits_loop(&a.body)) {
                    return true;
                }
            }
            StmtKind::Arena(b) | StmtKind::Scope(b) | StmtKind::Handle(_, _, b) | StmtKind::Block(b) | StmtKind::Lock { body: b, .. } => {
                if block_always_exits_loop(b) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn check_loop_refined_linear_overwrite_touched(
    loop_depth: usize,
    body_env: &VarEnv,
    touched: &[String],
    line: usize,
    ctx: &CheckCtx,
    diags: &mut Vec<Diagnostic>,
    info: &CheckInfo,
) {
    for name in touched {
        if let Some(inner) = body_env.get(name) {
            if inner.linear && !inner.moved && inner.assigned_linear_depth >= loop_depth {
                let display = display_var_name(name);
                linear_error(
                    diags,
                    line,
                    ctx.func,
                    ctx.current_module,
                    &inner.ty,
                    info,
                    format!("cannot overwrite unconsumed linear value `{display}` ({}) in loop", inner.ty.display()),
                );
            }
        }
    }
}

fn update_var_type(st: &mut VarState, new_ty: &Type, info: &mut CheckInfo) {
    let merged = merge_type(&st.ty, new_ty);
    if merged != st.ty {
        st.ty = merged;
        st.linear = is_linear(&st.ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props);
        if let Some(origin) = st.inferred_collection {
            set_refined_origin(origin, &st.ty, info);
        }
        info.refine_binding_type(st.binding_id, &st.ty);
    }
}

fn demangle_probe_type(ty: &Type, mono: &MonoState) -> Type {
    match ty {
        Type::Struct(name) => {
            if let Some((base, args)) = mono.reverse_struct.get(name) {
                let dargs = args.iter().map(|a| demangle_probe_type(a, mono)).collect();
                Type::Generic(base.clone(), dargs)
            } else {
                ty.clone()
            }
        }
        Type::List(a) => Type::List(Box::new(demangle_probe_type(a, mono))),
        Type::Set(a) => Type::Set(Box::new(demangle_probe_type(a, mono))),
        Type::Option(a) => Type::Option(Box::new(demangle_probe_type(a, mono))),
        Type::Pool(a) => Type::Pool(Box::new(demangle_probe_type(a, mono))),
        Type::Id(a) => Type::Id(Box::new(demangle_probe_type(a, mono))),
        Type::Table(a) => Type::Table(Box::new(demangle_probe_type(a, mono))),
        Type::Idx(a) => Type::Idx(Box::new(demangle_probe_type(a, mono))),
        Type::Chan(a) => Type::Chan(Box::new(demangle_probe_type(a, mono))),
        Type::Mutex(a) => Type::Mutex(Box::new(demangle_probe_type(a, mono))),
        Type::Map(k, v) => Type::Map(
            Box::new(demangle_probe_type(k, mono)),
            Box::new(demangle_probe_type(v, mono)),
        ),
        Type::Result(o, e) => Type::Result(
            Box::new(demangle_probe_type(o, mono)),
            Box::new(demangle_probe_type(e, mono)),
        ),
        Type::Tuple(es) => Type::Tuple(es.iter().map(|e| demangle_probe_type(e, mono)).collect()),
        Type::Generic(n, args) => {
            Type::Generic(n.clone(), args.iter().map(|a| demangle_probe_type(a, mono)).collect())
        }
        _ => ty.clone(),
    }
}

fn resolve_concrete_generics(
    ty: &Type,
    line: usize,
    func: &str,
    diags: &mut Vec<Diagnostic>,
    info: &mut CheckInfo,
) -> Type {
    match ty {
        Type::Generic(name, args) => {
            let resolved_args: Vec<Type> = args
                .iter()
                .map(|a| resolve_concrete_generics(a, line, func, diags, info))
                .collect();
            if resolved_args.iter().any(type_has_unknown) {
                Type::Generic(name.clone(), resolved_args)
            } else {
                info.resolve_ty(&Type::Generic(name.clone(), resolved_args), line, func, diags)
            }
        }
        Type::List(a) => Type::List(Box::new(resolve_concrete_generics(a, line, func, diags, info))),
        Type::Set(a) => Type::Set(Box::new(resolve_concrete_generics(a, line, func, diags, info))),
        Type::Option(a) => Type::Option(Box::new(resolve_concrete_generics(a, line, func, diags, info))),
        Type::Pool(a) => Type::Pool(Box::new(resolve_concrete_generics(a, line, func, diags, info))),
        Type::Id(a) => Type::Id(Box::new(resolve_concrete_generics(a, line, func, diags, info))),
        Type::Table(a) => Type::Table(Box::new(resolve_concrete_generics(a, line, func, diags, info))),
        Type::Idx(a) => Type::Idx(Box::new(resolve_concrete_generics(a, line, func, diags, info))),
        Type::Chan(a) => Type::Chan(Box::new(resolve_concrete_generics(a, line, func, diags, info))),
        Type::Mutex(a) => Type::Mutex(Box::new(resolve_concrete_generics(a, line, func, diags, info))),
        Type::Map(k, v) => Type::Map(
            Box::new(resolve_concrete_generics(k, line, func, diags, info)),
            Box::new(resolve_concrete_generics(v, line, func, diags, info)),
        ),
        Type::Result(o, e) => Type::Result(
            Box::new(resolve_concrete_generics(o, line, func, diags, info)),
            Box::new(resolve_concrete_generics(e, line, func, diags, info)),
        ),
        Type::Tuple(es) => Type::Tuple(
            es.iter()
                .map(|e| resolve_concrete_generics(e, line, func, diags, info))
                .collect(),
        ),
        _ => ty.clone(),
    }
}

fn substitute_partial_type(ty: &Type, bindings: &HashMap<String, Type>, tparams: &[String]) -> Type {
    match ty {
        Type::Struct(n) if tparams.iter().any(|p| p == n) => {
            bindings.get(n).cloned().unwrap_or(Type::Unknown)
        }
        Type::List(a) => Type::List(Box::new(substitute_partial_type(a, bindings, tparams))),
        Type::Set(a) => Type::Set(Box::new(substitute_partial_type(a, bindings, tparams))),
        Type::Option(a) => Type::Option(Box::new(substitute_partial_type(a, bindings, tparams))),
        Type::Pool(a) => Type::Pool(Box::new(substitute_partial_type(a, bindings, tparams))),
        Type::Id(a) => Type::Id(Box::new(substitute_partial_type(a, bindings, tparams))),
        Type::Table(a) => Type::Table(Box::new(substitute_partial_type(a, bindings, tparams))),
        Type::Idx(a) => Type::Idx(Box::new(substitute_partial_type(a, bindings, tparams))),
        Type::Chan(a) => Type::Chan(Box::new(substitute_partial_type(a, bindings, tparams))),
        Type::Mutex(a) => Type::Mutex(Box::new(substitute_partial_type(a, bindings, tparams))),
        Type::Map(k, v) => Type::Map(
            Box::new(substitute_partial_type(k, bindings, tparams)),
            Box::new(substitute_partial_type(v, bindings, tparams)),
        ),
        Type::Result(o, e) => Type::Result(
            Box::new(substitute_partial_type(o, bindings, tparams)),
            Box::new(substitute_partial_type(e, bindings, tparams)),
        ),
        Type::Tuple(es) => Type::Tuple(
            es.iter()
                .map(|e| substitute_partial_type(e, bindings, tparams))
                .collect(),
        ),
        Type::Generic(n, args) => Type::Generic(
            n.clone(),
            args.iter()
                .map(|a| substitute_partial_type(a, bindings, tparams))
                .collect(),
        ),
        _ => ty.clone(),
    }
}

fn probe_expr_type(
    expr: &Expr,
    hint: Option<&Type>,
    env: &mut VarEnv,
    ctx: &CheckCtx,
    info: &mut CheckInfo,
) -> Type {
    match &expr.kind {
        ExprKind::Bool(_) => return Type::Bool,
        ExprKind::Str(_) | ExprKind::RawStr(_, _) => return Type::Str,
        ExprKind::Var(name) => {
            if let Some(st) = env.get(name) {
                let mut ty = if let Some(origin) = st.inferred_collection {
                    merge_type(info.info.expr_type(origin), &st.ty)
                } else {
                    st.ty.clone()
                };
                if let Some(prev) = info.refined_types.get(&st.binding_id) {
                    ty = merge_type(&ty, prev);
                }
                if st.inferred_collection.is_none() || !type_has_unknown(&ty) {
                    return demangle_probe_type(&ty, &info.mono);
                }
            }
        }
        _ => {}
    }
    let tx = info.begin_probe();
    let env_tx = env.begin_tx();
    let mut probe_diags = Vec::new();
    let probe_ctx = CheckCtx { moved_outer: None, loop_breaks: None, ..*ctx };
    let resolved_hint = hint.map(|h| resolve_concrete_generics(h, expr.line, ctx.func, &mut probe_diags, info));
    let ty = check_expr(expr, resolved_hint.as_ref(), env, &probe_ctx, &mut probe_diags, info).0;
    let out = demangle_probe_type(&ty, &info.mono);
    env.rollback_tx(env_tx);
    info.rollback_probe(tx);
    out
}

fn refine_var_type(expr: &Expr, expected: &Type, env: &mut VarEnv, info: &mut CheckInfo) {
    if let ExprKind::Var(name) = &expr.kind {
        if let Some(st) = env.get(name) {
            if type_has_unknown(&st.ty) && st.ty.matches(expected) {
                if let Some(st_mut) = env.get_mut(name) {
                    update_var_type(st_mut, expected, info);
                }
            }
        }
    }
}

fn check_callback(
    cb: &Expr,
    arg_ty: &Type,
    require_pure: bool,
    env: &mut VarEnv,
    ctx: &CheckCtx,
    diags: &mut Vec<Diagnostic>,
    info: &mut CheckInfo,
) -> (Type, usize) {
    match &cb.kind {
        ExprKind::Lambda(params, body) => {
            if params.len() != 1 {
                err(diags, "arity_mismatch", cb.line, ctx.func, format!("callback lambda expects 1 parameter, got {}", params.len()));
                return (Type::Unknown, 0);
            }
            let lam_ctx = if require_pure {
                CheckCtx { needs: &[], in_parallel_callback: true, ret_ty: &Type::Void, loop_depth: ctx.loop_depth + 1, break_depth: 0, ..*ctx }
            } else {
                CheckCtx { ret_ty: &Type::Void, loop_depth: ctx.loop_depth + 1, break_depth: 0, ..*ctx }
            };
            let lam_param_linear = !ctx.in_spec
                && is_linear(arg_ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props);
            if lam_param_linear {
                err(
                    diags,
                    "linear_in_collection",
                    cb.line,
                    ctx.func,
                    format!(
                        "cannot pass linear type {} to a callback lambda",
                        arg_ty.display()
                    ),
                );
            }
            let lam_block_id = info.alloc_block_id();
            let lam_moved = std::cell::RefCell::new(HashMap::new());
            let lam_ctx = CheckCtx {
                block_id: lam_block_id,
                moved_outer: Some(&lam_moved),
                loop_breaks: None,
                ..lam_ctx
            };
            let env_tx = env.begin_tx();
            insert_var(
                env,
                params[0].clone(),
                VarState {
                    inferred_collection: None,
                    ty: arg_ty.clone(),
                    owned: false,
                    mutable: false,
                    moved: false,
                    linear: false,
                    region: 0,
                    scope_depth: ctx.arena_depth,
                    created_block_id: lam_block_id,
                    live_loop_depth: lam_ctx.loop_depth,
                    deferred_moved: false,
                    scoped: false,
                    readonly: false,
                    assigned_linear_depth: 0,
                    binding_id: info.alloc_binding_id(),
                },
            );
            let (rt, rr) = check_expr(body, None, env, &lam_ctx, diags, info);
            let touched = env.touched_keys_since(&env_tx);
            for k in &touched {
                if let Some(st) = env.get(k) {
                    if st.linear && !st.moved && (st.created_block_id == lam_block_id || st.live_loop_depth >= lam_ctx.loop_depth) {
                        let display = display_var_name(k);
                        linear_error(
                            diags,
                            cb.line,
                            ctx.func,
                            ctx.current_module,
                            &st.ty,
                            info,
                            format!(
                                "linear value `{display}` ({}) created in callback was never consumed",
                                st.ty.display()
                            ),
                        );
                    }
                    if st.linear && !st.moved && st.assigned_linear_depth >= lam_ctx.loop_depth {
                        let display = display_var_name(k);
                        linear_error(
                            diags,
                            cb.line,
                            ctx.func,
                            ctx.current_module,
                            &st.ty,
                            info,
                            format!("cannot overwrite unconsumed linear value `{display}` ({}) in loop", st.ty.display()),
                        );
                    }
                }
            }
            let max_depth = ctx.loop_depth;
            let mut touched_by_id: HashMap<usize, (Type, bool, usize)> = HashMap::new();
            for k in &touched {
                if let Some(st) = env.get(k) {
                    let depth = if max_depth > 0 { st.assigned_linear_depth.min(max_depth) } else { 0 };
                    touched_by_id
                        .entry(st.binding_id)
                        .and_modify(|e| {
                            e.0 = merge_type(&e.0, &st.ty);
                            e.1 = e.1 || st.linear;
                            e.2 = e.2.max(depth);
                        })
                        .or_insert((st.ty.clone(), st.linear, depth));
                }
            }
            env.rollback_tx(env_tx);
            for k in &touched {
                if let Some(st) = env.get(k) {
                    if let Some((sty, slinear, sdepth)) = touched_by_id.get(&st.binding_id) {
                        let merged = merge_type(&st.ty, sty);
                        let needs_ty = merged != st.ty;
                        let needs_linear = *slinear && !st.linear;
                        let needs_depth = *sdepth > st.assigned_linear_depth;
                        if needs_ty || needs_linear || needs_depth {
                            if let Some(dst) = env.get_mut(k) {
                                if needs_ty {
                                    dst.ty = merged;
                                    if let Some(origin) = dst.inferred_collection {
                                        set_refined_origin(origin, &dst.ty, info);
                                    }
                                }
                                if needs_linear {
                                    dst.linear = true;
                                }
                                if needs_depth {
                                    dst.assigned_linear_depth = *sdepth;
                                }
                            }
                        }
                    }
                }
            }
            info.set(cb.id, rt.clone());
            let lmap = lam_moved.borrow();
            if !lmap.is_empty() {
                let mut affected: Vec<(usize, String)> = lmap
                    .iter()
                    .filter(|(_, (k, m))| *m && k != &params[0] && !k.starts_with('\0'))
                    .map(|(&id, (k, _))| (id, k.clone()))
                    .collect();
                affected.sort_unstable_by_key(|(id, _)| *id);
                for (bid, k) in affected {
                    let Some(outer) = env.get(&k) else { continue };
                    if outer.binding_id != bid || outer.moved {
                        continue;
                    }
                    if outer.linear {
                        err(
                            diags,
                            "linear_moved_in_callback",
                            cb.line,
                            ctx.func,
                            format!(
                                "cannot move linear value `{k}` ({}) into a callback that may run many times or zero times",
                                outer.ty.display()
                            ),
                        );
                    }
                    if let Some(outer_mut) = env.get_mut(&k) {
                        outer_mut.moved = true;
                    }
                    if let Some(parent) = ctx.moved_outer {
                        parent.borrow_mut().insert(bid, (k, true));
                    }
                }
            }
            (rt, rr)
        }
        ExprKind::Var(fname) => {
            let resolved = info.resolve_func_name(fname, ctx);
            if let Some(callee) = resolved.as_deref().and_then(|r| info.mono.concrete_funcs.get_arc(r)) {
                check_visibility(fname, &callee, cb.line, ctx, diags);
                info.insert_call_target(cb.id, callee.name.clone());
                if ctx.in_spec {
                    if !callee.needs.is_empty() || callee.params.iter().any(|p| p.is_mut) || callee.extern_c.is_some() {
                        err(
                            diags,
                            "impure_contract",
                            cb.line,
                            ctx.func,
                            format!("cannot pass impure callback `{fname}` inside a contract or invariant"),
                        );
                    }
                } else if require_pure && callee.needs.iter().any(|cap| info.systems.effects.contains_key(cap)) {
                    err(diags, "handler_escape", cb.line, ctx.func, format!("parallel worker `{fname}` must install its own effect handlers"));
                } else if require_pure && !callee.needs.is_empty() {
                    err(diags, "parallel_requires_pure", cb.line, ctx.func, format!("parallel worker `{fname}` must be pure (has `needs {{ {} }}`)", callee.needs.join(", ")));
                } else if !require_pure {
                    for cap in &callee.needs {
                        if !has_cap(ctx.needs, cap, info) {
                            err(diags, "missing_capability", cb.line, ctx.func, format!("callback `{fname}` requires `needs {{ {cap} }}`"));
                        }
                    }
                }
                if callee.params.len() != 1 {
                    err(diags, "arity_mismatch", cb.line, ctx.func, format!("callback `{fname}` must take 1 parameter, takes {}", callee.params.len()));
                } else if !arg_ty.matches(&callee.params[0].ty) {
                    err(diags, "type_mismatch", cb.line, ctx.func, format!("callback `{fname}` expects {}, got {}", callee.params[0].ty.display(), arg_ty.display()));
                }
                if callee.needs.iter().any(|need| info.systems.effects.contains_key(need)) {
                    info.insert_system_callback(cb.id, arg_ty.clone());
                }
                info.set(cb.id, callee.ret.clone());
                (callee.ret.clone(), 0)
            } else if info.priv_func_names.contains(fname) {
                err(diags, "private_function", cb.line, ctx.func, format!("cannot call private function `{fname}` outside its defining module"));
                (Type::Unknown, 0)
            } else {
                err(diags, "unbound_name", cb.line, ctx.func, format!("unknown callback function `{fname}`"));
                (Type::Error, 0)
            }
        }
        _ => {
            err(diags, "type_mismatch", cb.line, ctx.func, "callback must be a function name or lambda `|x| ...`");
            (Type::Unknown, 0)
        }
    }
}

fn is_borrowed_place(expr: &Expr, env: &VarEnv) -> bool {
    match &expr.kind {
        ExprKind::Var(name) => env.contains_key(name),
        ExprKind::Field(base, _) => is_borrowed_place(base, env),
        _ => false,
    }
}

fn check_temp_linear_borrow(
    expr: &Expr,
    ty: &Type,
    env: &VarEnv,
    ctx: &CheckCtx,
    diags: &mut Vec<Diagnostic>,
    info: &CheckInfo,
    context: &str,
) {
    if !ctx.in_spec
        && is_linear(ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props)
        && !is_borrowed_place(expr, env)
    {
        linear_error(
            diags,
            expr.line,
            ctx.func,
            ctx.current_module,
            ty,
            info,
            format!(
                "cannot discard temporary linear value of type {} in {context}; bind it to a variable first",
                ty.display()
            ),
        );
    }
}

fn check_opaque_display(ty: &Type, line: usize, ctx: &CheckCtx, diags: &mut Vec<Diagnostic>, info: &CheckInfo) {
    visit_private_linear_structs(ty, (ctx.current_module, ctx.current_file), info, &mut HashSet::new(), &mut |sd| {
        if sd.opaque {
            err(diags, "private_linear_access", line, ctx.func,
                format!("cannot format opaque type `{}` outside its defining module", demangle_module_name(&sd.name)));
        }
    });
}

fn check_opaque_access(sd: &StructDef, line: usize, ctx: &CheckCtx, diags: &mut Vec<Diagnostic>) {
    if sd.opaque && !owns_linear_type(sd, (ctx.current_module, ctx.current_file)) {
        err(
            diags,
            "private_linear_access",
            line,
            ctx.func,
            format!("cannot construct or access fields of opaque type `{}` outside its defining module", demangle_module_name(&sd.name)),
        );
    }
}

fn check_private_linear_consume(
    ty: &Type,
    line: usize,
    ctx: &CheckCtx,
    diags: &mut Vec<Diagnostic>,
    info: &CheckInfo,
) {
    visit_private_linear_structs(ty, (ctx.current_module, ctx.current_file), info, &mut HashSet::new(), &mut |sd| {
        err(
            diags,
            "private_linear_consume",
            line,
            ctx.func,
            format!(
                "cannot call `consume` on linear struct `{}` outside its defining module `{}`",
                sd.name,
                sd.module.as_deref().unwrap_or("<root>")
            ),
        );
    });
}

fn owns_linear_type(sd: &StructDef, (module, file): (Option<&str>, Option<&str>)) -> bool {
    sd.module.as_deref() == module && (!sd.opaque || file == Some("std/http.mg"))
}

fn visit_private_linear_structs(
    ty: &Type,
    owner: (Option<&str>, Option<&str>),
    info: &CheckInfo,
    visited: &mut HashSet<String>,
    visit: &mut impl FnMut(&StructDef),
) {
    match ty {
        Type::Struct(sname) => {
            if !visited.insert(format!("S:{sname}")) {
                return;
            }
            if let Some(sd) = info.mono.concrete_structs.get(sname.as_str()) {
                if sd.linear && !owns_linear_type(sd, owner) {
                    visit(sd);
                }
                for f in &sd.fields {
                    visit_private_linear_structs(&f.ty, owner, info, visited, visit);
                }
            }
        }
        Type::Enum(ename) => {
            if !visited.insert(format!("E:{ename}")) {
                return;
            }
            if let Some(ed) = info.mono.concrete_enums.get(ename.as_str()) {
                for v in &ed.variants {
                    for f in &v.fields {
                        visit_private_linear_structs(f, owner, info, visited, visit);
                    }
                }
            }
        }
        Type::Tuple(es) => {
            for e in es {
                visit_private_linear_structs(e, owner, info, visited, visit);
            }
        }
        Type::Option(inner)
        | Type::List(inner)
        | Type::Set(inner)
        | Type::Table(inner)
        | Type::Chan(inner)
        | Type::Mutex(inner)
        | Type::Pool(inner) => {
            visit_private_linear_structs(inner, owner, info, visited, visit);
        }
        Type::Result(ok, er) | Type::Map(ok, er) => {
            visit_private_linear_structs(ok, owner, info, visited, visit);
            visit_private_linear_structs(er, owner, info, visited, visit);
        }
        _ => {}
    }
}

fn check_call_args_against_params(
    callee_name: &str,
    callee: &FuncDef,
    self_arg: Option<(&Expr, &Type, usize)>,
    args: &[CallArg],
    _call_id: usize,
    line: usize,
    env: &mut VarEnv,
    ctx: &CheckCtx,
    diags: &mut Vec<Diagnostic>,
    info: &mut CheckInfo,
) -> (Type, usize) {
    check_visibility(callee_name, callee, line, ctx, diags);
    if ctx.in_spec {
        if !callee.needs.is_empty() {
            err(
                diags,
                "impure_contract",
                line,
                ctx.func,
                format!(
                    "cannot call effectful function `{callee_name}` (needs {{ {} }}) inside a contract or invariant",
                    callee.needs.join(", ")
                ),
            );
        }
        if callee.params.iter().any(|p| p.is_mut) {
            err(
                diags,
                "impure_contract",
                line,
                ctx.func,
                format!("cannot call function `{callee_name}` with `mut` parameter inside a contract or invariant"),
            );
        }
        if callee.params.iter().any(|p| p.is_move) {
            err(
                diags,
                "impure_contract",
                line,
                ctx.func,
                format!("cannot call function `{callee_name}` with `move` parameter inside a contract or invariant"),
            );
        }
        if callee.extern_c.is_some() {
            err(
                diags,
                "impure_contract",
                line,
                ctx.func,
                format!("cannot call `extern \"C\"` function `{callee_name}` inside a contract or invariant"),
            );
        }
    } else {
        for req_cap in &callee.needs {
            if !has_cap(ctx.needs, req_cap, info) {
                if ctx.in_parallel_callback && info.systems.effects.contains_key(req_cap) {
                    err(diags, "handler_escape", line, ctx.func, format!("install `{req_cap}` inside the callback body"));
                    continue;
                }
                err(diags, "missing_capability", line, ctx.func, format!("calling `{callee_name}` requires `needs {{ {req_cap} }}`"));
            }
        }
    }
    let expected_args = if self_arg.is_some() { callee.params.len().saturating_sub(1) } else { callee.params.len() };
    if args.len() != expected_args {
        err(diags, "arity_mismatch", line, ctx.func, format!("`{callee_name}` expects {expected_args} args, got {}", args.len()));
    }
    let mut max_arg_reg = 0;
    let inflight_mark = info.in_flight_linear.len();
    let mut mut_roots: Vec<(String, usize)> = Vec::new();
    let param_slice = if let Some((self_expr, self_ty, self_reg)) = self_arg {
        max_arg_reg = max_arg_reg.max(self_reg);
        if let Some(p0) = callee.params.first() {
            if !ctx.in_spec && p0.is_mut {
                if readonly_place(self_expr, env) {
                    err(diags, "readonly_mutation", line, ctx.func, format!("cannot pass readonly receiver to mutable method `{callee_name}`"));
                } else if is_viewed_place(self_expr, env, info) {
                    err(diags, "cannot_mutate_viewed", line, ctx.func, format!("cannot call mutating method `{callee_name}` on a value viewed in a `.view(...)` loop"));
                } else if !is_mutable_place(self_expr, env) {
                    err(diags, "cannot_mutate_borrow", line, ctx.func, format!("method `{callee_name}` requires mutable receiver"));
                }
                if let Some(root) = root_var_name(self_expr) {
                    if env.get(root).is_some_and(|st| !st.moved) {
                        mut_roots.push((root.to_string(), line));
                    }
                }
            }
            if !ctx.in_spec && p0.is_move {
                if let ExprKind::Var(v) = &self_expr.kind {
                    move_var_in_env(v, line, true, env, ctx, diags);
                }
                if is_linear(self_ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                    info.in_flight_linear.push(ctx.loop_depth);
                }
            } else {
                check_temp_linear_borrow(self_expr, self_ty, env, ctx, diags, info, "method call");
            }
        }
        &callee.params[1.min(callee.params.len())..]
    } else {
        &callee.params[..]
    };

    for (arg, param) in args.iter().zip(param_slice) {
        let (aty, areg) = check_expr(&arg.expr, Some(&param.ty), env, ctx, diags, info);
        max_arg_reg = max_arg_reg.max(areg);
        if !aty.matches(&param.ty) {
            err(
                diags,
                "type_mismatch",
                arg.expr.line,
                ctx.func,
                format!("arg `{}` to `{callee_name}` expects {}, got {}", param.name, param.ty.display(), aty.display()),
            );
        }
        refine_var_type(&arg.expr, &param.ty, env, info);
        if !ctx.in_spec && param.is_mut {
            if readonly_place(&arg.expr, env) {
                err(diags, "readonly_mutation", arg.expr.line, ctx.func, format!("cannot pass readonly value to mutable parameter `{}` of `{callee_name}`", param.name));
            } else if is_viewed_place(&arg.expr, env, info) {
                err(
                    diags,
                    "cannot_mutate_viewed",
                    arg.expr.line,
                    ctx.func,
                    format!("cannot pass viewed binding to `mut` parameter `{}` of `{callee_name}` inside a `.view(...)` loop", param.name),
                );
            } else if !is_mutable_place(&arg.expr, env) {
                err(
                    diags,
                    "cannot_mutate_borrow",
                    arg.expr.line,
                    ctx.func,
                    format!("`mut` parameter `{}` of `{callee_name}` requires a mutable variable or field", param.name),
                );
            }
            if let Some(root) = root_var_name(&arg.expr) {
                if env.get(root).is_some_and(|st| !st.moved) {
                    mut_roots.push((root.to_string(), arg.expr.line));
                }
            }
        }
        if !ctx.in_spec && param.is_move {
            if is_viewed_place(&arg.expr, env, info) {
                err(
                    diags,
                    "cannot_mutate_viewed",
                    arg.expr.line,
                    ctx.func,
                    format!("cannot move viewed binding into parameter `{}` of `{callee_name}` inside a `.view(...)` loop", param.name),
                );
            }
            if !arg.is_move {
                err(
                    diags,
                    "missing_move",
                    arg.expr.line,
                    ctx.func,
                    format!("parameter `{}` of `{callee_name}` takes ownership: write `move ...` at call site", param.name),
                );
            }
            if let ExprKind::Var(v) = &arg.expr.kind {
                move_var_in_env(v, arg.expr.line, true, env, ctx, diags);
            }
            if is_linear(&aty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                info.in_flight_linear.push(ctx.loop_depth);
            }
        } else {
            check_temp_linear_borrow(&arg.expr, &aty, env, ctx, diags, info, "call argument");
        }
    }
    info.in_flight_linear.truncate(inflight_mark);
    for (root, mline) in mut_roots {
        if env.get(&root).is_some_and(|st| st.moved) {
            err(
                diags,
                "use_after_move",
                mline,
                ctx.func,
                format!("use of moved value `{root}`"),
            );
        }
    }
    let ret_reg = if callee.ret.is_scalar() { 0 } else { max_arg_reg };
    (callee.ret.clone(), ret_reg)
}

fn check_expr(
    expr: &Expr,
    expected: Option<&Type>,
    env: &mut VarEnv,
    ctx: &CheckCtx,
    diags: &mut Vec<Diagnostic>,
    info: &mut CheckInfo,
) -> (Type, usize) {
    let (ty, reg) = check_expr_inner(expr, expected, env, ctx, diags, info);
    info.set(expr.id, ty.clone());
    (ty, reg)
}

fn check_expr_inner(
    expr: &Expr,
    expected: Option<&Type>,
    env: &mut VarEnv,
    ctx: &CheckCtx,
    diags: &mut Vec<Diagnostic>,
    info: &mut CheckInfo,
) -> (Type, usize) {
    match &expr.kind {
        ExprKind::Int(n) => {
            let target = match expected {
                Some(t) if t.is_int() => t.clone(),
                _ => Type::I64,
            };
            check_int_range(*n, &target, expr.line, ctx.func, diags);
            (target, 0)
        }
        ExprKind::Float(_) => {
            let target = match expected {
                Some(Type::F32) => Type::F32,
                _ => Type::F64,
            };
            (target, 0)
        }
        ExprKind::Bool(_) => (Type::Bool, 0),
        ExprKind::Str(_) | ExprKind::RawStr(_, _) => (Type::Str, 0),
        ExprKind::Interp(parts) => {
            for p in parts {
                if let InterpPart::Expr(e) = p {
                    let (t, _) = check_expr(e, None, env, ctx, diags, info);
                    check_temp_linear_borrow(e, &t, env, ctx, diags, info, "string interpolation");
                    check_opaque_display(&t, e.line, ctx, diags, info);
                    if t == Type::Void {
                        err(diags, "type_mismatch", e.line, ctx.func, "cannot interpolate void expression in string");
                    }
                }
            }
            (Type::Str, 0)
        }
        ExprKind::MapLit(entries) => {
            let (exp_k, exp_v) = match expected {
                Some(Type::Map(k, v)) => (
                    if **k == Type::Unknown { None } else { Some(k.as_ref()) },
                    if **v == Type::Unknown { None } else { Some(v.as_ref()) },
                ),
                _ => (None, None),
            };
            let mut key_ty = exp_k.cloned().unwrap_or(Type::Unknown);
            let mut val_ty = exp_v.cloned().unwrap_or(Type::Unknown);
            if key_ty == Type::Unknown || type_has_unknown(&key_ty) || val_ty == Type::Unknown || type_has_unknown(&val_ty) {
                for (k, v) in entries {
                    let need_k = key_ty == Type::Unknown || type_has_unknown(&key_ty);
                    let need_v = val_ty == Type::Unknown || type_has_unknown(&val_ty);
                    if !need_k && !need_v {
                        break;
                    }
                    if need_k && !is_untyped_int_expr(k) && !is_untyped_float_expr(k) {
                        let k_hint = if key_ty == Type::Unknown { None } else { Some(&key_ty) };
                        let kt = probe_expr_type(k, k_hint, env, ctx, info);
                        if key_ty.matches(&kt) {
                            key_ty = merge_type(&key_ty, &kt);
                        }
                    }
                    if need_v && !is_untyped_int_expr(v) && !is_untyped_float_expr(v) {
                        let v_hint = if val_ty == Type::Unknown { None } else { Some(&val_ty) };
                        let vt = probe_expr_type(v, v_hint, env, ctx, info);
                        if val_ty.matches(&vt) {
                            val_ty = merge_type(&val_ty, &vt);
                        }
                    }
                }
                key_ty = resolve_concrete_generics(&key_ty, expr.line, ctx.func, diags, info);
                val_ty = resolve_concrete_generics(&val_ty, expr.line, ctx.func, diags, info);
            }
            let mut max_reg = 0;
            let mut saw_linear_val = false;
            let inflight_mark = info.in_flight_linear.len();
            for (k, v) in entries {
                let k_hint = if key_ty == Type::Unknown { None } else { Some(&key_ty) };
                let v_hint = if val_ty == Type::Unknown { None } else { Some(&val_ty) };
                let (kt, kr) = check_expr(k, k_hint, env, ctx, diags, info);
                let (vt, vr) = check_expr(v, v_hint, env, ctx, diags, info);
                max_reg = max_reg.max(kr).max(vr);
                if !kt.is_map_key() {
                    err(diags, "type_mismatch", k.line, ctx.func, format!("map key must be int, bool, or str, got {}", kt.display()));
                }
                if key_ty == Type::Unknown {
                    key_ty = kt;
                } else if !key_ty.matches(&kt) {
                    err(diags, "type_mismatch", k.line, ctx.func, format!("map key type mismatch: expected {}, got {}", key_ty.display(), kt.display()));
                } else {
                    key_ty = merge_type(&key_ty, &kt);
                }
                if val_ty == Type::Unknown {
                    val_ty = vt.clone();
                } else if !val_ty.matches(&vt) {
                    err(diags, "type_mismatch", v.line, ctx.func, format!("map value type mismatch: expected {}, got {}", val_ty.display(), vt.display()));
                } else {
                    val_ty = merge_type(&val_ty, &vt);
                }
                if !ctx.in_spec && is_linear(&vt, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                    saw_linear_val = true;
                    if let ExprKind::Var(vn) = &v.kind {
                        move_var_in_env(vn, v.line, true, env, ctx, diags);
                    }
                    info.in_flight_linear.push(ctx.loop_depth);
                }
            }
            info.in_flight_linear.truncate(inflight_mark);
            if !ctx.in_spec && (saw_linear_val || is_linear(&val_ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props)) {
                err(
                    diags,
                    "linear_in_collection",
                    expr.line,
                    ctx.func,
                    format!("cannot store linear type {} in map `Map<{}, {}>`", val_ty.display(), key_ty.display(), val_ty.display()),
                );
            }
            (Type::Map(Box::new(key_ty), Box::new(val_ty)), max_reg)
        }
        ExprKind::ListLit(items, repeat) => {
            if repeat.is_some() || matches!(expected, Some(Type::Array(..))) {
                let n = repeat.unwrap_or(items.len());
                let (hint, expected_count) = match expected {
                    Some(Type::Array(t, count)) => (Some(t.as_ref()), Some(*count)),
                    _ => (None, None),
                };
                if expected_count.is_some_and(|count| count != n) && (repeat.is_none() || n > 0) {
                    err(diags, "type_mismatch", expr.line, ctx.func, format!("expected {} array elements, got {n}", expected_count.unwrap()));
                }
                let mut elem = hint.cloned().unwrap_or(Type::Unknown);
                for item in items {
                    let (ty, _) = check_expr(item, hint, env, ctx, diags, info);
                    if !elem.matches(&ty) {
                        err(diags, "type_mismatch", item.line, ctx.func, format!("expected array element {}, got {}", elem.display(), ty.display()));
                    } else if elem == Type::Unknown {
                        elem = ty;
                    }
                }
                let ty = Type::Array(Box::new(elem), n);
                if n != 0 || repeat.is_some() {
                    check_array_types(&ty, &info.mono.concrete_structs, expr.line, ctx.func, diags);
                }
                return (ty, 0);
            }
            let mut elem_ty = match expected {
                Some(Type::List(inner)) if **inner != Type::Unknown => inner.as_ref().clone(),
                _ => Type::Unknown,
            };
            if elem_ty == Type::Unknown || type_has_unknown(&elem_ty) {
                for it in items {
                    if elem_ty != Type::Unknown && !type_has_unknown(&elem_ty) {
                        break;
                    }
                    if !is_untyped_int_expr(it) && !is_untyped_float_expr(it) {
                        let hint = if elem_ty == Type::Unknown { None } else { Some(&elem_ty) };
                        let t = probe_expr_type(it, hint, env, ctx, info);
                        if t != Type::Unknown && elem_ty.matches(&t) {
                            elem_ty = merge_type(&elem_ty, &t);
                        }
                    }
                }
                elem_ty = resolve_concrete_generics(&elem_ty, expr.line, ctx.func, diags, info);
            }
            let mut max_reg = 0;
            let mut saw_linear = false;
            let inflight_mark = info.in_flight_linear.len();
            for item in items {
                let hint = if elem_ty == Type::Unknown { None } else { Some(&elem_ty) };
                let (t, r) = check_expr(item, hint, env, ctx, diags, info);
                max_reg = max_reg.max(r);
                if elem_ty == Type::Unknown {
                    elem_ty = t.clone();
                } else if !elem_ty.matches(&t) {
                    err(diags, "type_mismatch", item.line, ctx.func, format!("list element type mismatch: expected {}, got {}", elem_ty.display(), t.display()));
                } else {
                    elem_ty = merge_type(&elem_ty, &t);
                }
                if !ctx.in_spec && is_linear(&t, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                    saw_linear = true;
                    if let ExprKind::Var(v) = &item.kind {
                        move_var_in_env(v, item.line, true, env, ctx, diags);
                    }
                    info.in_flight_linear.push(ctx.loop_depth);
                }
            }
            info.in_flight_linear.truncate(inflight_mark);
            if !ctx.in_spec && (saw_linear || is_linear(&elem_ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props)) {
                err(
                    diags,
                    "linear_in_collection",
                    expr.line,
                    ctx.func,
                    format!("cannot store linear type {} in list `[{}]`", elem_ty.display(), elem_ty.display()),
                );
            }
            (Type::List(Box::new(elem_ty)), max_reg)
        }
        ExprKind::TupleLit(items) => {
            let exp_elems = match expected {
                Some(Type::Tuple(es)) if es.len() == items.len() => Some(es.as_slice()),
                _ => None,
            };
            let mut tys = Vec::with_capacity(items.len());
            let mut elem_origins = Vec::with_capacity(items.len());
            let mut max_reg = 0;
            let inflight_mark = info.in_flight_linear.len();
            for (i, item) in items.iter().enumerate() {
                let hint = exp_elems.map(|es| &es[i]);
                let (t, r) = check_expr(item, hint, env, ctx, diags, info);
                max_reg = max_reg.max(r);
                elem_origins.push(info.collection_origins.get(&item.id).copied().unwrap_or(item.id));
                if !ctx.in_spec && is_linear(&t, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                    if let ExprKind::Var(v) = &item.kind {
                        move_var_in_env(v, item.line, true, env, ctx, diags);
                    }
                    info.in_flight_linear.push(ctx.loop_depth);
                }
                tys.push(t);
            }
            info.in_flight_linear.truncate(inflight_mark);
            for (idx, co) in elem_origins.iter().enumerate() {
                info.push_parent_tuple_origin(*co, (expr.id, idx));
            }
            info.insert_tuple_elem_origins(expr.id, elem_origins);
            (Type::Tuple(tys), max_reg)
        }
        ExprKind::Lambda(_, _) => {
            if !info.systems.effects.is_empty() {
                let tx = info.begin_probe();
                let env_tx = env.begin_tx();
                let mut probe_diags = Vec::new();
                let probe_ctx = CheckCtx { moved_outer: None, loop_breaks: None, ..*ctx };
                check_callback(expr, &Type::Unknown, true, env, &probe_ctx, &mut probe_diags, info);
                env.rollback_tx(env_tx);
                info.rollback_probe(tx);
                if let Some(diag) = probe_diags.into_iter().find(|d| d.code == "handler_escape") {
                    diags.push(diag);
                    return (Type::Unknown, 0);
                }
            }
            err(diags, "type_mismatch", expr.line, ctx.func, "lambda can only be passed to `map`, `filter`, `any`, or `parallel_map`");
            (Type::Unknown, 0)
        }
        ExprKind::Var(name) => {
            if let Some(st) = env.get(name) {
                if !ctx.in_spec && st.moved {
                    err(diags, "use_after_move", expr.line, ctx.func, format!("use of moved value `{name}`"));
                }
                let reg = st.region;
                if let Some(origin) = st.inferred_collection {
                    info.insert_collection_origin(expr.id, origin);
                    let mut ty = merge_type(info.info.expr_type(origin), &st.ty);
                    if let Some(prev) = info.refined_types.get(&st.binding_id) {
                        ty = merge_type(&ty, prev);
                    }
                    if let Some(hint) = expected {
                        if ty.matches(hint) {
                            ty = merge_type(&ty, hint);
                            if let Some(st_mut) = env.get_mut(name) {
                                update_var_type(st_mut, &ty, info);
                            }
                        }
                    }
                    return (ty, reg);
                }
                let ty = match info.refined_types.get(&st.binding_id) {
                    Some(prev) => merge_type(&st.ty, prev),
                    None => st.ty.clone(),
                };
                return (ty, reg);
            }
            if name == "None" {
                let inner = match expected {
                    Some(Type::Option(t)) => t.as_ref().clone(),
                    _ => Type::Unknown,
                };
                return (Type::Option(Box::new(inner)), 0);
            }
            if let Some((ename, vdef)) = find_unique_variant(&info.mono.concrete_enums, name) {
                let ename = ename.to_string();
                let arity = vdef.fields.len();
                if arity != 0 {
                    err(diags, "arity_mismatch", expr.line, ctx.func, format!("variant `{ename}.{name}` expects {arity} argument(s)"));
                }
                return (Type::Enum(ename), 0);
            }
            err(diags, "unbound_name", expr.line, ctx.func, format!("unknown variable `{name}`"));
            (Type::Error, 0)
        }
        ExprKind::TypeRef(name, _) => {
            err(diags, "type_mismatch", expr.line, ctx.func, format!("unexpected type reference `{name}<...>` outside call or method receiver"));
            (Type::Unknown, 0)
        }
        ExprKind::Field(base, field) => {
            if let ExprKind::Var(ename) = &base.kind {
                if ename == "Option" {
                    if field == "None" {
                        let inner = match expected {
                            Some(Type::Option(t)) => t.as_ref().clone(),
                            _ => Type::Unknown,
                        };
                        return (Type::Option(Box::new(inner)), 0);
                    }
                    if field == "Some" {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "variant `Option.Some` expects 1 argument");
                        return (Type::Option(Box::new(Type::Unknown)), 0);
                    }
                    err(diags, "unknown_variant", expr.line, ctx.func, format!("Option has no variant `{field}`"));
                    return (Type::Option(Box::new(Type::Unknown)), 0);
                }
                if let Some(edef) = info.mono.concrete_enums.get(ename.as_str()).cloned() {
                    if let Some(vdef) = edef.variants.iter().find(|v| v.name == *field) {
                        if !vdef.fields.is_empty() {
                            err(diags, "arity_mismatch", expr.line, ctx.func, format!("variant `{ename}.{field}` expects {} argument(s)", vdef.fields.len()));
                        }
                        return (Type::Enum(ename.clone()), 0);
                    }
                    err(diags, "unknown_variant", expr.line, ctx.func, format!("enum `{ename}` has no variant `{field}`"));
                    return (Type::Enum(ename.clone()), 0);
                }
            }
            let (bty, breg) = check_expr(base, None, env, ctx, diags, info);
            check_temp_linear_borrow(base, &bty, env, ctx, diags, info, "field access");
            if bty == Type::Error {
                return (Type::Error, 0);
            }
            if let Type::Id(_) = &bty {
                if field == "index" || field == "gen" {
                    return (Type::I64, 0);
                }
                err(diags, "unknown_field", expr.line, ctx.func, format!("type {} has no field `{field}`", bty.display()));
                return (Type::I64, 0);
            }
            if let Type::ArenaRef(inner) = &bty {
                if let Type::Struct(sname) = inner.as_ref() {
                    if let Some(sd) = info.mono.concrete_structs.get(sname.as_str()) {
                        check_opaque_access(sd, expr.line, ctx, diags);
                        if let Some(fd) = sd.fields.iter().find(|f| f.name == *field) {
                            if !ctx.in_spec && !ctx.in_place_target && is_linear(&fd.ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                                err(
                                    diags,
                                    "linear_field_move",
                                    expr.line,
                                    ctx.func,
                                    format!("cannot move linear field `{field}` out of struct `{sname}`"),
                                );
                            }
                            let reg = if fd.ty.is_scalar() { 0 } else { breg };
                            return (fd.ty.clone(), reg);
                        }
                        err(diags, "unknown_field", expr.line, ctx.func, format!("struct `{sname}` has no field `{field}`"));
                    }
                }
            } else if let Type::Struct(sname) = &bty {
                if let Some(sd) = info.mono.concrete_structs.get(sname.as_str()) {
                    check_opaque_access(sd, expr.line, ctx, diags);
                    if let Some(fd) = sd.fields.iter().find(|f| f.name == *field) {
                        if !ctx.in_spec && !ctx.in_place_target && is_linear(&fd.ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                            err(
                                diags,
                                "linear_field_move",
                                expr.line,
                                ctx.func,
                                format!("cannot move linear field `{field}` out of struct `{sname}`"),
                            );
                        }
                        let reg = if fd.ty.is_scalar() { 0 } else { breg };
                        return (fd.ty.clone(), reg);
                    }
                    err(diags, "unknown_field", expr.line, ctx.func, format!("struct `{sname}` has no field `{field}`"));
                }
            } else if let Type::Tuple(elems) = &bty {
                if let Ok(idx) = field.parse::<usize>() && idx < elems.len() {
                    let elem = elems[idx].clone();
                    if !ctx.in_spec && !ctx.in_place_target && is_linear(&elem, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                        err(
                            diags,
                            "linear_field_move",
                            expr.line,
                            ctx.func,
                            format!("cannot move linear field `.{field}` out of tuple; destructure with `let (...) = ...`"),
                        );
                    }
                    let reg = if elem.is_scalar() { 0 } else { breg };
                    return (elem, reg);
                }
                err(diags, "unknown_field", expr.line, ctx.func, format!("tuple {} has no field `.{field}`", bty.display()));
            } else {
                err(diags, "type_mismatch", expr.line, ctx.func, format!("cannot access field `{field}` on {}", bty.display()));
            }
            (Type::I64, 0)
        }
        ExprKind::Slice(base, start, end) => {
            let (bty, breg) = check_expr(base, None, env, ctx, diags, info);
            if let Some(s) = start {
                let (st, _) = check_expr(s, Some(&Type::I64), env, ctx, diags, info);
                if !st.matches(&Type::I64) {
                    err(diags, "type_mismatch", s.line, ctx.func, format!("slice start must be i64, got {}", st.display()));
                }
            }
            if let Some(e) = end {
                let (et, _) = check_expr(e, Some(&Type::I64), env, ctx, diags, info);
                if !et.matches(&Type::I64) {
                    err(diags, "type_mismatch", e.line, ctx.func, format!("slice end must be i64, got {}", et.display()));
                }
            }
            match bty {
                Type::Str => (Type::Str, 0),
                Type::List(elem) => {
                    let reg = if elem.is_scalar() { 0 } else { breg };
                    (Type::List(elem), reg)
                }
                Type::Error => (Type::Error, 0),
                other => {
                    if other != Type::Unknown {
                        err(diags, "type_mismatch", expr.line, ctx.func, format!("cannot slice {}", other.display()));
                    }
                    (other, 0)
                }
            }
        }
        ExprKind::Index(base, idx) => {
            if matches!(idx.kind, ExprKind::Int(0)) && matches!(base.kind, ExprKind::MethodCall(..)) {
                info.insert_text_use(base.id, library::Use::First);
            }
            let idx_ctx = CheckCtx { in_place_target: false, ..*ctx };
            let (bty, breg) = check_expr(base, None, env, ctx, diags, info);
            if bty == Type::Error {
                let (ity, _) = check_expr(idx, None, env, &idx_ctx, diags, info);
                if !ity.is_int() && ity != Type::Unknown && ity != Type::Error {
                    err(diags, "type_mismatch", idx.line, ctx.func, format!("index must be integer, got {}", ity.display()));
                }
                return (Type::Error, breg);
            }
            match bty {
                Type::Table(elem) => {
                    let idx_hint = Type::Idx(elem.clone());
                    let (ity, _) = check_expr(idx, Some(&idx_hint), env, &idx_ctx, diags, info);
                    if !idx_hint.matches(&ity) {
                        err(diags, "type_mismatch", idx.line, ctx.func, format!("table index expects {}, got {}", idx_hint.display(), ity.display()));
                    }
                    (*elem, 0)
                }
                Type::List(elem) | Type::Array(elem, _) => {
                    let (ity, _) = check_expr(idx, None, env, &idx_ctx, diags, info);
                    if !ity.is_int() && ity != Type::Unknown {
                        err(diags, "type_mismatch", idx.line, ctx.func, format!("index must be integer, got {}", ity.display()));
                    }
                    let reg = if elem.is_scalar() { 0 } else { breg };
                    (*elem, reg)
                }
                Type::BytesView | Type::StrView => {
                    if ctx.in_place_target {
                        err(diags, "readonly_mutation", expr.line, ctx.func, "cannot write through a view");
                    }
                    let (ity, _) = check_expr(idx, Some(&Type::I64), env, &idx_ctx, diags, info);
                    if !ity.matches(&Type::I64) {
                        err(diags, "type_mismatch", idx.line, ctx.func, "view index must be i64");
                    }
                    (Type::U8, 0)
                }
                Type::Bytes => {
                    let (ity, _) = check_expr(idx, None, env, ctx, diags, info);
                    if !ity.is_int() && ity != Type::Unknown {
                        err(diags, "type_mismatch", idx.line, ctx.func, format!("index must be integer, got {}", ity.display()));
                    }
                    (Type::I64, 0)
                }
                other => {
                    let (ity, _) = check_expr(idx, None, env, ctx, diags, info);
                    if !ity.is_int() && ity != Type::Unknown {
                        err(diags, "type_mismatch", idx.line, ctx.func, format!("index must be integer, got {}", ity.display()));
                    }
                    err(diags, "type_mismatch", expr.line, ctx.func, format!("cannot index into {}", other.display()));
                    (Type::I64, 0)
                }
            }
        }
        ExprKind::MethodCall(base, method, args) => {
            if let ExprKind::Var(effect) | ExprKind::TypeRef(effect, _) = &base.kind
                && !env.contains_key(effect)
                && info.systems.effects.contains_key(effect)
            {
                return systems::check_operation(effect, method, args, expr, env, ctx, diags, info);
            }
            if let ExprKind::Var(sname) = &base.kind
                && !env.contains_key(sname)
                && let Some(kind) = SimdKind::from_name(sname)
            {
                return check_simd_static(expr, kind, method, args, env, ctx, diags, info);
            }
            if let ExprKind::TypeRef(tname, targs) = &base.kind {
                if tname == "Mutex" && method == "new" {
                    check_impure_spec_op("Mutex.new()", expr.line, ctx, diags);
                    if targs.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`Mutex<T>.new(val)` expects 1 type argument");
                        return (Type::Mutex(Box::new(Type::Unknown)), 0);
                    }
                    let elem = info.resolve_ty(&targs[0], expr.line, ctx.func, diags);
                    if !ctx.in_spec && !ctx.in_place_target && is_linear(&elem, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                        err(
                            diags,
                            "linear_in_mutex",
                            expr.line,
                            ctx.func,
                            format!("cannot store linear type {} in `Mutex<{}>`", elem.display(), elem.display()),
                        );
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`Mutex<T>.new(val)` expects 1 argument");
                    } else {
                        let (vty, vreg) = check_expr(&args[0].expr, Some(&elem), env, ctx, diags, info);
                        if vreg > 0 {
                            err(diags, "arena_escape", args[0].expr.line, ctx.func, "cannot store arena-allocated value in `Mutex`");
                        }
                        if !elem.matches(&vty) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`Mutex.new` expects {}, got {}", elem.display(), vty.display()));
                        }
                    }
                    return (Type::Mutex(Box::new(elem)), 0);
                }
                if tname == "Pool" && method == "new" {
                    if targs.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`Pool<T>.new(cap)` expects 1 type argument");
                        return (Type::Pool(Box::new(Type::Unknown)), 0);
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`Pool<T>.new(cap)` expects 1 argument");
                    } else {
                        let (cty, _) = check_expr(&args[0].expr, None, env, ctx, diags, info);
                        if !cty.is_int() && cty != Type::Unknown {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`Pool.new` capacity must be integer, got {}", cty.display()));
                        }
                    }
                    let elem = info.resolve_ty(&targs[0], expr.line, ctx.func, diags);
                    if !ctx.in_spec && !ctx.in_place_target && is_linear(&elem, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                        err(
                            diags,
                            "linear_in_collection",
                            expr.line,
                            ctx.func,
                            format!("cannot store linear type {} in `Pool<{}>`", elem.display(), elem.display()),
                        );
                    }
                    return (Type::Pool(Box::new(elem)), 0);
                }
                if tname == "Set" && method == "new" {
                    if targs.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`Set<T>.new()` expects 1 type argument");
                        return (Type::Set(Box::new(Type::Unknown)), 0);
                    }
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`Set<T>.new()` takes 0 arguments");
                    }
                    let elem = info.resolve_ty(&targs[0], expr.line, ctx.func, diags);
                    if !ctx.in_spec && !ctx.in_place_target && is_linear(&elem, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                        err(
                            diags,
                            "linear_in_collection",
                            expr.line,
                            ctx.func,
                            format!("cannot store linear type {} in `Set<{}>`", elem.display(), elem.display()),
                        );
                    } else if !elem.is_map_key() {
                        err(
                            diags,
                            "type_mismatch",
                            expr.line,
                            ctx.func,
                            format!("set element must be int, bool, str, or Idx<T>, got {}", elem.display()),
                        );
                    }
                    return (Type::Set(Box::new(elem)), 0);
                }
                if tname == "Table" && method == "new" {
                    if targs.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`Table<T>.new()` expects 1 type argument");
                        return (Type::Table(Box::new(Type::Unknown)), 0);
                    }
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`Table<T>.new()` takes 0 arguments");
                    }
                    let elem = info.resolve_ty(&targs[0], expr.line, ctx.func, diags);
                    if !ctx.in_spec && !ctx.in_place_target && is_linear(&elem, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                        err(
                            diags,
                            "linear_in_table",
                            expr.line,
                            ctx.func,
                            format!("cannot store linear type {} in `Table<{}>`", elem.display(), elem.display()),
                        );
                    }
                    return (Type::Table(Box::new(elem)), 0);
                }
                if info.mono.generic_structs.contains_key(tname.as_str()) {
                    let resolved_args: Vec<Type> = targs
                        .iter()
                        .map(|t| info.resolve_ty(t, expr.line, ctx.func, diags))
                        .collect();
                    match info.mono.instantiate_struct(tname, &resolved_args, &mut info.info.expr_types) {
                        Ok(mangled) => {
                            if let Some((mdef, fn_name)) = info.mono.concrete_methods.get(&(mangled.clone(), method.clone())).cloned() {
                                let has_self = mdef.params.first().is_some_and(|p| p.name == "self");
                                if !has_self {
                                    info.insert_method_target(
                                        expr.id,
                                        MethodResolution { func_name: fn_name, has_self: false },
                                    );
                                    let label = format!("{mangled}.{method}");
                                    return check_call_args_against_params(&label, &mdef, None, args, expr.id, expr.line, env, ctx, diags, info);
                                }
                            }
                            err(diags, "unknown_method", expr.line, ctx.func, format!("type `{mangled}` has no associated function `{method}`"));
                            return (Type::I64, 0);
                        }
                        Err(msg) => {
                            err(diags, "type_mismatch", expr.line, ctx.func, msg);
                            return (Type::I64, 0);
                        }
                    }
                }
            }
            if let ExprKind::Var(ename) = &base.kind {
                if ename == "Mutex" && method == "new" {
                    check_impure_spec_op("Mutex.new()", expr.line, ctx, diags);
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`Mutex.new(val)` expects 1 argument");
                        return (Type::Mutex(Box::new(Type::Unknown)), 0);
                    }
                    let val_hint = match expected {
                        Some(Type::Mutex(inner)) if **inner != Type::Unknown => Some(inner.as_ref()),
                        _ => None,
                    };
                    let (vty, vreg) = check_expr(&args[0].expr, val_hint, env, ctx, diags, info);
                    if vreg > 0 {
                        err(diags, "arena_escape", args[0].expr.line, ctx.func, "cannot store arena-allocated value in `Mutex`");
                    }
                    if !ctx.in_spec && is_linear(&vty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                        err(
                            diags,
                            "linear_in_mutex",
                            args[0].expr.line,
                            ctx.func,
                            format!("cannot store linear type {} in `Mutex<{}>`", vty.display(), vty.display()),
                        );
                        if let ExprKind::Var(v) = &args[0].expr.kind {
                            move_var_in_env(v, args[0].expr.line, true, env, ctx, diags);
                        }
                    }
                    let elem = match val_hint {
                        Some(h) if h.matches(&vty) => merge_type(h, &vty),
                        _ => vty,
                    };
                    return (Type::Mutex(Box::new(elem)), 0);
                }
                if ename == "Pool" && method == "new" {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`Pool.new(cap)` expects 1 argument");
                    } else {
                        let (cty, _) = check_expr(&args[0].expr, None, env, ctx, diags, info);
                        if !cty.is_int() && cty != Type::Unknown {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`Pool.new` capacity must be integer, got {}", cty.display()));
                        }
                    }
                    let out = match expected {
                        Some(Type::Pool(inner)) => Type::Pool(inner.clone()),
                        _ => Type::Pool(Box::new(Type::Unknown)),
                    };
                    return (out, 0);
                }
                if ename == "arena" && (method == "slice" || method == "alloc" || method == "list") {
                    if ctx.arena_depth == 0 {
                        err(diags, "arena_required", expr.line, ctx.func, format!("`arena.{method}` can only be called inside an `arena` block"));
                    }
                    if method == "list" {
                        if args.len() != 1 {
                            err(diags, "arity_mismatch", expr.line, ctx.func, "`arena.list(cap)` expects 1 argument");
                            return (Type::List(Box::new(Type::Unknown)), ctx.arena_depth);
                        }
                        let expected_elem = match expected {
                            Some(Type::List(elem)) if **elem != Type::Unknown => Some(elem.as_ref().clone()),
                            _ => None,
                        };
                        let Some(elem_ty) = expected_elem else {
                            err(diags, "type_inference", expr.line, ctx.func, "`arena.list(cap)` needs a contextual list type such as `let xs: [i64] = arena.list(cap)`");
                            check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                            return (Type::List(Box::new(Type::Unknown)), ctx.arena_depth);
                        };
                        if !elem_ty.is_scalar() || elem_ty == Type::Str || elem_ty == Type::StrBuf {
                            if !arena_payload_allowed(&elem_ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                                err(diags, "arena_payload", expr.line, ctx.func, format!("list element type {} is not a drop-free arena payload", elem_ty.display()));
                            }
                        }
                        if !ctx.in_spec && is_linear(&elem_ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                            err(diags, "arena_payload", expr.line, ctx.func, format!("list element type {} carries linear data", elem_ty.display()));
                        }
                        let (cty, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !cty.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`arena.list` capacity must be i64, got {}", cty.display()));
                        }
                        return (Type::List(Box::new(elem_ty)), ctx.arena_depth);
                    }
                    if method == "alloc" && args.len() == 1 {
                        let hint = match expected {
                            Some(Type::ArenaRef(inner)) if **inner != Type::Unknown => Some(inner.as_ref().clone()),
                            _ => None,
                        };
                        let (vty, _) = check_expr(&args[0].expr, hint.as_ref(), env, ctx, diags, info);
                        let vty = if vty == Type::Unknown {
                            hint.clone().unwrap_or(Type::Unknown)
                        } else {
                            vty
                        };
                        if vty == Type::Unknown {
                            err(diags, "type_inference", expr.line, ctx.func, "`arena.alloc(value)` needs a concrete drop-free struct type");
                            return (Type::ArenaRef(Box::new(Type::Unknown)), ctx.arena_depth);
                        }
                        let is_struct = matches!(vty, Type::Struct(_));
                        if !is_struct || !arena_payload_allowed(&vty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                            err(diags, "arena_payload", expr.line, ctx.func, format!("`arena.alloc(value)` requires a concrete drop-free struct, got {}", vty.display()));
                        }
                        return (Type::ArenaRef(Box::new(vty)), ctx.arena_depth);
                    }
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`arena.{method}(len, init)` expects 2 arguments"));
                        return (Type::List(Box::new(Type::I64)), ctx.arena_depth);
                    }
                    let (nty, _) = check_expr(&args[0].expr, None, env, ctx, diags, info);
                    if !nty.is_int() && nty != Type::Unknown {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`arena.{method}` length must be integer, got {}", nty.display()));
                    }
                    let elem_hint = match expected {
                        Some(Type::List(elem)) if **elem != Type::Unknown => Some(elem.as_ref()),
                        _ => None,
                    };
                    let (ity, _) = check_expr(&args[1].expr, elem_hint, env, ctx, diags, info);
                    let elem_ty = if ity == Type::Unknown { Type::I64 } else { ity };
                    if !ctx.in_spec && is_linear(&elem_ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                        err(
                            diags,
                            "linear_in_collection",
                            expr.line,
                            ctx.func,
                            format!("cannot store linear type {} in list `[{}]`", elem_ty.display(), elem_ty.display()),
                        );
                        if let ExprKind::Var(v) = &args[1].expr.kind {
                            move_var_in_env(v, args[1].expr.line, true, env, ctx, diags);
                        }
                    }
                    return (Type::List(Box::new(elem_ty)), ctx.arena_depth);
                }
                if ename == "Map" && method == "new" {
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`Map.new()` takes 0 arguments");
                    }
                    let out = match expected {
                        Some(Type::Map(k, v)) => Type::Map(k.clone(), v.clone()),
                        _ => Type::Map(Box::new(Type::Unknown), Box::new(Type::Unknown)),
                    };
                    return (out, 0);
                }
                if ename == "Set" && method == "new" {
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`Set.new()` takes 0 arguments");
                    }
                    let out = match expected {
                        Some(Type::Set(k)) => Type::Set(k.clone()),
                        _ => Type::Set(Box::new(Type::Unknown)),
                    };
                    return (out, 0);
                }
                if ename == "Table" && method == "new" && !info.mono.concrete_structs.contains_key("Table") {
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`Table.new()` takes 0 arguments");
                    }
                    let out = match expected {
                        Some(Type::Table(inner)) => Type::Table(inner.clone()),
                        _ => Type::Table(Box::new(Type::Unknown)),
                    };
                    return (out, 0);
                }
                if ename == "StrBuf" && method == "new" {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`StrBuf.new(cap)` takes 1 argument");
                    } else {
                        let (t, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t.is_int() && t != Type::Unknown {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`StrBuf.new` capacity must be integer, got {}", t.display()));
                        }
                    }
                    return (Type::StrBuf, 0);
                }
                if ename == "Result" {
                    let (exp_ok, exp_err) = match expected {
                        Some(Type::Result(ok, er)) => (
                            if **ok == Type::Unknown { None } else { Some(ok.as_ref()) },
                            if **er == Type::Unknown { None } else { Some(er.as_ref()) },
                        ),
                        _ => (None, None),
                    };
                    match method.as_str() {
                        "Ok" => {
                            if args.is_empty() {
                                return (Type::Result(Box::new(Type::Void), Box::new(exp_err.cloned().unwrap_or(Type::Unknown))), 0);
                            }
                            if args.len() != 1 {
                                err(diags, "arity_mismatch", expr.line, ctx.func, format!("`Result.Ok` expects 0 or 1 argument, got {}", args.len()));
                                return (Type::Result(Box::new(Type::Unknown), Box::new(Type::Unknown)), 0);
                            }
                            if matches!(&args[0].expr.kind, ExprKind::Var(v) if v == "void") && !env.contains_key("void") {
                                err(diags, "invalid_void_ok", args[0].expr.line, ctx.func, "`void` is a type, not a value; use `Ok()` for `Result<void, E>`");
                                return (Type::Result(Box::new(Type::Void), Box::new(exp_err.cloned().unwrap_or(Type::Unknown))), 0);
                            }
                            let (aty, areg) = check_expr(&args[0].expr, exp_ok, env, ctx, diags, info);
                            if !ctx.in_spec && is_linear(&aty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                                if let ExprKind::Var(v) = &args[0].expr.kind {
                                    move_var_in_env(v, args[0].expr.line, true, env, ctx, diags);
                                }
                            }
                            return (Type::Result(Box::new(aty), Box::new(exp_err.cloned().unwrap_or(Type::Unknown))), areg);
                        }
                        "Err" => {
                            if args.len() != 1 {
                                err(diags, "arity_mismatch", expr.line, ctx.func, format!("`Result.Err` expects 1 argument, got {}", args.len()));
                                return (Type::Result(Box::new(Type::Unknown), Box::new(Type::Unknown)), 0);
                            }
                            let (aty, areg) = check_expr(&args[0].expr, exp_err, env, ctx, diags, info);
                            if !ctx.in_spec && is_linear(&aty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                                if let ExprKind::Var(v) = &args[0].expr.kind {
                                    move_var_in_env(v, args[0].expr.line, true, env, ctx, diags);
                                }
                            }
                            return (Type::Result(Box::new(exp_ok.cloned().unwrap_or(Type::Unknown)), Box::new(aty)), areg);
                        }
                        _ => {
                            err(diags, "unknown_variant", expr.line, ctx.func, format!("Result has no variant `{method}`"));
                            return (Type::Result(Box::new(Type::Unknown), Box::new(Type::Unknown)), 0);
                        }
                    }
                }
                if ename == "Option" {
                    let exp_inner = match expected {
                        Some(Type::Option(t)) if **t != Type::Unknown => Some(t.as_ref()),
                        _ => None,
                    };
                    match method.as_str() {
                        "Some" => {
                            if args.len() != 1 {
                                err(diags, "arity_mismatch", expr.line, ctx.func, format!("`Option.Some` expects 1 argument, got {}", args.len()));
                                return (Type::Option(Box::new(Type::Unknown)), 0);
                            }
                            let (aty, areg) = check_expr(&args[0].expr, exp_inner, env, ctx, diags, info);
                            if !ctx.in_spec && is_linear(&aty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                                if let ExprKind::Var(v) = &args[0].expr.kind {
                                    move_var_in_env(v, args[0].expr.line, true, env, ctx, diags);
                                }
                            }
                            return (Type::Option(Box::new(aty)), areg);
                        }
                        "None" => {
                            if !args.is_empty() {
                                err(diags, "arity_mismatch", expr.line, ctx.func, "`Option.None` takes 0 arguments");
                            }
                            return (Type::Option(Box::new(exp_inner.cloned().unwrap_or(Type::Unknown))), 0);
                        }
                        _ => {
                            err(diags, "unknown_variant", expr.line, ctx.func, format!("Option has no variant `{method}`"));
                            return (Type::Option(Box::new(Type::Unknown)), 0);
                        }
                    }
                }
                if let Some(edef) = info.mono.concrete_enums.get(ename.as_str()).cloned() {
                    if let Some(vdef) = edef.variants.iter().find(|v| v.name == *method) {
                        if args.len() != vdef.fields.len() {
                            err(diags, "arity_mismatch", expr.line, ctx.func, format!("variant `{ename}.{method}` expects {} arg(s), got {}", vdef.fields.len(), args.len()));
                        }
                        let mut max_reg = 0;
                        let inflight_mark = info.in_flight_linear.len();
                        for (a, exp) in args.iter().zip(&vdef.fields) {
                            let (aty, areg) = check_expr(&a.expr, Some(exp), env, ctx, diags, info);
                            max_reg = max_reg.max(areg);
                            if !aty.matches(exp) {
                                err(diags, "type_mismatch", a.expr.line, ctx.func, format!("variant `{ename}.{method}` expects {}, got {}", exp.display(), aty.display()));
                            }
                            if !ctx.in_spec && is_linear(&aty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                                if let ExprKind::Var(v) = &a.expr.kind {
                                    move_var_in_env(v, a.expr.line, true, env, ctx, diags);
                                }
                                info.in_flight_linear.push(ctx.loop_depth);
                            }
                        }
                        info.in_flight_linear.truncate(inflight_mark);
                        return (Type::Enum(ename.clone()), max_reg);
                    }
                    err(diags, "unknown_variant", expr.line, ctx.func, format!("enum `{ename}` has no variant `{method}`"));
                    return (Type::Enum(ename.clone()), 0);
                }
                if !env.contains_key(ename.as_str()) {
                    if let Some((mdef, mangled)) = info.mono.concrete_methods.get(&(ename.clone(), method.clone())).cloned() {
                        let has_self = mdef.params.first().is_some_and(|p| p.name == "self");
                        if !has_self {
                            info.insert_method_target(
                                expr.id,
                                MethodResolution { func_name: mangled, has_self: false },
                            );
                            let label = format!("{ename}.{method}");
                            return check_call_args_against_params(&label, &mdef, None, args, expr.id, expr.line, env, ctx, diags, info);
                        }
                    }
                    if let Some(template) = info.mono.generic_structs.get(ename.as_str()).cloned() {
                        let mut inferred: Option<Vec<Type>> = None;
                        if let Some(Type::Struct(exp_mangled)) = expected {
                            if let Some((base, cargs)) = info.mono.reverse_struct.get(exp_mangled) {
                                if base == ename {
                                    inferred = Some(cargs.clone());
                                }
                            }
                        }
                        if inferred.is_none() {
                            if let Some(m) = info.mono.generic_impl_methods.get(&(ename.clone(), method.clone())).cloned() {
                                let mut bindings = HashMap::new();
                                if let Some(exp) = expected {
                                    info.mono.unify_type(&m.ret, exp, &template.type_params, &mut bindings);
                                }
                                for (a, p) in args.iter().zip(&m.params) {
                                    if template.type_params.iter().all(|tp| bindings.get(tp).is_some_and(|t| !type_has_unknown(t))) {
                                        break;
                                    }
                                    let p_hint = substitute_partial_type(&p.ty, &bindings, &template.type_params);
                                    let hint_opt = if p_hint == Type::Unknown { None } else { Some(&p_hint) };
                                    let aty = probe_expr_type(&a.expr, hint_opt, env, ctx, info);
                                    info.mono.unify_type(&p.ty, &aty, &template.type_params, &mut bindings);
                                }
                                if template.type_params.iter().all(|tp| bindings.contains_key(tp)) {
                                    inferred = Some(
                                        template
                                            .type_params
                                            .iter()
                                            .map(|tp| resolve_concrete_generics(&bindings[tp], expr.line, ctx.func, diags, info))
                                            .collect(),
                                    );
                                }
                            }
                        }
                        if let Some(cargs) = inferred {
                            if let Ok(mangled) = info.mono.instantiate_struct(ename, &cargs, &mut info.info.expr_types) {
                                if let Some((mdef, fn_name)) = info.mono.concrete_methods.get(&(mangled.clone(), method.clone())).cloned() {
                                    let has_self = mdef.params.first().is_some_and(|p| p.name == "self");
                                    if !has_self {
                                        info.insert_method_target(
                                            expr.id,
                                            MethodResolution { func_name: fn_name, has_self: false },
                                        );
                                        let label = format!("{mangled}.{method}");
                                        return check_call_args_against_params(&label, &mdef, None, args, expr.id, expr.line, env, ctx, diags, info);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            let (bty, breg) = check_expr(base, None, env, ctx, diags, info);
            if bty == Type::Error {
                return (Type::Error, breg);
            }
            if let Type::Struct(sname) | Type::Enum(sname) = &bty {
                if let Some((mdef, mangled)) = info.mono.concrete_methods.get(&(sname.clone(), method.clone())).cloned() {
                    let has_self = mdef.params.first().is_some_and(|p| p.name == "self");
                    if has_self {
                        info.insert_method_target(
                            expr.id,
                            MethodResolution { func_name: mangled, has_self: true },
                        );
                        let label = format!("{sname}.{method}");
                        return check_call_args_against_params(
                            &label,
                            &mdef,
                            Some((base, &bty, breg)),
                            args,
                            expr.id,
                            expr.line,
                            env,
                            ctx,
                            diags,
                            info,
                        );
                    }
                }
            }
            if bty == Type::Str {
                info.record_text_op_undo(expr.id);
                if let Some(result) = library::text_method(expr, method, args, env, ctx, diags, info) {
                    return result;
                }
            }
            match (&bty, method.as_str()) {
                (Type::Pool(elem), "insert") => {
                    check_impure_spec_op(".insert()", expr.line, ctx, diags);
                    if !ctx.in_spec && is_viewed_place(base, env, info) {
                        err(diags, "cannot_mutate_viewed", expr.line, ctx.func, "cannot call `.insert()` on a value viewed in a `.view(...)` loop");
                    } else if !ctx.in_spec && !is_mutable_place(base, env) {
                        err(diags, "cannot_mutate_borrow", expr.line, ctx.func, "cannot call `.insert()` on immutable Pool");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.insert(val)` takes 1 argument");
                        return (Type::Option(Box::new(Type::Id(Box::new(elem.as_ref().clone())))), 0);
                    }
                    let eh = if **elem == Type::Unknown { None } else { Some(elem.as_ref()) };
                    let (vty, vreg) = check_expr(&args[0].expr, eh, env, ctx, diags, info);
                    if !ctx.in_spec && is_linear(&vty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                        err(
                            diags,
                            "linear_in_collection",
                            args[0].expr.line,
                            ctx.func,
                            format!("cannot store linear type {} in `Pool<{}>`", vty.display(), vty.display()),
                        );
                        if let ExprKind::Var(v) = &args[0].expr.kind {
                            move_var_in_env(v, args[0].expr.line, true, env, ctx, diags);
                        }
                    }
                    if !elem.matches(&vty) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("pool `.insert` expects {}, got {}", elem.display(), vty.display()));
                    }
                    let final_elem = merge_type(elem, &vty);
                    if let ExprKind::Var(vname) = &base.kind {
                        if let Some(st) = env.get_mut(vname) {
                            if vreg > st.scope_depth && !vty.is_scalar() {
                                err(diags, "arena_escape", args[0].expr.line, ctx.func, format!("cannot insert arena-allocated value into outer Pool `{vname}`"));
                            }
                            st.ty = Type::Pool(Box::new(final_elem.clone()));
                        }
                    } else if vreg > breg && !vty.is_scalar() {
                        err(diags, "arena_escape", args[0].expr.line, ctx.func, "cannot insert arena-allocated value into outer Pool");
                    }
                    (Type::Option(Box::new(Type::Id(Box::new(final_elem)))), 0)
                }
                (Type::Pool(elem), "get") => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.get(id)` takes 1 argument");
                        return (Type::Option(Box::new(elem.as_ref().clone())), 0);
                    }
                    let id_hint = Type::Id(Box::new(elem.as_ref().clone()));
                    let (ity, _) = check_expr(&args[0].expr, Some(&id_hint), env, ctx, diags, info);
                    if !id_hint.matches(&ity) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("pool `.get` expects {}, got {}", id_hint.display(), ity.display()));
                    }
                    let reg = if elem.is_scalar() { 0 } else { breg };
                    (Type::Option(Box::new(elem.as_ref().clone())), reg)
                }
                (Type::Pool(elem), "set") => {
                    check_impure_spec_op(".set()", expr.line, ctx, diags);
                    if !ctx.in_spec && is_viewed_place(base, env, info) {
                        err(diags, "cannot_mutate_viewed", expr.line, ctx.func, "cannot call `.set()` on a value viewed in a `.view(...)` loop");
                    } else if !ctx.in_spec && !is_mutable_place(base, env) {
                        err(diags, "cannot_mutate_borrow", expr.line, ctx.func, "cannot call `.set()` on immutable Pool");
                    }
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.set(id, val)` takes 2 arguments");
                        return (Type::Bool, 0);
                    }
                    let id_hint = Type::Id(Box::new(elem.as_ref().clone()));
                    let (ity, _) = check_expr(&args[0].expr, Some(&id_hint), env, ctx, diags, info);
                    if !id_hint.matches(&ity) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("pool `.set` expects {}, got {}", id_hint.display(), ity.display()));
                    }
                    let eh = if **elem == Type::Unknown { None } else { Some(elem.as_ref()) };
                    let (vty, vreg) = check_expr(&args[1].expr, eh, env, ctx, diags, info);
                    if !ctx.in_spec && is_linear(&vty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                        err(
                            diags,
                            "linear_in_collection",
                            args[1].expr.line,
                            ctx.func,
                            format!("cannot store linear type {} in `Pool<{}>`", vty.display(), vty.display()),
                        );
                        if let ExprKind::Var(v) = &args[1].expr.kind {
                            move_var_in_env(v, args[1].expr.line, true, env, ctx, diags);
                        }
                    }
                    if !elem.matches(&vty) {
                        err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("pool `.set` value expects {}, got {}", elem.display(), vty.display()));
                    }
                    let base_depth = root_var_name(base)
                        .and_then(|n| env.get(n))
                        .map(|s| s.scope_depth)
                        .unwrap_or(breg);
                    if vreg > base_depth && !vty.is_scalar() {
                        err(diags, "arena_escape", args[1].expr.line, ctx.func, "cannot store arena-allocated value into outer Pool");
                    }
                    (Type::Bool, 0)
                }
                (Type::Pool(elem), "remove") => {
                    check_impure_spec_op(".remove()", expr.line, ctx, diags);
                    if !ctx.in_spec && is_viewed_place(base, env, info) {
                        err(diags, "cannot_mutate_viewed", expr.line, ctx.func, "cannot call `.remove()` on a value viewed in a `.view(...)` loop");
                    } else if !ctx.in_spec && !is_mutable_place(base, env) {
                        err(diags, "cannot_mutate_borrow", expr.line, ctx.func, "cannot call `.remove()` on immutable Pool");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.remove(id)` takes 1 argument");
                        return (Type::Option(Box::new(elem.as_ref().clone())), 0);
                    }
                    let id_hint = Type::Id(Box::new(elem.as_ref().clone()));
                    let (ity, _) = check_expr(&args[0].expr, Some(&id_hint), env, ctx, diags, info);
                    if !id_hint.matches(&ity) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("pool `.remove` expects {}, got {}", id_hint.display(), ity.display()));
                    }
                    let reg = if elem.is_scalar() { 0 } else { breg };
                    (Type::Option(Box::new(elem.as_ref().clone())), reg)
                }
                (Type::Pool(_), "len") | (Type::Pool(_), "cap") => {
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`.{method}()` takes 0 arguments"));
                    }
                    (Type::I64, 0)
                }
                (Type::Pool(_), "is_empty") => {
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.is_empty()` takes 0 arguments");
                    }
                    (Type::Bool, 0)
                }
                (Type::Table(elem), "add") => {
                    check_impure_spec_op(".add()", expr.line, ctx, diags);
                    if !ctx.in_spec && is_viewed_place(base, env, info) {
                        err(diags, "cannot_mutate_viewed", expr.line, ctx.func, "cannot call `.add()` on a value viewed in a `.view(...)` loop");
                    } else if !ctx.in_spec && !is_mutable_place(base, env) {
                        err(diags, "cannot_mutate_borrow", expr.line, ctx.func, "cannot call `.add()` on immutable Table");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.add(val)` takes 1 argument");
                        return (Type::Idx(Box::new(elem.as_ref().clone())), 0);
                    }
                    let eh = if **elem == Type::Unknown { None } else { Some(elem.as_ref()) };
                    let (vty, vreg) = check_expr(&args[0].expr, eh, env, ctx, diags, info);
                    if !ctx.in_spec && is_linear(&vty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                        err(
                            diags,
                            "linear_in_table",
                            args[0].expr.line,
                            ctx.func,
                            format!("cannot store linear type {} in `Table<{}>`", vty.display(), vty.display()),
                        );
                        if let ExprKind::Var(v) = &args[0].expr.kind {
                            move_var_in_env(v, args[0].expr.line, true, env, ctx, diags);
                        }
                    }
                    if !elem.matches(&vty) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("table `.add` expects {}, got {}", elem.display(), vty.display()));
                    }
                    if vreg > 0 && !vty.is_scalar() {
                        err(diags, "arena_escape", args[0].expr.line, ctx.func, "cannot store arena-allocated value in `Table`");
                    }
                    let final_elem = merge_type(elem, &vty);
                    if let ExprKind::Var(vname) = &base.kind {
                        if let Some(st) = env.get_mut(vname) {
                            st.ty = Type::Table(Box::new(final_elem.clone()));
                            if let Some(origin) = st.inferred_collection {
                                info.set(origin, st.ty.clone());
                            }
                        }
                    }
                    (Type::Idx(Box::new(final_elem)), 0)
                }
                (Type::Table(elem), "copy") => {
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.copy()` takes 0 arguments");
                    }
                    (Type::Table(elem.clone()), 0)
                }
                (Type::Idx(_), "raw") => {
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.raw()` takes 0 arguments");
                    }
                    (Type::U32, 0)
                }
                (Type::Result(_, _), "is_ok") | (Type::Result(_, _), "is_err") => {
                    check_temp_linear_borrow(base, &bty, env, ctx, diags, info, "method call");
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`.{method}()` takes 0 arguments"));
                    }
                    (Type::Bool, 0)
                }
                (Type::Option(_), "is_some") | (Type::Option(_), "is_none") => {
                    check_temp_linear_borrow(base, &bty, env, ctx, diags, info, "method call");
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`.{method}()` takes 0 arguments"));
                    }
                    (Type::Bool, 0)
                }
                (Type::Option(inner), "unwrap_or") | (Type::Result(inner, _), "unwrap_or") => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.unwrap_or(default)` takes 1 argument");
                        return (inner.as_ref().clone(), breg);
                    }
                    let hint = if **inner == Type::Unknown { expected } else { Some(inner.as_ref()) };
                    let def_moved = std::cell::RefCell::new(HashMap::new());
                    let def_ctx = CheckCtx { moved_outer: Some(&def_moved), ..*ctx };
                    let def_tx = env.begin_tx();
                    let (dty, dreg) = check_expr(&args[0].expr, hint, env, &def_ctx, diags, info);
                    let def_delta = if !ctx.in_spec && !expr_always_diverges(&args[0].expr) {
                        Some(capture_branch_delta(env, &def_tx, ctx.loop_depth))
                    } else {
                        None
                    };
                    env.rollback_tx(def_tx);
                    if let Some(ref delta) = def_delta {
                        apply_branch_delta(env, delta, info);
                        merge_conditional_moves(
                            env,
                            &def_moved.borrow(),
                            args[0].expr.line,
                            ctx,
                            "consumed conditionally in the lazy `.unwrap_or(...)` default",
                            diags,
                        );
                    }
                    if !ctx.in_spec
                        && (is_linear(&bty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props)
                            || is_linear(&dty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props))
                    {
                        err(
                            diags,
                            "linear_not_consumed",
                            expr.line,
                            ctx.func,
                            "cannot call `.unwrap_or(...)` on linear value; use `match` instead",
                        );
                    }
                    if !inner.matches(&dty) {
                        err(
                            diags,
                            "type_mismatch",
                            args[0].expr.line,
                            ctx.func,
                            format!("`.unwrap_or` default expects {}, got {}", inner.display(), dty.display()),
                        );
                    }
                    let out_ty = if **inner == Type::Unknown { dty } else { inner.as_ref().clone() };
                    let reg = if out_ty.is_scalar() { 0 } else { breg.max(dreg) };
                    (out_ty, reg)
                }
                (t, _) if t.is_view() => {
                    let option = |t| Type::Option(Box::new(t));
                    let (ret, params): (Type, &[Type]) = match method.as_str() {
                        "len" => (Type::I64, &[]),
                        "slice" => (t.clone(), &[Type::I64, Type::I64]),
                        "starts_with" | "ends_with" => (Type::Bool, std::slice::from_ref(t)),
                        "find_byte" => (Type::I64, &[Type::U8, Type::I64]),
                        "split_once" => (option(Type::Tuple(vec![t.clone(), t.clone()])), &[Type::U8]),
                        "parse_i64" => (option(Type::I64), &[]),
                        "utf8" if *t == Type::BytesView => (option(Type::StrView), &[]),
                        "to_owned" if *t == Type::BytesView => (Type::List(Box::new(Type::U8)), &[]),
                        "to_owned" => (Type::Str, &[]),
                        _ => {
                            err(diags, "unknown_method", expr.line, ctx.func, format!("{} has no method `{method}`", t.display()));
                            return (Type::Unknown, 0);
                        }
                    };
                    if args.len() != params.len() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{method}` expects {} arguments", params.len()));
                    }
                    for (arg, param) in args.iter().zip(params) {
                        let (actual, _) = check_expr(&arg.expr, Some(param), env, ctx, diags, info);
                        if arg.is_mut || arg.is_move || !param.matches(&actual) {
                            err(diags, "type_mismatch", arg.expr.line, ctx.func, format!("`{method}` expects {}, got {}", param.display(), actual.display()));
                        }
                    }
                    let reg = if matches!(method.as_str(), "slice" | "split_once" | "utf8") { breg } else { 0 };
                    (ret, reg)
                }
                (Type::Array(..), "len") | (Type::List(_), "len") | (Type::Map(_, _), "len") | (Type::Set(_), "len") | (Type::Table(_), "len") | (Type::Bytes, "len") | (Type::Str, "len") | (Type::StrBuf, "len") => {
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.len()` takes 0 arguments");
                    }
                    (Type::I64, 0)
                }
                (Type::List(_), "is_empty") | (Type::Map(_, _), "is_empty") | (Type::Set(_), "is_empty") | (Type::Table(_), "is_empty") | (Type::Bytes, "is_empty") | (Type::Str, "is_empty") | (Type::StrBuf, "is_empty") => {
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.is_empty()` takes 0 arguments");
                    }
                    (Type::Bool, 0)
                }
                (Type::StrBuf, "push") => {
                    check_impure_spec_op(".push()", expr.line, ctx, diags);
                    if !ctx.in_spec && is_readonly_lock_place(base, env, info) {
                        err(diags, "cannot_mutate_borrow", expr.line, ctx.func, "cannot call `.push()` on read-only locked StrBuf");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.push(s)` takes 1 argument");
                    } else {
                        let (t, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`StrBuf.push` expects str, got {}", t.display()));
                        }
                    }
                    (Type::Void, 0)
                }
                (Type::StrBuf, "push_i64") => {
                    check_impure_spec_op(".push_i64()", expr.line, ctx, diags);
                    if !ctx.in_spec && is_readonly_lock_place(base, env, info) {
                        err(diags, "cannot_mutate_borrow", expr.line, ctx.func, "cannot call `.push_i64()` on read-only locked StrBuf");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.push_i64(n)` takes 1 argument");
                    } else {
                        let (t, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t.is_int() && t != Type::Unknown {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`StrBuf.push_i64` expects integer, got {}", t.display()));
                        }
                    }
                    (Type::Void, 0)
                }
                (Type::StrBuf, "push_byte") => {
                    check_impure_spec_op(".push_byte()", expr.line, ctx, diags);
                    if !ctx.in_spec && is_readonly_lock_place(base, env, info) {
                        err(diags, "cannot_mutate_borrow", expr.line, ctx.func, "cannot call `.push_byte()` on read-only locked StrBuf");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.push_byte(b)` takes 1 argument");
                    } else {
                        let (t, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t.is_int() && t != Type::Unknown {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`StrBuf.push_byte` expects integer, got {}", t.display()));
                        }
                    }
                    (Type::Void, 0)
                }
                (Type::StrBuf, "to_str") => {
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.to_str()` takes 0 arguments");
                    }
                    (Type::Str, 0)
                }
                (Type::Map(kty, vty), "add") => {
                    check_impure_spec_op(".add()", expr.line, ctx, diags);
                    if !ctx.in_spec && is_readonly_lock_place(base, env, info) {
                        err(diags, "cannot_mutate_borrow", expr.line, ctx.func, "cannot call `.add()` on read-only locked Map");
                    }
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.add(k, delta)` takes 2 arguments");
                        return (Type::Void, 0);
                    }
                    let kh = if **kty == Type::Unknown { None } else { Some(kty.as_ref()) };
                    let vh = if **vty == Type::Unknown { Some(&Type::I64) } else { Some(vty.as_ref()) };
                    let (kt, kreg) = check_expr(&args[0].expr, kh, env, ctx, diags, info);
                    let (vt, vreg) = check_expr(&args[1].expr, vh, env, ctx, diags, info);
                    if !kt.is_map_key() || !kty.matches(&kt) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("map `.add` expects key of type {}, got {}", kty.display(), kt.display()));
                    }
                    if !vt.is_int() && vt != Type::Unknown {
                        err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("map `.add` delta must be integer, got {}", vt.display()));
                    }
                    if !vty.matches(&vt) {
                        err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("map value expects {}, got {}", vty.display(), vt.display()));
                    }
                    let max_reg = kreg.max(vreg);
                    if let ExprKind::Var(vname) = &base.kind {
                        if let Some(st) = env.get_mut(vname) {
                            if max_reg > st.scope_depth {
                                err(diags, "arena_escape", args[1].expr.line, ctx.func, format!("cannot insert arena-allocated value into outer map `{vname}`"));
                            }
                            let new_k = merge_type(kty, &kt);
                            let new_v = merge_type(vty, &vt);
                            st.ty = Type::Map(Box::new(new_k), Box::new(new_v));
                            if let Some(origin) = st.inferred_collection {
                                info.set(origin, st.ty.clone());
                            }
                        }
                    }
                    (Type::Void, 0)
                }
                (Type::Map(_, _), "reserve") => {
                    check_impure_spec_op(".reserve()", expr.line, ctx, diags);
                    if !ctx.in_spec && is_readonly_lock_place(base, env, info) {
                        err(diags, "cannot_mutate_borrow", expr.line, ctx.func, "cannot call `.reserve()` on read-only locked Map");
                    }
                    if let [total] = args.as_slice() {
                        let (total_ty, _) = check_expr(&total.expr, Some(&Type::I64), env, ctx, diags, info);
                        if !Type::I64.matches(&total_ty) {
                            err(diags, "type_mismatch", total.expr.line, ctx.func, format!("map `.reserve` expects i64, got {}", total_ty.display()));
                        }
                    } else {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.reserve(total)` takes 1 argument");
                    }
                    (Type::Result(Box::new(Type::Bool), Box::new(Type::Str)), 0)
                }
                (Type::Map(_, _), "capacity") => {
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.capacity()` takes 0 arguments");
                    }
                    (Type::I64, 0)
                }
                (Type::Map(kty, vty), "set" | "insert") => {
                    check_impure_spec_op(&format!(".{method}()"), expr.line, ctx, diags);
                    if !ctx.in_spec && is_readonly_lock_place(base, env, info) {
                        err(diags, "cannot_mutate_borrow", expr.line, ctx.func, format!("cannot call `.{method}()` on read-only locked Map"));
                    }
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`.{method}(k, v)` takes 2 arguments"));
                        return (Type::Void, 0);
                    }
                    let kh = if **kty == Type::Unknown { None } else { Some(kty.as_ref()) };
                    let vh = if **vty == Type::Unknown { None } else { Some(vty.as_ref()) };
                    let (kt, kreg) = check_expr(&args[0].expr, kh, env, ctx, diags, info);
                    let (vt, vreg) = check_expr(&args[1].expr, vh, env, ctx, diags, info);
                    if !ctx.in_spec && is_linear(&vt, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                        err(
                            diags,
                            "linear_in_collection",
                            args[1].expr.line,
                            ctx.func,
                            format!("cannot store linear type {} in map", vt.display()),
                        );
                        if let ExprKind::Var(v) = &args[1].expr.kind {
                            move_var_in_env(v, args[1].expr.line, true, env, ctx, diags);
                        }
                    }
                    if !kt.is_map_key() {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("map key must be int, bool, or str, got {}", kt.display()));
                    }
                    if !kty.matches(&kt) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("map key expects {}, got {}", kty.display(), kt.display()));
                    }
                    if !vty.matches(&vt) {
                        err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("map value expects {}, got {}", vty.display(), vt.display()));
                    }
                    let max_reg = kreg.max(vreg);
                    if let ExprKind::Var(vname) = &base.kind {
                        if let Some(st) = env.get_mut(vname) {
                            if max_reg > st.scope_depth {
                                err(diags, "arena_escape", args[1].expr.line, ctx.func, format!("cannot insert arena-allocated value into outer map `{vname}`"));
                            }
                            let new_k = merge_type(kty, &kt);
                            let new_v = merge_type(vty, &vt);
                            st.ty = Type::Map(Box::new(new_k), Box::new(new_v));
                            if let Some(origin) = st.inferred_collection {
                                info.set(origin, st.ty.clone());
                            }
                        }
                    } else if max_reg > breg {
                        err(diags, "arena_escape", args[1].expr.line, ctx.func, "cannot insert arena-allocated value into outer map");
                    }
                    (Type::Void, 0)
                }
                (Type::Map(kty, vty), "get") => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.get(k)` takes 1 argument");
                        return (Type::Option(Box::new(vty.as_ref().clone())), 0);
                    }
                    let kh = if **kty == Type::Unknown { None } else { Some(kty.as_ref()) };
                    let (kt, _) = check_expr(&args[0].expr, kh, env, ctx, diags, info);
                    if !kt.is_map_key() || !kty.matches(&kt) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("map `.get` expects key of type {}, got {}", kty.display(), kt.display()));
                    }
                    let reg = if vty.is_scalar() { 0 } else { breg };
                    (Type::Option(Box::new(vty.as_ref().clone())), reg)
                }
                (Type::Map(kty, _), "contains" | "contains_key") => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`.{method}(k)` takes 1 argument"));
                        return (Type::Bool, 0);
                    }
                    let kh = if **kty == Type::Unknown { None } else { Some(kty.as_ref()) };
                    let (kt, _) = check_expr(&args[0].expr, kh, env, ctx, diags, info);
                    if !kt.is_map_key() || !kty.matches(&kt) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("map `.{method}` expects key of type {}, got {}", kty.display(), kt.display()));
                    }
                    (Type::Bool, 0)
                }
                (Type::Map(kty, _), "remove") => {
                    check_impure_spec_op(".remove()", expr.line, ctx, diags);
                    if !ctx.in_spec && is_readonly_lock_place(base, env, info) {
                        err(diags, "cannot_mutate_borrow", expr.line, ctx.func, "cannot call `.remove()` on read-only locked Map");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.remove(k)` takes 1 argument");
                        return (Type::Void, 0);
                    }
                    let kh = if **kty == Type::Unknown { None } else { Some(kty.as_ref()) };
                    let (kt, _) = check_expr(&args[0].expr, kh, env, ctx, diags, info);
                    if !kt.is_map_key() || !kty.matches(&kt) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("map `.remove` expects key of type {}, got {}", kty.display(), kt.display()));
                    }
                    (Type::Void, 0)
                }
                (Type::Map(kty, _), "keys") => {
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.keys()` takes 0 arguments");
                    }
                    (Type::List(Box::new(kty.as_ref().clone())), breg)
                }
                (Type::Map(_, vty), "values") => {
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.values()` takes 0 arguments");
                    }
                    (Type::List(Box::new(vty.as_ref().clone())), breg)
                }
                (Type::Map(kty, vty), "copy") => {
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.copy()` takes 0 arguments");
                    }
                    let reg = if vty.is_scalar() { 0 } else { breg };
                    (Type::Map(kty.clone(), vty.clone()), reg)
                }
                (Type::Set(kty), "insert") => {
                    check_impure_spec_op(".insert()", expr.line, ctx, diags);
                    if !ctx.in_spec && is_readonly_lock_place(base, env, info) {
                        err(diags, "cannot_mutate_borrow", expr.line, ctx.func, "cannot call `.insert()` on read-only locked Set");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.insert(v)` takes 1 argument");
                        return (Type::Bool, 0);
                    }
                    let kh = if **kty == Type::Unknown { None } else { Some(kty.as_ref()) };
                    let (kt, kreg) = check_expr(&args[0].expr, kh, env, ctx, diags, info);
                    if !ctx.in_spec && is_linear(&kt, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                        err(
                            diags,
                            "linear_in_collection",
                            args[0].expr.line,
                            ctx.func,
                            format!("cannot store linear type {} in `Set<{}>`", kt.display(), kt.display()),
                        );
                        if let ExprKind::Var(v) = &args[0].expr.kind {
                            move_var_in_env(v, args[0].expr.line, true, env, ctx, diags);
                        }
                    }
                    if !kt.is_map_key() {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("set element must be int, bool, or str, got {}", kt.display()));
                    }
                    if !kty.matches(&kt) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("set element expects {}, got {}", kty.display(), kt.display()));
                    }
                    if let ExprKind::Var(vname) = &base.kind {
                        if let Some(st) = env.get_mut(vname) {
                            if kreg > st.scope_depth {
                                err(diags, "arena_escape", args[0].expr.line, ctx.func, format!("cannot insert arena-allocated value into outer set `{vname}`"));
                            }
                            let new_k = merge_type(kty, &kt);
                            st.ty = Type::Set(Box::new(new_k));
                            if let Some(origin) = st.inferred_collection {
                                info.set(origin, st.ty.clone());
                            }
                        }
                    } else if kreg > breg {
                        err(diags, "arena_escape", args[0].expr.line, ctx.func, "cannot insert arena-allocated value into outer set");
                    }
                    (Type::Bool, 0)
                }
                (Type::Set(kty), "contains") => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.contains(v)` takes 1 argument");
                        return (Type::Bool, 0);
                    }
                    let kh = if **kty == Type::Unknown { None } else { Some(kty.as_ref()) };
                    let (kt, _) = check_expr(&args[0].expr, kh, env, ctx, diags, info);
                    if !kt.is_map_key() || !kty.matches(&kt) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("set `.contains` expects element of type {}, got {}", kty.display(), kt.display()));
                    }
                    (Type::Bool, 0)
                }
                (Type::Set(kty), "remove") => {
                    check_impure_spec_op(".remove()", expr.line, ctx, diags);
                    if !ctx.in_spec && is_readonly_lock_place(base, env, info) {
                        err(diags, "cannot_mutate_borrow", expr.line, ctx.func, "cannot call `.remove()` on read-only locked Set");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.remove(v)` takes 1 argument");
                        return (Type::Bool, 0);
                    }
                    let kh = if **kty == Type::Unknown { None } else { Some(kty.as_ref()) };
                    let (kt, _) = check_expr(&args[0].expr, kh, env, ctx, diags, info);
                    if !kt.is_map_key() || !kty.matches(&kt) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("set `.remove` expects element of type {}, got {}", kty.display(), kt.display()));
                    }
                    (Type::Bool, 0)
                }
                (Type::Set(kty), "items") => {
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.items()` takes 0 arguments");
                    }
                    (Type::List(Box::new(kty.as_ref().clone())), 0)
                }
                (Type::Set(kty), "copy") => {
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.copy()` takes 0 arguments");
                    }
                    (Type::Set(kty.clone()), 0)
                }
                (Type::List(elem), "view") => {
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.view(start, end)` takes 2 arguments");
                    } else {
                        let (st, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !st.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`.view` start must be i64, got {}", st.display()));
                        }
                        let (et, _) = check_expr(&args[1].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !et.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`.view` end must be i64, got {}", et.display()));
                        }
                    }
                    if !info.view_loop_iters.contains(&expr.id) {
                        err(
                            diags,
                            "view_loop_only",
                            expr.line,
                            ctx.func,
                            "`.view(start, end)` is loop-only and may only be used as the iterable of `for ... in ...`; use `xs[start..end]` for a copied slice",
                        );
                    }
                    let reg = if elem.is_scalar() { 0 } else { breg };
                    (Type::List(elem.clone()), reg)
                }
                (Type::List(elem), "copy") => {
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.copy()` takes 0 arguments");
                    }
                    let reg = if elem.is_scalar() { 0 } else { breg };
                    (Type::List(elem.clone()), reg)
                }
                (Type::List(elem), "extend") => {
                    check_impure_spec_op(".extend()", expr.line, ctx, diags);
                    if !ctx.in_spec && is_viewed_place(base, env, info) {
                        err(diags, "cannot_mutate_viewed", expr.line, ctx.func, "cannot call `.extend()` on a list viewed in a `.view(...)` loop");
                    } else if !ctx.in_spec && is_readonly_lock_place(base, env, info) {
                        err(diags, "cannot_mutate_borrow", expr.line, ctx.func, "cannot call `.extend()` on read-only locked list");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.extend(other)` takes 1 argument");
                        return (Type::Void, 0);
                    }
                    let oh = if **elem == Type::Unknown { None } else { Some(Type::List(elem.clone())) };
                    let (oty, oreg) = check_expr(&args[0].expr, oh.as_ref(), env, ctx, diags, info);
                    let oelem = match &oty {
                        Type::List(e) => e.as_ref().clone(),
                        Type::Unknown => Type::Unknown,
                        _ => {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`.extend()` expects [{}], got {}", elem.display(), oty.display()));
                            Type::Unknown
                        }
                    };
                    if !ctx.in_spec && is_linear(&oelem, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                        err(
                            diags,
                            "linear_in_collection",
                            args[0].expr.line,
                            ctx.func,
                            format!("cannot store linear type {} in list `[{}]`", oelem.display(), oelem.display()),
                        );
                    }
                    if !elem.matches(&oelem) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("cannot extend [{}] with [{}]", elem.display(), oelem.display()));
                    }
                    if let ExprKind::Var(vname) = &base.kind {
                        if let Some(st) = env.get_mut(vname) {
                            if !oelem.is_scalar() && oreg > st.scope_depth {
                                err(diags, "arena_escape", args[0].expr.line, ctx.func, format!("cannot extend outer list `{vname}` with arena-allocated elements"));
                            }
                            if **elem == Type::Unknown && oelem != Type::Unknown {
                                st.ty = Type::List(Box::new(oelem));
                                if let Some(origin) = st.inferred_collection {
                                    info.set(origin, st.ty.clone());
                                }
                            }
                        }
                    } else if !oelem.is_scalar() && oreg > breg {
                        err(diags, "arena_escape", args[0].expr.line, ctx.func, "cannot extend outer list with arena-allocated elements");
                    }
                    (Type::Void, 0)
                }
                (Type::List(elem), "pop") => {
                    check_impure_spec_op(".pop()", expr.line, ctx, diags);
                    if !ctx.in_spec && is_viewed_place(base, env, info) {
                        err(diags, "cannot_mutate_viewed", expr.line, ctx.func, "cannot call `.pop()` on a list viewed in a `.view(...)` loop");
                    } else if !ctx.in_spec && is_readonly_lock_place(base, env, info) {
                        err(diags, "cannot_mutate_borrow", expr.line, ctx.func, "cannot call `.pop()` on read-only locked list");
                    }
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.pop()` takes 0 arguments");
                    }
                    let reg = if elem.is_scalar() { 0 } else { breg };
                    (Type::Option(Box::new(elem.as_ref().clone())), reg)
                }
                (Type::List(elem), "contains") => {
                    info.record_method_target_undo(expr.id);
                    library::list_contains(expr, elem, args, env, ctx, diags, info);
                    (Type::Bool, 0)
                }
                (Type::List(elem), "join") => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.join(sep)` takes 1 argument");
                    } else {
                        let (sty, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !sty.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`.join()` expects str separator, got {}", sty.display()));
                        }
                    }
                    if !elem.matches(&Type::Str) {
                        err(diags, "type_mismatch", expr.line, ctx.func, format!("`.join()` requires [str], got [{}]", elem.display()));
                    }
                    library::require_helper(info, "join");
                    (Type::Str, 0)
                }
                (Type::List(elem), "sort" | "sort_by") => {
                    check_impure_spec_op(&format!(".{method}()"), expr.line, ctx, diags);
                    if !ctx.in_spec && is_viewed_place(base, env, info) {
                        err(diags, "cannot_mutate_viewed", expr.line, ctx.func, format!("cannot call `.{method}()` on a list viewed in a `.view(...)` loop"));
                    } else if !ctx.in_spec && is_readonly_lock_place(base, env, info) {
                        err(diags, "cannot_mutate_borrow", expr.line, ctx.func, format!("cannot call `.{method}()` on read-only locked list"));
                    }
                    info.record_method_target_undo(expr.id);
                    library::sort(expr, base, elem, method, args, env, ctx, diags, info);
                    (Type::Void, 0)
                }
                (Type::List(elem), "push") => {
                    check_impure_spec_op(".push()", expr.line, ctx, diags);
                    if !ctx.in_spec && is_viewed_place(base, env, info) {
                        err(diags, "cannot_mutate_viewed", expr.line, ctx.func, "cannot call `.push()` on a list viewed in a `.view(...)` loop");
                    } else if !ctx.in_spec && is_readonly_lock_place(base, env, info) {
                        err(diags, "cannot_mutate_borrow", expr.line, ctx.func, "cannot call `.push()` on read-only locked list");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.push(x)` takes 1 argument");
                        return (Type::Void, 0);
                    }
                    let eh = if **elem == Type::Unknown { None } else { Some(elem.as_ref()) };
                    let (vty, vreg) = check_expr(&args[0].expr, eh, env, ctx, diags, info);
                    if !ctx.in_spec && is_linear(&vty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                        err(
                            diags,
                            "linear_in_collection",
                            args[0].expr.line,
                            ctx.func,
                            format!("cannot store linear type {} in list `[{}]`", vty.display(), vty.display()),
                        );
                        if let ExprKind::Var(v) = &args[0].expr.kind {
                            move_var_in_env(v, args[0].expr.line, true, env, ctx, diags);
                        }
                    }
                    if !elem.matches(&vty) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("cannot push {} into [{}]", vty.display(), elem.display()));
                    }
                    if let ExprKind::Var(vname) = &base.kind {
                        if let Some(st) = env.get_mut(vname) {
                            if vreg > st.scope_depth {
                                err(diags, "arena_escape", args[0].expr.line, ctx.func, format!("cannot push arena-allocated value into outer list `{vname}`"));
                            }
                            if **elem == Type::Unknown && vty != Type::Unknown {
                                st.ty = Type::List(Box::new(vty));
                                if let Some(origin) = st.inferred_collection {
                                    info.set(origin, st.ty.clone());
                                }
                            }
                        }
                    } else if vreg > breg {
                        err(diags, "arena_escape", args[0].expr.line, ctx.func, "cannot push arena-allocated value into outer list");
                    }
                    (Type::Void, 0)
                }
                (Type::List(elem), "map") => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.map(f)` takes 1 argument");
                        return (Type::List(Box::new(Type::Unknown)), 0);
                    }
                    let (out_ty, out_reg) = check_callback(&args[0].expr, elem, false, env, ctx, diags, info);
                    if !ctx.in_spec && is_linear(&out_ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                        err(
                            diags,
                            "linear_in_collection",
                            expr.line,
                            ctx.func,
                            format!("cannot store linear type {} in list `[{}]`", out_ty.display(), out_ty.display()),
                        );
                    }
                    (Type::List(Box::new(out_ty)), breg.max(out_reg))
                }
                (Type::List(elem), "filter") => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.filter(f)` takes 1 argument");
                        return (bty, breg);
                    }
                    let (pred_ty, _) = check_callback(&args[0].expr, elem, false, env, ctx, diags, info);
                    if !pred_ty.matches(&Type::Bool) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`.filter` callback must return bool, got {}", pred_ty.display()));
                    }
                    (bty, breg)
                }
                (Type::List(elem), "any") => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.any(f)` takes 1 argument");
                        return (Type::Bool, 0);
                    }
                    let (pred_ty, _) = check_callback(&args[0].expr, elem, false, env, ctx, diags, info);
                    if !pred_ty.matches(&Type::Bool) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`.any` callback must return bool, got {}", pred_ty.display()));
                    }
                    (Type::Bool, 0)
                }
                (Type::List(elem), "sum") => {
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.sum()` takes 0 arguments");
                    }
                    if !elem.matches(&Type::I64) {
                        err(diags, "type_mismatch", expr.line, ctx.func, format!("`.sum()` requires [i64], got [{}]", elem.display()));
                    }
                    (Type::I64, 0)
                }
                (Type::Bytes, "slice") => {
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.slice(start, end)` takes 2 arguments");
                    }
                    for a in args {
                        let (t, _) = check_expr(&a.expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t.matches(&Type::I64) {
                            err(diags, "type_mismatch", a.expr.line, ctx.func, format!("slice bound must be i64, got {}", t.display()));
                        }
                    }
                    (Type::Bytes, breg)
                }
                (Type::Bytes, "find_byte") => {
                    if args.is_empty() || args.len() > 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.find_byte(byte [, from])` takes 1 or 2 arguments");
                    }
                    for a in args {
                        let (t, _) = check_expr(&a.expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t.matches(&Type::I64) {
                            err(diags, "type_mismatch", a.expr.line, ctx.func, format!("find_byte argument must be i64, got {}", t.display()));
                        }
                    }
                    (Type::I64, 0)
                }
                (Type::U32 | Type::U64 | Type::I32 | Type::I64 | Type::F32 | Type::F64, "to_le_bytes") => {
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.to_le_bytes()` takes 0 arguments");
                    }
                    (Type::List(Box::new(Type::U8)), 0)
                }
                (Type::F32, "to_bits") => {
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.to_bits()` takes 0 arguments");
                    }
                    (Type::U32, 0)
                }
                (Type::F64, "to_bits") => {
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.to_bits()` takes 0 arguments");
                    }
                    (Type::U64, 0)
                }
                (Type::Simd(kind), "store") => {
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.store(mut dst, offset)` takes 2 arguments");
                        return (Type::Void, 0);
                    }
                    check_simd_store_target(&args[0], &kind.lane(), env, ctx, diags, info);
                    let (ot, _) = check_expr(&args[1].expr, Some(&Type::I64), env, ctx, diags, info);
                    if !ot.matches(&Type::I64) {
                        err(diags, "simd_type", args[1].expr.line, ctx.func, format!("simd store offset must be i64, got {}", ot.display()));
                    }
                    (Type::Void, 0)
                }
                (Type::Simd(kind), "extract") => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`.extract(i)` takes 1 argument");
                        return (kind.lane(), 0);
                    }
                    let (it, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                    if !it.matches(&Type::I64) {
                        err(diags, "simd_type", args[0].expr.line, ctx.func, format!("simd lane index must be i64, got {}", it.display()));
                    }
                    (kind.lane(), 0)
                }
                (Type::Simd(kind), "min" | "max" | "eq" | "lt") => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`.{method}(other)` takes 1 argument"));
                    }
                    let (ot, _) = check_expr(&args[0].expr, Some(&bty), env, ctx, diags, info);
                    if ot != Type::Unknown && !bty.matches(&ot) {
                        err(diags, "simd_type", args[0].expr.line, ctx.func, format!("simd `{method}` expects {}, got {}", bty.display(), ot.display()));
                    }
                    if method == "eq" || method == "lt" {
                        (Type::Mask(kind.lanes() as u8), 0)
                    } else {
                        (bty.clone(), 0)
                    }
                }
                (Type::Simd(_), _) => {
                    err(diags, "simd_type", expr.line, ctx.func, format!("{} has no method `{method}`", bty.display()));
                    (Type::I64, 0)
                }
                (Type::Mask(_), "movemask" | "any" | "all") => {
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`.{method}()` takes 0 arguments"));
                    }
                    if method == "movemask" {
                        (Type::I64, 0)
                    } else {
                        (Type::Bool, 0)
                    }
                }
                (Type::Mask(_), _) => {
                    err(diags, "simd_type", expr.line, ctx.func, format!("{} has no method `{method}`", bty.display()));
                    (Type::I64, 0)
                }
                _ => {
                    err(diags, "unknown_method", expr.line, ctx.func, format!("type {} has no method `{method}`", bty.display()));
                    (Type::I64, 0)
                }
            }
        }
        ExprKind::Unary(op, inner) => match op {
            UnOp::Neg => {
                if let ExprKind::Int(n) = inner.kind {
                    let target = match expected {
                        Some(t) if t.is_int() => t.clone(),
                        _ => Type::I64,
                    };
                    check_int_range(-n, &target, expr.line, ctx.func, diags);
                    info.set(inner.id, target.clone());
                    return (target, 0);
                }
                let (ity, _) = check_expr(inner, expected, env, ctx, diags, info);
                if ity == Type::Error {
                    return (Type::Error, 0);
                }
                if !(ity.is_signed_int() || ity.is_float() || ity == Type::Unknown) {
                    err(diags, "type_mismatch", expr.line, ctx.func, format!("unary `-` expects signed integer or float, got {}", ity.display()));
                }
                let out = if ity.is_signed_int() || ity.is_float() { ity } else { Type::I64 };
                (out, 0)
            }
            UnOp::Not => {
                let (ity, _) = check_expr(inner, Some(&Type::Bool), env, ctx, diags, info);
                if ity == Type::Error {
                    return (Type::Error, 0);
                }
                if !ity.matches(&Type::Bool) {
                    err(diags, "type_mismatch", expr.line, ctx.func, format!("`not` expects bool, got {}", ity.display()));
                }
                (Type::Bool, 0)
            }
        },
        ExprKind::Binary(op, l, r) => match op {
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
                let (lt, rt) = if let Some(exp) = expected.filter(|t| t.is_numeric()) {
                    let (lt, _) = check_expr(l, Some(exp), env, ctx, diags, info);
                    let (rt, _) = check_expr(r, Some(exp), env, ctx, diags, info);
                    (lt, rt)
                } else if is_untyped_int_expr(l) && !is_untyped_int_expr(r) {
                    let (rt, _) = check_expr(r, None, env, ctx, diags, info);
                    let l_hint = if rt.is_int() { Some(&rt) } else { None };
                    let (lt, _) = check_expr(l, l_hint, env, ctx, diags, info);
                    (lt, rt)
                } else if is_untyped_float_expr(l) && !is_untyped_float_expr(r) {
                    let (rt, _) = check_expr(r, None, env, ctx, diags, info);
                    let l_hint = if rt.is_float() { Some(&rt) } else { None };
                    let (lt, _) = check_expr(l, l_hint, env, ctx, diags, info);
                    (lt, rt)
                } else {
                    let (lt, _) = check_expr(l, None, env, ctx, diags, info);
                    let r_hint = if lt.is_numeric() { Some(&lt) } else { None };
                    let (rt, _) = check_expr(r, r_hint, env, ctx, diags, info);
                    (lt, rt)
                };
                if lt == Type::Error || rt == Type::Error {
                    return (Type::Error, 0);
                }
                if matches!(lt, Type::Simd(_)) || matches!(rt, Type::Simd(_)) || lt.is_mask() || rt.is_mask() {
                    if !matches!(*op, BinOp::Add | BinOp::Sub | BinOp::Mul) {
                        err(diags, "simd_type", expr.line, ctx.func, format!("simd does not support `{op:?}` on {} and {}", lt.display(), rt.display()));
                        return (Type::Error, 0);
                    }
                    if lt != rt || !lt.is_simd() {
                        err(diags, "simd_type", expr.line, ctx.func, format!("simd arithmetic requires matching vector types, got {} and {}", lt.display(), rt.display()));
                        return (Type::Error, 0);
                    }
                    return (lt, 0);
                }
                if *op == BinOp::Add && (lt == Type::Str || rt == Type::Str) {
                    if !lt.matches(&Type::Str) || !rt.matches(&Type::Str) {
                        err(diags, "type_mismatch", expr.line, ctx.func, format!("string concatenation expects str and str, got {} and {}", lt.display(), rt.display()));
                    }
                    return (Type::Str, 0);
                }
                if *op == BinOp::Mod {
                    let ok = (lt.is_int() || lt == Type::Unknown)
                        && (rt.is_int() || rt == Type::Unknown)
                        && lt.matches(&rt);
                    if !ok {
                        err(diags, "type_mismatch", expr.line, ctx.func, format!("modulo expects matching integer types, got {} and {}", lt.display(), rt.display()));
                    }
                    let out = if lt == Type::Unknown { rt } else { lt };
                    return (if out.is_int() { out } else { Type::I64 }, 0);
                }
                let ok = (lt.is_numeric() || lt == Type::Unknown)
                    && (rt.is_numeric() || rt == Type::Unknown)
                    && lt.matches(&rt);
                if !ok {
                    err(diags, "type_mismatch", expr.line, ctx.func, format!("arithmetic expects matching numeric types, got {} and {}", lt.display(), rt.display()));
                }
                let out = if lt == Type::Unknown { rt } else { lt };
                (if out.is_numeric() { out } else { Type::I64 }, 0)
            }
            BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr => {
                let (lt, rt) = if let Some(exp) = expected.filter(|t| t.is_int()) {
                    let (lt, _) = check_expr(l, Some(exp), env, ctx, diags, info);
                    let (rt, _) = check_expr(r, Some(exp), env, ctx, diags, info);
                    (lt, rt)
                } else if is_untyped_int_expr(l) && !is_untyped_int_expr(r) {
                    let (rt, _) = check_expr(r, None, env, ctx, diags, info);
                    let l_hint = if rt.is_int() { Some(&rt) } else { None };
                    let (lt, _) = check_expr(l, l_hint, env, ctx, diags, info);
                    (lt, rt)
                } else {
                    let (lt, _) = check_expr(l, None, env, ctx, diags, info);
                    let r_hint = if lt.is_int() { Some(&lt) } else { None };
                    let (rt, _) = check_expr(r, r_hint, env, ctx, diags, info);
                    (lt, rt)
                };
                if lt == Type::Error || rt == Type::Error {
                    return (Type::Error, 0);
                }
                let ok = (lt.is_int() || lt == Type::Unknown)
                    && (rt.is_int() || rt == Type::Unknown)
                    && lt.matches(&rt);
                if !ok {
                    err(diags, "type_mismatch", expr.line, ctx.func, format!("bitwise op expects matching integer types, got {} and {}", lt.display(), rt.display()));
                }
                let out = if lt == Type::Unknown { rt } else { lt };
                (if out.is_int() { out } else { Type::I64 }, 0)
            }
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::Eq | BinOp::Ne => {
                let (lt, rt) = if is_untyped_int_expr(l) && !is_untyped_int_expr(r) {
                    let (rt, _) = check_expr(r, None, env, ctx, diags, info);
                    let l_hint = if rt.is_int() { Some(&rt) } else { None };
                    let (lt, _) = check_expr(l, l_hint, env, ctx, diags, info);
                    (lt, rt)
                } else if is_untyped_float_expr(l) && !is_untyped_float_expr(r) {
                    let (rt, _) = check_expr(r, None, env, ctx, diags, info);
                    let l_hint = if rt.is_float() { Some(&rt) } else { None };
                    let (lt, _) = check_expr(l, l_hint, env, ctx, diags, info);
                    (lt, rt)
                } else {
                    let (lt, _) = check_expr(l, None, env, ctx, diags, info);
                    let r_hint = if lt == Type::Unknown { None } else { Some(&lt) };
                    let (rt, _) = check_expr(r, r_hint, env, ctx, diags, info);
                    (lt, rt)
                };
                if lt == Type::Error || rt == Type::Error {
                    return (Type::Error, 0);
                }
                if matches!(op, BinOp::Eq | BinOp::Ne) {
                    check_temp_linear_borrow(l, &lt, env, ctx, diags, info, "comparison");
                    check_temp_linear_borrow(r, &rt, env, ctx, diags, info, "comparison");
                    if !lt.matches(&rt) {
                        err(diags, "type_mismatch", expr.line, ctx.func, format!("cannot compare {} and {}", lt.display(), rt.display()));
                    }
                } else {
                    let ordered = |ty: &Type| ty.is_numeric() || matches!(ty, Type::Str | Type::Unknown);
                    let ok = ordered(&lt) && ordered(&rt) && lt.matches(&rt);
                    if !ok {
                        err(diags, "type_mismatch", expr.line, ctx.func, format!("comparison expects matching numbers or two strings, got {} and {}", lt.display(), rt.display()));
                    }
                }
                (Type::Bool, 0)
            }
            BinOp::And | BinOp::Or | BinOp::Implies => {
                let (lt, _) = check_expr(l, Some(&Type::Bool), env, ctx, diags, info);
                let rhs_moved = std::cell::RefCell::new(HashMap::new());
                let rhs_ctx = CheckCtx { moved_outer: Some(&rhs_moved), ..*ctx };
                let rhs_tx = env.begin_tx();
                let (rt, _) = check_expr(r, Some(&Type::Bool), env, &rhs_ctx, diags, info);
                let rhs_delta = capture_branch_delta(env, &rhs_tx, ctx.loop_depth);
                env.rollback_tx(rhs_tx);
                apply_branch_delta(env, &rhs_delta, info);
                merge_conditional_moves(
                    env,
                    &rhs_moved.borrow(),
                    r.line,
                    ctx,
                    "consumed conditionally in short-circuit expression",
                    diags,
                );
                if lt == Type::Error || rt == Type::Error {
                    return (Type::Error, 0);
                }
                if !lt.matches(&Type::Bool) || !rt.matches(&Type::Bool) {
                    err(diags, "type_mismatch", expr.line, ctx.func, format!("logical op expects bool, got {} and {}", lt.display(), rt.display()));
                }
                (Type::Bool, 0)
            }
        },
        ExprKind::StructLit(name, targs, fields) => {
            let resolved_name = if let Some(template) = info.mono.generic_structs.get(name.as_str()).cloned() {
                let concrete_args = if !targs.is_empty() {
                    targs
                        .iter()
                        .map(|t| info.resolve_ty(t, expr.line, ctx.func, diags))
                        .collect::<Vec<_>>()
                } else {
                    let mut bindings: HashMap<String, Type> = HashMap::new();
                    if let Some(exp) = expected {
                        let pattern = Type::Generic(
                            name.clone(),
                            template.type_params.iter().map(|tp| Type::Struct(tp.clone())).collect(),
                        );
                        info.mono.unify_type(&pattern, exp, &template.type_params, &mut bindings);
                    }
                    for pass in 0..2 {
                        for (fname, fexpr) in fields {
                            if let Some(fd) = template.fields.iter().find(|f| f.name == *fname) {
                                if pass == 0 && (is_untyped_int_expr(fexpr) || is_untyped_float_expr(fexpr)) {
                                    continue;
                                }
                                if type_contains_param(&fd.ty, &template.type_params) {
                                    if template.type_params.iter().all(|tp| bindings.get(tp).is_some_and(|t| !type_has_unknown(t))) {
                                        break;
                                    }
                                    let f_hint = substitute_partial_type(&fd.ty, &bindings, &template.type_params);
                                    let hint_opt = if f_hint == Type::Unknown { None } else { Some(&f_hint) };
                                    let fty = probe_expr_type(fexpr, hint_opt, env, ctx, info);
                                    info.mono.unify_type(&fd.ty, &fty, &template.type_params, &mut bindings);
                                }
                            }
                        }
                    }
                    let mut out = Vec::with_capacity(template.type_params.len());
                    for tp in &template.type_params {
                        if let Some(t) = bindings.get(tp) {
                            out.push(resolve_concrete_generics(t, expr.line, ctx.func, diags, info));
                        } else {
                            err(diags, "type_mismatch", expr.line, ctx.func, format!("cannot infer type parameter `{tp}` for generic struct `{name}`"));
                            return (Type::Struct(name.clone()), 0);
                        }
                    }
                    out
                };
                if concrete_args.iter().any(type_has_unknown) {
                    err(diags, "type_mismatch", expr.line, ctx.func, format!("cannot infer concrete type arguments for `{name}`"));
                    return (Type::Struct(name.clone()), 0);
                }
                match info.mono.instantiate_struct(name, &concrete_args, &mut info.info.expr_types) {
                    Ok(mangled) => {
                        info.insert_struct_target(expr.id, mangled.clone());
                        mangled
                    }
                    Err(msg) => {
                        err(diags, "type_mismatch", expr.line, ctx.func, msg);
                        return (Type::Struct(name.clone()), 0);
                    }
                }
            } else {
                if !targs.is_empty() {
                    err(diags, "type_mismatch", expr.line, ctx.func, format!("struct `{name}` does not take type arguments"));
                }
                name.clone()
            };
            let Some(sd) = info.mono.concrete_structs.get(resolved_name.as_str()).cloned() else {
                err(diags, "unknown_struct", expr.line, ctx.func, format!("unknown struct `{resolved_name}`"));
                return (Type::Struct(resolved_name), 0);
            };
            check_opaque_access(&sd, expr.line, ctx, diags);
            let mut max_reg = 0;
            let inflight_mark = info.in_flight_linear.len();
            let mut seen_fields: HashSet<&str> = HashSet::new();
            for (fname, fexpr) in fields {
                if !seen_fields.insert(fname.as_str()) {
                    err(diags, "duplicate_field", fexpr.line, ctx.func, format!("duplicate field `{fname}` in struct `{resolved_name}`"));
                }
                let fdef = sd.fields.iter().find(|f| f.name == *fname);
                let hint = fdef.map(|d| &d.ty);
                let (fty, freg) = check_expr(fexpr, hint, env, ctx, diags, info);
                max_reg = max_reg.max(freg);
                if let Some(def) = fdef {
                    if fty != Type::Error && !def.ty.matches(&fty) {
                        err(diags, "type_mismatch", fexpr.line, ctx.func, format!("field `{fname}` expects {}, got {}", def.ty.display(), fty.display()));
                    }
                    refine_var_type(fexpr, &def.ty, env, info);
                    if !ctx.in_spec && is_linear(&fty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                        if let ExprKind::Var(v) = &fexpr.kind {
                            move_var_in_env(v, fexpr.line, true, env, ctx, diags);
                        }
                        info.in_flight_linear.push(ctx.loop_depth);
                    }
                } else {
                    err(diags, "unknown_field", fexpr.line, ctx.func, format!("struct `{resolved_name}` has no field `{fname}`"));
                }
            }
            info.in_flight_linear.truncate(inflight_mark);
            let missing: Vec<&str> = sd
                .fields
                .iter()
                .filter(|f| !seen_fields.contains(f.name.as_str()) && !sd.has_default_zero_field(&f.name))
                .map(|f| f.name.as_str())
                .collect();
            if !missing.is_empty() {
                err(
                    diags,
                    "missing_field",
                    expr.line,
                    ctx.func,
                    format!("struct `{resolved_name}` is missing field(s): {}", missing.join(", ")),
                );
            }
            (Type::Struct(resolved_name), max_reg)
        }
        ExprKind::Call(name, targs, args) => {
            #[inline(never)]
            #[allow(clippy::too_many_arguments)]
            fn check_call_inner(
                expr: &Expr,
                name: &String,
                targs: &[Type],
                args: &[CallArg],
                expected: Option<&Type>,
                env: &mut VarEnv,
                ctx: &CheckCtx,
                diags: &mut Vec<Diagnostic>,
                info: &mut CheckInfo,
            ) -> (Type, usize) {
            if let Some(resolved_name) = info.resolve_func_name(name, ctx) {
                if let Some(callee) = info.mono.concrete_funcs.get_arc(&resolved_name) {
                    if callee.extern_c.is_some() {
                        info.insert_call_target(expr.id, resolved_name);
                        return check_call_args_against_params(name, &callee, None, args, expr.id, expr.line, env, ctx, diags, info);
                    }
                }
            }
            let (exp_ok, exp_err) = match expected {
                Some(Type::Result(ok, er)) => (
                    if **ok == Type::Unknown { None } else { Some(ok.as_ref()) },
                    if **er == Type::Unknown { None } else { Some(er.as_ref()) },
                ),
                _ => (None, None),
            };
            if ctx.in_spec
                && matches!(
                    name.as_str(),
                    "map_add" | "consume" | "print" | "host_log" | "captured_output" | "signal_should_stop"
                        | "fs_open_write" | "fs_open_read" | "fs_open_rw" | "fs_pread" | "fs_pwrite"
                        | "fs_size" | "fs_read_bytes" | "fs_write_bytes" | "fs_write_i64_buf" | "fs_read_i64_buf"
                        | "fs_sync" | "fs_close" | "fs_remove" | "fs_mkdir_all" | "fs_list_dir" | "fs_is_dir" | "fs_stat_size"
                        | "fs_chmod" | "fs_create_private" | "fs_write_atomic"
                        | "env_get" | "rand_bytes" | "rand_u64" | "exec_run" | "exec_run_ex" | "exec_run_ctx" | "exec_spawn" | "exec_kill" | "proc_exec_kill" | "exec_wait"
                        | "tcp_listen" | "tcp_local_port" | "tcp_accept" | "tcp_connect" | "tcp_read" | "tcp_close" | "tcp_write" | "tcp_set_timeout"
                        | "http_respond" | "http_respond_bytes" | "http_respond_full" | "http_req_upgrade" | "http_listen" | "http_local_port"
                        | "ctx_with_cancel" | "ctx_with_timeout" | "ctx_cancel" | "ctx_is_done" | "ctx_err"
                        | "ctx_remaining_ms" | "sleep_ctx" | "chan_recv_ctx" | "chan_send_ctx"
                        | "http_request_ctx" | "http_request_ctx_bytes" | "tcp_connect_ctx" | "tcp_read_ctx" | "http_req_context"
                        | "http_next" | "http_listen_config" | "http_shutdown" | "http_dispatch_request" | "http_serve_start"
                        | "http_accept" | "http_accept_timeout" | "http_shards" | "http_close" | "http_stream_start" | "http_stream_start_keep_alive" | "http_stream_write" | "http_stream_write_bytes" | "http_stream_end" | "http_stream_finish"
                        | "http_get" | "http_post" | "http_request" | "http_request_timeout"
                        | "http_client_open" | "http_client_open_bytes" | "http_client_read" | "http_client_close"
                        | "http_req_body_bytes" | "http_req_body" | "http_req_method" | "http_req_path" | "http_req_query"
                        | "now_ms" | "sleep_ms" | "advance_clock" | "clock_us" | "runtime_stats"
                        | "arena_bytes" | "arena_pos" | "arena_resets" | "arena_heap_allocs"
                        | "sched_executed" | "sched_stolen" | "sched_workers" | "cpu_threads"
                        | "chan" | "chan_new" | "mutex_new" | "send" | "recv" | "parallel_map" | "parallel_sum" | "parallel_map_with"
                        | "fuzz_int" | "fuzz_slice"
                )
            {
                err(
                    diags,
                    "impure_contract",
                    expr.line,
                    ctx.func,
                    format!("cannot call effectful or mutating builtin `{name}` inside a contract or invariant"),
                );
            }
            match name.as_str() {
                "bytes_view" | "str_view" => {
                    let (owner, view) = if name == "bytes_view" {
                        (Type::List(Box::new(Type::U8)), Type::BytesView)
                    } else {
                        (Type::Str, Type::StrView)
                    };
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}` expects one backing value"));
                        return (view, 0);
                    }
                    let arg = &args[0];
                    let (actual, region) = check_expr(&arg.expr, Some(&owner), env, ctx, diags, info);
                    if !owner.matches(&actual) || arg.is_mut || arg.is_move {
                        err(diags, "type_mismatch", expr.line, ctx.func, format!("`{name}` expects {}, got {}", owner.display(), actual.display()));
                    } else if root_var_name(&arg.expr).is_none()
                        && !(view == Type::StrView && matches!(arg.expr.kind, ExprKind::Str(_) | ExprKind::RawStr(..)))
                    {
                        err(diags, "view_temporary", expr.line, ctx.func, "a view requires an addressable owner or string literal");
                    }
                    return (view, region);
                }
                "Ok" => {
                    if args.is_empty() {
                        return (Type::Result(Box::new(Type::Void), Box::new(exp_err.cloned().unwrap_or(Type::Unknown))), 0);
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`Ok` expects 0 or 1 argument, got {}", args.len()));
                        return (Type::Result(Box::new(Type::Unknown), Box::new(Type::Unknown)), 0);
                    }
                    if matches!(&args[0].expr.kind, ExprKind::Var(v) if v == "void") && !env.contains_key("void") {
                        err(diags, "invalid_void_ok", args[0].expr.line, ctx.func, "`void` is a type, not a value; use `Ok()` for `Result<void, E>`");
                        return (Type::Result(Box::new(Type::Void), Box::new(exp_err.cloned().unwrap_or(Type::Unknown))), 0);
                    }
                    let (aty, areg) = check_expr(&args[0].expr, exp_ok, env, ctx, diags, info);
                    if !ctx.in_spec && is_linear(&aty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                        if let ExprKind::Var(v) = &args[0].expr.kind {
                            move_var_in_env(v, args[0].expr.line, true, env, ctx, diags);
                        }
                    }
                    return (Type::Result(Box::new(aty), Box::new(exp_err.cloned().unwrap_or(Type::Unknown))), areg);
                }
                "Err" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`Err` expects 1 argument, got {}", args.len()));
                        return (Type::Result(Box::new(Type::Unknown), Box::new(Type::Unknown)), 0);
                    }
                    let (aty, areg) = check_expr(&args[0].expr, exp_err, env, ctx, diags, info);
                    if !ctx.in_spec && is_linear(&aty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                        if let ExprKind::Var(v) = &args[0].expr.kind {
                            move_var_in_env(v, args[0].expr.line, true, env, ctx, diags);
                        }
                    }
                    return (Type::Result(Box::new(exp_ok.cloned().unwrap_or(Type::Unknown)), Box::new(aty)), areg);
                }
                "Some" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`Some` expects 1 argument, got {}", args.len()));
                        return (Type::Option(Box::new(Type::Unknown)), 0);
                    }
                    let exp_inner = match expected {
                        Some(Type::Option(t)) if **t != Type::Unknown => Some(t.as_ref()),
                        _ => None,
                    };
                    let (aty, areg) = check_expr(&args[0].expr, exp_inner, env, ctx, diags, info);
                    if !ctx.in_spec && is_linear(&aty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                        if let ExprKind::Var(v) = &args[0].expr.kind {
                            move_var_in_env(v, args[0].expr.line, true, env, ctx, diags);
                        }
                    }
                    return (Type::Option(Box::new(aty)), areg);
                }
                "sqrt" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`sqrt(x)` expects 1 argument");
                        return (Type::F64, 0);
                    }
                    let hint = expected.filter(|t| t.is_float()).or(Some(&Type::F64));
                    let (t, _) = check_expr(&args[0].expr, hint, env, ctx, diags, info);
                    if !t.is_float() && t != Type::Unknown {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`sqrt` expects f32 or f64, got {}", t.display()));
                    }
                    return (if t == Type::F32 { Type::F32 } else { Type::F64 }, 0);
                }
                "sin" | "cos" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}(x)` expects 1 argument"));
                        return (Type::F64, 0);
                    }
                    let (t, _) = check_expr(&args[0].expr, Some(&Type::F64), env, ctx, diags, info);
                    if !t.matches(&Type::F64) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`{name}` expects f64, got {}", t.display()));
                    }
                    return (Type::F64, 0);
                }
                "clamp" => {
                    if args.len() != 3 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`clamp(x, lo, hi)` expects 3 arguments");
                        return (Type::I64, 0);
                    }
                    let (t0, t1, t2) = if let Some(exp) = expected.filter(|t| t.is_numeric()) {
                        let (t0, _) = check_expr(&args[0].expr, Some(exp), env, ctx, diags, info);
                        let (t1, _) = check_expr(&args[1].expr, Some(exp), env, ctx, diags, info);
                        let (t2, _) = check_expr(&args[2].expr, Some(exp), env, ctx, diags, info);
                        (t0, t1, t2)
                    } else {
                        let anchor = args
                            .iter()
                            .position(|a| !is_untyped_int_expr(&a.expr) && !is_untyped_float_expr(&a.expr))
                            .unwrap_or(0);
                        let (anchor_ty, _) = check_expr(&args[anchor].expr, None, env, ctx, diags, info);
                        let hint = if anchor_ty.is_numeric() { Some(&anchor_ty) } else { None };
                        let mut ts = [Type::Unknown, Type::Unknown, Type::Unknown];
                        ts[anchor] = anchor_ty.clone();
                        for i in 0..3 {
                            if i != anchor {
                                let (ti, _) = check_expr(&args[i].expr, hint, env, ctx, diags, info);
                                ts[i] = ti;
                            }
                        }
                        let [t0, t1, t2] = ts;
                        (t0, t1, t2)
                    };
                    let ok = (t0.is_numeric() || t0 == Type::Unknown)
                        && (t1.is_numeric() || t1 == Type::Unknown)
                        && (t2.is_numeric() || t2 == Type::Unknown)
                        && t0.matches(&t1)
                        && t0.matches(&t2)
                        && t1.matches(&t2);
                    if !ok {
                        err(
                            diags,
                            "type_mismatch",
                            expr.line,
                            ctx.func,
                            format!("`clamp` expects matching numeric types, got {}, {}, and {}", t0.display(), t1.display(), t2.display()),
                        );
                    }
                    let out = if t0.is_numeric() { t0 } else if t1.is_numeric() { t1 } else if t2.is_numeric() { t2 } else { Type::I64 };
                    return (out, 0);
                }
                "abs" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`abs(x)` expects 1 argument");
                        return (Type::I64, 0);
                    }
                    let (t, _) = check_expr(&args[0].expr, expected, env, ctx, diags, info);
                    if !(t.is_signed_int() || t.is_float() || t == Type::Unknown) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`abs` expects signed int or float, got {}", t.display()));
                    }
                    return (if t.is_numeric() { t } else { Type::I64 }, 0);
                }
                "fma" => {
                    if args.len() != 3 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`fma(a, b, c)` expects 3 arguments");
                        return (Type::F64, 0);
                    }
                    let fma_ok = |t: &Type| {
                        matches!(t, Type::F32 | Type::F64 | Type::Unknown)
                            || matches!(t, Type::Simd(SimdKind::F32x4) | Type::Simd(SimdKind::F32x8) | Type::Simd(SimdKind::F64x2))
                    };
                    let scalar = |t: &Type| matches!(t, Type::F32 | Type::F64);
                    let (lt, _) = check_expr(&args[0].expr, None, env, ctx, diags, info);
                    let hint = if lt.is_float() { Some(&lt) } else { None };
                    let (rt, _) = check_expr(&args[1].expr, hint, env, ctx, diags, info);
                    let ch = if lt.is_float() { Some(&lt) } else if rt.is_float() { Some(&rt) } else { None };
                    let (ct, _) = check_expr(&args[2].expr, ch, env, ctx, diags, info);
                    let scalar_ok = scalar(&lt) && scalar(&rt) && scalar(&ct) && lt.matches(&rt) && lt.matches(&ct);
                    let simd_ok = matches!(lt, Type::Simd(SimdKind::F32x4) | Type::Simd(SimdKind::F32x8) | Type::Simd(SimdKind::F64x2))
                        && lt.matches(&rt)
                        && lt.matches(&ct);
                    if !scalar_ok && !simd_ok {
                        err(diags, "type_mismatch", expr.line, ctx.func, format!("`fma` expects matching f32, f64, f32x4, f32x8, or f64x2 arguments, got {}, {}, and {}", lt.display(), rt.display(), ct.display()));
                    }
                    let out = if lt == Type::Unknown { rt } else { lt };
                    return (if fma_ok(&out) { out } else { Type::F64 }, 0);
                }
                "abs_f64" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`abs_f64(x)` expects 1 argument");
                        return (Type::F64, 0);
                    }
                    let (t, _) = check_expr(&args[0].expr, Some(&Type::F64), env, ctx, diags, info);
                    if !t.matches(&Type::F64) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`abs_f64` expects f64, got {}", t.display()));
                    }
                    return (Type::F64, 0);
                }
                "min_f64" | "max_f64" => {
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}(a, b)` expects 2 arguments"));
                        return (Type::F64, 0);
                    }
                    for a in args {
                        let (t, _) = check_expr(&a.expr, Some(&Type::F64), env, ctx, diags, info);
                        if !t.matches(&Type::F64) {
                            err(diags, "type_mismatch", a.expr.line, ctx.func, format!("`{name}` expects f64, got {}", t.display()));
                        }
                    }
                    return (Type::F64, 0);
                }
                "wrapping_add" | "wrapping_sub" | "wrapping_mul" => {
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}(a, b)` expects 2 arguments"));
                        return (Type::I64, 0);
                    }
                    let is_wrap_ty = |t: &Type| matches!(t, Type::I32 | Type::I64 | Type::U32 | Type::U64 | Type::U8);
                    let (lt, rt) = if let Some(exp) = expected.filter(|t| is_wrap_ty(t)) {
                        let (lt, _) = check_expr(&args[0].expr, Some(exp), env, ctx, diags, info);
                        let (rt, _) = check_expr(&args[1].expr, Some(exp), env, ctx, diags, info);
                        (lt, rt)
                    } else if is_untyped_int_expr(&args[0].expr) && !is_untyped_int_expr(&args[1].expr) {
                        let (rt, _) = check_expr(&args[1].expr, None, env, ctx, diags, info);
                        let lh = if is_wrap_ty(&rt) { Some(&rt) } else { None };
                        let (lt, _) = check_expr(&args[0].expr, lh, env, ctx, diags, info);
                        (lt, rt)
                    } else {
                        let (lt, _) = check_expr(&args[0].expr, None, env, ctx, diags, info);
                        let rh = if is_wrap_ty(&lt) { Some(&lt) } else { None };
                        let (rt, _) = check_expr(&args[1].expr, rh, env, ctx, diags, info);
                        (lt, rt)
                    };
                    let ok = (is_wrap_ty(&lt) || lt == Type::Unknown)
                        && (is_wrap_ty(&rt) || rt == Type::Unknown)
                        && lt.matches(&rt);
                    if !ok {
                        err(
                            diags,
                            "type_mismatch",
                            expr.line,
                            ctx.func,
                            format!("`{name}` expects matching i32, i64, u32, u64, or u8 arguments, got {} and {}", lt.display(), rt.display()),
                        );
                    }
                    let out = if lt == Type::Unknown { rt } else { lt };
                    return (if is_wrap_ty(&out) { out } else { Type::I64 }, 0);
                }
                "min" | "max" => {
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}(a, b)` expects 2 arguments"));
                        return (Type::I64, 0);
                    }
                    let (lt, rt) = if let Some(exp) = expected.filter(|t| t.is_numeric()) {
                        let (lt, _) = check_expr(&args[0].expr, Some(exp), env, ctx, diags, info);
                        let (rt, _) = check_expr(&args[1].expr, Some(exp), env, ctx, diags, info);
                        (lt, rt)
                    } else if is_untyped_int_expr(&args[0].expr) && !is_untyped_int_expr(&args[1].expr) {
                        let (rt, _) = check_expr(&args[1].expr, None, env, ctx, diags, info);
                        let lh = if rt.is_int() { Some(&rt) } else { None };
                        let (lt, _) = check_expr(&args[0].expr, lh, env, ctx, diags, info);
                        (lt, rt)
                    } else {
                        let (lt, _) = check_expr(&args[0].expr, None, env, ctx, diags, info);
                        let rh = if lt.is_numeric() { Some(&lt) } else { None };
                        let (rt, _) = check_expr(&args[1].expr, rh, env, ctx, diags, info);
                        (lt, rt)
                    };
                    let ok = (lt.is_numeric() || lt == Type::Unknown)
                        && (rt.is_numeric() || rt == Type::Unknown)
                        && lt.matches(&rt);
                    if !ok {
                        err(diags, "type_mismatch", expr.line, ctx.func, format!("`{name}` expects matching numeric types, got {} and {}", lt.display(), rt.display()));
                    }
                    let out = if lt == Type::Unknown { rt } else { lt };
                    return (if out.is_numeric() { out } else { Type::I64 }, 0);
                }
                "i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64" | "f32" | "f64" => {
                    let target = match name.as_str() {
                        "i8" => Type::I8,
                        "i16" => Type::I16,
                        "i32" => Type::I32,
                        "i64" => Type::I64,
                        "u8" => Type::U8,
                        "u16" => Type::U16,
                        "u32" => Type::U32,
                        "u64" => Type::U64,
                        "f32" => Type::F32,
                        _ => Type::F64,
                    };
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}(x)` expects 1 argument"));
                    } else {
                        let hint = if (target.is_int() && is_untyped_int_expr(&args[0].expr))
                            || (target.is_float() && is_untyped_float_expr(&args[0].expr))
                        {
                            Some(&target)
                        } else {
                            None
                        };
                        let (t, _) = check_expr(&args[0].expr, hint, env, ctx, diags, info);
                        if !t.is_numeric() && t != Type::Unknown {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`{name}` expects a numeric value, got {}", t.display()));
                        }
                    }
                    return (target, 0);
                }
                "map_new" => {
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`map_new()` takes 0 arguments");
                    }
                    let out = match expected {
                        Some(Type::Map(k, v)) => Type::Map(k.clone(), v.clone()),
                        _ => Type::Map(Box::new(Type::Unknown), Box::new(Type::Unknown)),
                    };
                    return (out, 0);
                }
                "f32_from_bits" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`f32_from_bits(bits)` expects 1 argument");
                    } else {
                        let (t, _) = check_expr(&args[0].expr, Some(&Type::U32), env, ctx, diags, info);
                        if !t.matches(&Type::U32) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`f32_from_bits` expects u32, got {}", t.display()));
                        }
                    }
                    return (Type::F32, 0);
                }
                "f64_from_bits" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`f64_from_bits(bits)` expects 1 argument");
                    } else {
                        let (t, _) = check_expr(&args[0].expr, Some(&Type::U64), env, ctx, diags, info);
                        if !t.matches(&Type::U64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`f64_from_bits` expects u64, got {}", t.display()));
                        }
                    }
                    return (Type::F64, 0);
                }
                "to_str" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`to_str(x)` expects 1 argument");
                    } else {
                        let (t, _) = check_expr(&args[0].expr, None, env, ctx, diags, info);
                        check_temp_linear_borrow(&args[0].expr, &t, env, ctx, diags, info, "`to_str` call");
                        check_opaque_display(&t, args[0].expr.line, ctx, diags, info);
                        if t == Type::Void {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, "`to_str` cannot convert void");
                        }
                    }
                    return (Type::Str, 0);
                }
                "black_box" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`black_box(x)` expects 1 argument");
                        return (Type::I64, 0);
                    }
                    let (t, _) = check_expr(&args[0].expr, expected, env, ctx, diags, info);
                    if !t.is_numeric() && t != Type::Unknown {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`black_box` expects numeric value, got {}", t.display()));
                    }
                    return (if t.is_numeric() { t } else { Type::I64 }, 0);
                }
                "str_eq" | "str_starts_with" => {
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}` expects 2 arguments"));
                    } else {
                        for a in args {
                            let (t, _) = check_expr(&a.expr, Some(&Type::Str), env, ctx, diags, info);
                            if !t.matches(&Type::Str) {
                                err(diags, "type_mismatch", a.expr.line, ctx.func, format!("`{name}` expects str, got {}", t.display()));
                            }
                        }
                    }
                    return (Type::Bool, 0);
                }
                "str_len" | "parse_i64" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}` expects 1 argument"));
                    } else {
                        let (t, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`{name}` expects str, got {}", t.display()));
                        }
                    }
                    return (Type::I64, 0);
                }
                "str_byte_at" => {
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`str_byte_at(s, i)` expects 2 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`str_byte_at` expects str, got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t1.is_int() && t1 != Type::Unknown {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`str_byte_at` index expects integer, got {}", t1.display()));
                        }
                    }
                    return (Type::I64, 0);
                }
                "str_find_byte" => {
                    if args.len() != 3 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`str_find_byte(s, byte, start)` expects 3 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`str_find_byte` expects str, got {}", t0.display()));
                        }
                        for a in &args[1..] {
                            let (t, _) = check_expr(&a.expr, Some(&Type::I64), env, ctx, diags, info);
                            if !t.is_int() && t != Type::Unknown {
                                err(diags, "type_mismatch", a.expr.line, ctx.func, format!("`str_find_byte` expects integer, got {}", t.display()));
                            }
                        }
                    }
                    return (Type::I64, 0);
                }
                "fmt_f64" => {
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`fmt_f64(x, decimals)` expects 2 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::F64), env, ctx, diags, info);
                        if !t0.is_float() && t0 != Type::Unknown {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`fmt_f64` expects float, got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t1.is_int() && t1 != Type::Unknown {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`fmt_f64` decimals expects integer, got {}", t1.display()));
                        }
                    }
                    return (Type::Str, 0);
                }
                "map_add" => {
                    if args.len() != 3 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`map_add(m, k, delta)` expects 3 arguments");
                    } else {
                        let (tm, _) = check_expr(&args[0].expr, None, env, ctx, diags, info);
                        if let Type::Map(kty, vty) = tm {
                            let kh = if *kty == Type::Unknown { None } else { Some(kty.as_ref()) };
                            let vh = if *vty == Type::Unknown { Some(&Type::I64) } else { Some(vty.as_ref()) };
                            let (kt, _) = check_expr(&args[1].expr, kh, env, ctx, diags, info);
                            let (vt, _) = check_expr(&args[2].expr, vh, env, ctx, diags, info);
                            if !kt.is_map_key() || !kty.matches(&kt) {
                                err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`map_add` key expects {}, got {}", kty.display(), kt.display()));
                            }
                            if !vt.is_int() && vt != Type::Unknown {
                                err(diags, "type_mismatch", args[2].expr.line, ctx.func, format!("`map_add` delta expects integer, got {}", vt.display()));
                            }
                            if !vty.matches(&vt) {
                                err(diags, "type_mismatch", args[2].expr.line, ctx.func, format!("`map_add` value expects {}, got {}", vty.display(), vt.display()));
                            }
                        } else if tm != Type::Unknown {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`map_add` expects Map, got {}", tm.display()));
                        }
                    }
                    return (Type::Void, 0);
                }
                "fs_open_write" | "fs_open_read" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "fs", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, format!("`{name}` requires `needs {{ fs }}` on enclosing function"));
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}(path)` expects 1 argument"));
                    } else {
                        let (t, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`{name}` path expects str, got {}", t.display()));
                        }
                    }
                    return (Type::File, 0);
                }
                "fs_open_rw" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "fs", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`fs_open_rw` requires `needs { fs }` on enclosing function");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`fs_open_rw(path)` expects 1 argument");
                    } else {
                        let (t, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`fs_open_rw` path expects str, got {}", t.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::File), Box::new(Type::Str)), 0);
                }
                "fs_pread" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "fs", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`fs_pread` requires `needs { fs }` on enclosing function");
                    }
                    if args.len() != 3 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`fs_pread(file, offset, len)` expects 3 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::File), env, ctx, diags, info);
                        if !t0.matches(&Type::File) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`fs_pread` file expects File, got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t1.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`fs_pread` offset expects i64, got {}", t1.display()));
                        }
                        let (t2, _) = check_expr(&args[2].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t2.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[2].expr.line, ctx.func, format!("`fs_pread` length expects i64, got {}", t2.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::List(Box::new(Type::U8))), Box::new(Type::Str)), 0);
                }
                "fs_pwrite" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "fs", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`fs_pwrite` requires `needs { fs }` on enclosing function");
                    }
                    if args.len() != 3 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`fs_pwrite(file, offset, data)` expects 3 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::File), env, ctx, diags, info);
                        if !t0.matches(&Type::File) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`fs_pwrite` file expects File, got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t1.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`fs_pwrite` offset expects i64, got {}", t1.display()));
                        }
                        let expected_buf = Type::List(Box::new(Type::U8));
                        let (t2, _) = check_expr(&args[2].expr, Some(&expected_buf), env, ctx, diags, info);
                        if !t2.matches(&expected_buf) {
                            err(diags, "type_mismatch", args[2].expr.line, ctx.func, format!("`fs_pwrite` data expects [u8], got {}", t2.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::I64), Box::new(Type::Str)), 0);
                }
                "fs_size" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "fs", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`fs_size` requires `needs { fs }` on enclosing function");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`fs_size(file)` expects 1 argument");
                    } else {
                        let (t, _) = check_expr(&args[0].expr, Some(&Type::File), env, ctx, diags, info);
                        if !t.matches(&Type::File) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`fs_size` expects File, got {}", t.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::I64), Box::new(Type::Str)), 0);
                }
                "fs_read_bytes" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "fs", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`fs_read_bytes` requires `needs { fs }` on enclosing function");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`fs_read_bytes(path)` expects 1 argument");
                    } else {
                        let (t, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`fs_read_bytes` path expects str, got {}", t.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::List(Box::new(Type::U8))), Box::new(Type::Str)), 0);
                }
                "fs_write_bytes" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "fs", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`fs_write_bytes` requires `needs { fs }` on enclosing function");
                    }
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`fs_write_bytes(path, data)` expects 2 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`fs_write_bytes` path expects str, got {}", t0.display()));
                        }
                        let expected_buf = Type::List(Box::new(Type::U8));
                        let (t1, _) = check_expr(&args[1].expr, Some(&expected_buf), env, ctx, diags, info);
                        if !t1.matches(&expected_buf) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`fs_write_bytes` data expects [u8], got {}", t1.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::I64), Box::new(Type::Str)), 0);
                }
                "env_get" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "env", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`env_get` requires `needs { env }` on enclosing function");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`env_get(key)` expects 1 argument");
                    } else {
                        let (t, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`env_get` key expects str, got {}", t.display()));
                        }
                    }
                    return (Type::Option(Box::new(Type::Str)), 0);
                }
                "str_to_bytes" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`str_to_bytes(s)` expects 1 argument");
                    } else {
                        let (t, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`str_to_bytes` expects str, got {}", t.display()));
                        }
                    }
                    return (Type::List(Box::new(Type::U8)), 0);
                }
                "fs_write_i64_buf" | "fs_read_i64_buf" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "fs", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, format!("`{name}` requires `needs {{ fs }}` on enclosing function"));
                    }
                    if args.len() != 3 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}(file, buf, count)` expects 3 arguments"));
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::File), env, ctx, diags, info);
                        if !t0.matches(&Type::File) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`{name}` file expects File, got {}", t0.display()));
                        }
                        let expected_buf = Type::List(Box::new(Type::I64));
                        let (t1, _) = check_expr(&args[1].expr, Some(&expected_buf), env, ctx, diags, info);
                        if !t1.matches(&expected_buf) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`{name}` buffer expects [i64], got {}", t1.display()));
                        }
                        let (t2, _) = check_expr(&args[2].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t2.is_int() && t2 != Type::Unknown {
                            err(diags, "type_mismatch", args[2].expr.line, ctx.func, format!("`{name}` count expects integer, got {}", t2.display()));
                        }
                    }
                    return (Type::I64, 0);
                }
                "fs_sync" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "fs", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`fs_sync` requires `needs { fs }` on enclosing function");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`fs_sync(file)` expects 1 argument");
                    } else {
                        let (t, _) = check_expr(&args[0].expr, Some(&Type::File), env, ctx, diags, info);
                        if !t.matches(&Type::File) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`fs_sync` expects File, got {}", t.display()));
                        }
                    }
                    return (Type::I64, 0);
                }
                "fs_close" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "fs", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`fs_close` requires `needs { fs }` on enclosing function");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`fs_close(file)` expects 1 argument");
                    } else {
                        let (t, _) = check_expr(&args[0].expr, Some(&Type::File), env, ctx, diags, info);
                        if !t.matches(&Type::File) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`fs_close` expects File, got {}", t.display()));
                        }
                    }
                    return (Type::Void, 0);
                }
                "fs_remove" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "fs", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`fs_remove` requires `needs { fs }` on enclosing function");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`fs_remove(path)` expects 1 argument");
                    } else {
                        let (t, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`fs_remove` expects str, got {}", t.display()));
                        }
                    }
                    return (Type::I64, 0);
                }
                "str_find" => {
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`str_find(s, needle)` expects 2 arguments");
                    } else {
                        for a in args {
                            let (t, _) = check_expr(&a.expr, Some(&Type::Str), env, ctx, diags, info);
                            if !t.matches(&Type::Str) {
                                err(diags, "type_mismatch", a.expr.line, ctx.func, format!("`str_find` expects str, got {}", t.display()));
                            }
                        }
                    }
                    return (Type::I64, 0);
                }
                "str_concat" => {
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`str_concat(a, b)` expects 2 arguments");
                    } else {
                        for a in args {
                            let (t, _) = check_expr(&a.expr, Some(&Type::Str), env, ctx, diags, info);
                            if !t.matches(&Type::Str) {
                                err(diags, "type_mismatch", a.expr.line, ctx.func, format!("`str_concat` expects str, got {}", t.display()));
                            }
                        }
                    }
                    return (Type::Str, 0);
                }
                "str_slice" => {
                    if args.len() != 3 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`str_slice(s, start, end)` expects 3 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`str_slice` expects str, got {}", t0.display()));
                        }
                        for a in &args[1..] {
                            let (t, _) = check_expr(&a.expr, Some(&Type::I64), env, ctx, diags, info);
                            if !t.matches(&Type::I64) {
                                err(diags, "type_mismatch", a.expr.line, ctx.func, format!("`str_slice` bound expects i64, got {}", t.display()));
                            }
                        }
                    }
                    return (Type::Str, 0);
                }
                "str_trim" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`str_trim(s)` expects 1 argument");
                    } else {
                        let (t, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`str_trim` expects str, got {}", t.display()));
                        }
                    }
                    return (Type::Str, 0);
                }
                "int_to_str" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`int_to_str(n)` expects 1 argument");
                    } else {
                        let (t, _) = check_expr(&args[0].expr, None, env, ctx, diags, info);
                        if !t.is_int() && t != Type::Unknown {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`int_to_str` expects integer, got {}", t.display()));
                        }
                    }
                    return (Type::Str, 0);
                }
                "tcp_listen" | "tcp_local_port" | "tcp_accept" | "tcp_close" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, format!("`{name}` requires `needs {{ net }}` on enclosing function"));
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}` expects 1 argument"));
                    } else {
                        let (t, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`{name}` expects i64, got {}", t.display()));
                        }
                    }
                    return (
                        match name.as_str() {
                            "tcp_close" => Type::Void,
                            "tcp_local_port" => Type::Result(Box::new(Type::I64), Box::new(Type::Str)),
                            _ => Type::I64,
                        },
                        0,
                    );
                }
                "tcp_connect" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`tcp_connect` requires `needs { net }` on enclosing function");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`tcp_connect(addr)` expects 1 argument");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`tcp_connect` addr expects str, got {}", t0.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::I64), Box::new(Type::Str)), 0);
                }
                "tcp_read" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`tcp_read` requires `needs { net }` on enclosing function");
                    }
                    if args.len() == 1 {
                        let (t, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`tcp_read` conn expects i64, got {}", t.display()));
                        }
                        return (Type::Str, 0);
                    }
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`tcp_read(conn, max_bytes)` expects 2 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t0.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`tcp_read` conn expects i64, got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t1.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`tcp_read` max_bytes expects i64, got {}", t1.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::List(Box::new(Type::U8))), Box::new(Type::Str)), 0);
                }
                "tcp_write" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`tcp_write` requires `needs { net }` on enclosing function");
                    }
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`tcp_write(conn, data)` expects 2 arguments");
                        return (Type::Result(Box::new(Type::I64), Box::new(Type::Str)), 0);
                    }
                    let (t0, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                    if !t0.matches(&Type::I64) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`tcp_write` conn expects i64, got {}", t0.display()));
                    }
                    let u8_list_ty = Type::List(Box::new(Type::U8));
                    let hint = if matches!(args[1].expr.kind, ExprKind::ListLit(_, _)) {
                        Some(&u8_list_ty)
                    } else {
                        None
                    };
                    let (t1, _) = check_expr(&args[1].expr, hint, env, ctx, diags, info);
                    if t1 == Type::Str {
                        return (Type::I64, 0);
                    }
                    if !t1.matches(&u8_list_ty) {
                        err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`tcp_write` data expects [u8], got {}", t1.display()));
                    }
                    return (Type::Result(Box::new(Type::I64), Box::new(Type::Str)), 0);
                }
                "tcp_set_timeout" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`tcp_set_timeout` requires `needs { net }` on enclosing function");
                    }
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`tcp_set_timeout(conn, ms)` expects 2 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t0.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`tcp_set_timeout` conn expects i64, got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t1.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`tcp_set_timeout` ms expects i64, got {}", t1.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::Bool), Box::new(Type::Str)), 0);
                }
                "http_respond" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`http_respond` requires `needs { net }` on enclosing function");
                    }
                    if args.len() == 3 {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t0.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`http_respond` conn expects i64, got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t1.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`http_respond` status expects i64, got {}", t1.display()));
                        }
                        let (t2, _) = check_expr(&args[2].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t2.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[2].expr.line, ctx.func, format!("`http_respond` body expects str, got {}", t2.display()));
                        }
                        return (Type::Void, 0);
                    }
                    if args.len() != 4 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`http_respond(conn, status, content_type, body)` expects 4 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t0.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`http_respond` conn expects i64, got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t1.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`http_respond` status expects i64, got {}", t1.display()));
                        }
                        let (t2, _) = check_expr(&args[2].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t2.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[2].expr.line, ctx.func, format!("`http_respond` content_type expects str, got {}", t2.display()));
                        }
                        let (t3, _) = check_expr(&args[3].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t3.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[3].expr.line, ctx.func, format!("`http_respond` body expects str, got {}", t3.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::I64), Box::new(Type::Str)), 0);
                }
                "http_respond_bytes" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`http_respond_bytes` requires `needs { net }` on enclosing function");
                    }
                    if args.len() != 4 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`http_respond_bytes(conn, status, content_type, body)` expects 4 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t0.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`http_respond_bytes` conn expects i64, got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t1.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`http_respond_bytes` status expects i64, got {}", t1.display()));
                        }
                        let (t2, _) = check_expr(&args[2].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t2.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[2].expr.line, ctx.func, format!("`http_respond_bytes` content_type expects str, got {}", t2.display()));
                        }
                        let expected_buf = Type::List(Box::new(Type::U8));
                        let (t3, _) = check_expr(&args[3].expr, Some(&expected_buf), env, ctx, diags, info);
                        if !t3.matches(&expected_buf) {
                            err(diags, "type_mismatch", args[3].expr.line, ctx.func, format!("`http_respond_bytes` body expects [u8], got {}", t3.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::I64), Box::new(Type::Str)), 0);
                }
                "http_respond_full" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`http_respond_full` requires `needs { net }` on enclosing function");
                    }
                    if args.len() != 4 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`http_respond_full(conn, status, headers, body)` expects 4 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t0.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`http_respond_full` conn expects i64, got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t1.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`http_respond_full` status expects i64, got {}", t1.display()));
                        }
                        let hdr_map_ty = Type::Map(Box::new(Type::Str), Box::new(Type::Str));
                        let (t2, _) = check_expr(&args[2].expr, Some(&hdr_map_ty), env, ctx, diags, info);
                        if !t2.matches(&hdr_map_ty) {
                            err(diags, "type_mismatch", args[2].expr.line, ctx.func, format!("`http_respond_full` headers expects Map<str, str>, got {}", t2.display()));
                        }
                        let expected_buf = Type::List(Box::new(Type::U8));
                        let (t3, _) = check_expr(&args[3].expr, Some(&expected_buf), env, ctx, diags, info);
                        if !t3.matches(&expected_buf) {
                            err(diags, "type_mismatch", args[3].expr.line, ctx.func, format!("`http_respond_full` body expects [u8], got {}", t3.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::I64), Box::new(Type::Str)), 0);
                }
                "http_req_upgrade" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`http_req_upgrade` requires `needs { net }` on enclosing function");
                    }
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`http_req_upgrade(conn, headers)` expects 2 arguments");
                    } else {
                        let (conn, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !conn.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`http_req_upgrade` conn expects i64, got {}", conn.display()));
                        }
                        let expected = Type::Map(Box::new(Type::Str), Box::new(Type::Str));
                        let (headers, _) = check_expr(&args[1].expr, Some(&expected), env, ctx, diags, info);
                        if !headers.matches(&expected) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`http_req_upgrade` headers expects Map<str, str>, got {}", headers.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::I64), Box::new(Type::Str)), 0);
                }
                "http_stream_start" | "http_stream_start_keep_alive" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`http_stream_start` requires `needs { net }` on enclosing function");
                    }
                    if args.len() != 3 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`http_stream_start(conn, status, content_type)` expects 3 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t0.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`http_stream_start` conn expects i64, got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t1.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`http_stream_start` status expects i64, got {}", t1.display()));
                        }
                        let (t2, _) = check_expr(&args[2].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t2.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[2].expr.line, ctx.func, format!("`http_stream_start` content_type expects str, got {}", t2.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::Bool), Box::new(Type::Str)), 0);
                }
                "http_stream_write" | "http_stream_write_bytes" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, format!("`{name}` requires `needs {{ net }}` on enclosing function"));
                    }
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}(conn, chunk)` expects 2 arguments"));
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t0.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`{name}` conn expects i64, got {}", t0.display()));
                        }
                        let expected = if name == "http_stream_write_bytes" { Type::List(Box::new(Type::U8)) } else { Type::Str };
                        let (t1, _) = check_expr(&args[1].expr, Some(&expected), env, ctx, diags, info);
                        if !t1.matches(&expected) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`{name}` chunk expects {}, got {}", expected.display(), t1.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::I64), Box::new(Type::Str)), 0);
                }
                "http_stream_end" | "http_stream_finish" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, format!("`{name}` requires `needs {{ net }}` on enclosing function"));
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}(conn)` expects 1 argument"));
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t0.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`{name}` conn expects i64, got {}", t0.display()));
                        }
                    }
                    return (Type::Void, 0);
                }
                "http_listen" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`http_listen` requires `needs { net }` on enclosing function");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`http_listen(addr)` expects 1 argument");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`http_listen` addr expects str, got {}", t0.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::I64), Box::new(Type::Str)), 0);
                }
                "http_local_port" | "http_accept" | "http_next" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, format!("`{name}` requires `needs {{ net }}` on enclosing function"));
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}(srv)` expects 1 argument"));
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t0.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`{name}` srv expects i64, got {}", t0.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::I64), Box::new(Type::Str)), 0);
                }
                "ctx_background" | "ctx_with_cancel" | "ctx_with_timeout" | "ctx_cancel" | "ctx_is_done"
                | "ctx_err" | "ctx_remaining_ms" | "sleep_ctx" | "http_request_ctx" | "http_request_ctx_bytes" | "tcp_connect_ctx"
                | "tcp_read_ctx" | "http_req_context" | "chan_recv_ctx" | "chan_send_ctx" | "exec_run_ctx" | "proc_exec_kill" => {
                    let map = || Type::Map(Box::new(Type::Str), Box::new(Type::Str));
                    let result = |ok| Type::Result(Box::new(ok), Box::new(Type::Str));
                    let (params, ret, caps): (Vec<Type>, Type, &[&str]) = match name.as_str() {
                        "ctx_background" => (vec![], Type::Context, &[]),
                        "ctx_with_cancel" => (vec![Type::Context], Type::Context, &["async"]),
                        "ctx_with_timeout" => (vec![Type::Context, Type::I64], Type::Context, &["async", "clock"]),
                        "ctx_cancel" => (vec![Type::Context], Type::Void, &["async"]),
                        "ctx_is_done" => (vec![Type::Context], Type::Bool, &["async"]),
                        "ctx_err" => (vec![Type::Context], Type::Option(Box::new(Type::Str)), &["async"]),
                        "ctx_remaining_ms" => (vec![Type::Context], Type::I64, &["async", "clock"]),
                        "sleep_ctx" => (vec![Type::Context, Type::I64], result(Type::Bool), &["async", "clock"]),
                        "http_request_ctx" | "http_request_ctx_bytes" => {
                            let body = if name == "http_request_ctx_bytes" { Type::List(Box::new(Type::U8)) } else { Type::Str };
                            (vec![Type::Context, Type::Str, Type::Str, map(), body.clone()],
                                result(Type::Tuple(vec![Type::I64, map(), body])), &["async", "net"])
                        }
                        "exec_run_ctx" => (vec![Type::Context, Type::Str, Type::List(Box::new(Type::Str)), Type::Str, map(), Type::Str],
                            result(Type::Tuple(vec![Type::I64, Type::Str, Type::Str])), &["proc", "clock", "async"]),
                        "proc_exec_kill" => (vec![Type::I64], result(Type::Bool), &["proc"]),
                        "tcp_connect_ctx" => (vec![Type::Context, Type::Str], result(Type::I64), &["async", "net"]),
                        "tcp_read_ctx" => (vec![Type::Context, Type::I64, Type::I64], result(Type::List(Box::new(Type::U8))), &["async", "net"]),
                        "http_req_context" => (vec![Type::I64], Type::Context, &["net"]),
                        "chan_recv_ctx" => (vec![Type::Context, Type::Chan(Box::new(Type::Unknown))], result(Type::Unknown), &["async"]),
                        _ => (vec![Type::Context, Type::Chan(Box::new(Type::Unknown)), Type::Unknown], result(Type::Bool), &["async"]),
                    };
                    for cap in caps {
                        if !has_cap(ctx.needs, cap, info) {
                            err(diags, "missing_capability", expr.line, ctx.func, format!("`{name}` requires `needs {{ {cap} }}`"));
                        }
                    }
                    if args.len() != params.len() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}` expects {} arguments", params.len()));
                    }
                    let mut element = Type::Unknown;
                    for (index, (arg, ty)) in args.iter().zip(&params).enumerate() {
                        let parameter = if name == "chan_send_ctx" && index == 2 { &element } else { ty };
                        let (actual, region) = check_expr(&arg.expr, Some(parameter), env, ctx, diags, info);
                        if !actual.matches(parameter) {
                            err(diags, "type_mismatch", arg.expr.line, ctx.func, format!("`{name}` expects {}, got {}", parameter.display(), actual.display()));
                        }
                        if index == 1 && matches!(name.as_str(), "chan_recv_ctx" | "chan_send_ctx") {
                            if let Type::Chan(inner) = &actual {
                                element = (**inner).clone();
                            }
                            if name == "chan_recv_ctx" && element == Type::Unknown {
                                element = exp_ok.cloned().unwrap_or(Type::I64);
                                refine_var_type(&arg.expr, &Type::Chan(Box::new(element.clone())), env, info);
                            }
                        }
                        if index == 2 && name == "chan_send_ctx" {
                            if element == Type::Unknown && actual != Type::Unknown {
                                refine_var_type(&args[1].expr, &Type::Chan(Box::new(actual.clone())), env, info);
                            }
                            if region > 0 {
                                err(diags, "arena_escape", arg.expr.line, ctx.func, "cannot send arena-allocated value over channel");
                            }
                            if contains_unclonable_chan_mut(&actual, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props)
                                || is_linear(&actual, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props)
                            {
                                err(diags, "chan_shared_mut", arg.expr.line, ctx.func, format!("cannot send `{}` over a cancellable channel", actual.display()));
                            }
                        }
                    }
                    return (if name == "chan_recv_ctx" { result(element) } else { ret }, 0);
                }
                "http_listen_config" | "http_shutdown" => {
                    let parameters: &[Type] = if name == "http_listen_config" {
                        &[Type::Str, Type::I64, Type::I64, Type::I64, Type::I64, Type::I64, Type::I64]
                    } else {
                        &[Type::I64, Type::I64]
                    };
                    if !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, format!("`{name}` requires `needs {{ net }}`"));
                    }
                    if args.len() != parameters.len() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}` expects {} arguments", parameters.len()));
                    }
                    for (arg, parameter) in args.iter().zip(parameters) {
                        let (ty, _) = check_expr(&arg.expr, Some(parameter), env, ctx, diags, info);
                        if !ty.matches(parameter) {
                            err(diags, "type_mismatch", arg.expr.line, ctx.func, format!("`{name}` expects {}, got {}", parameter.display(), ty.display()));
                        }
                    }
                    let ok = if name == "http_shutdown" { Type::Bool } else { Type::I64 };
                    return (Type::Result(Box::new(ok), Box::new(Type::Str)), 0);
                }
                "http_shards" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "http_shards requires needs { net }");
                    }
                    if ctx.current_file != Some("std/http.mg") {
                        err(diags, "private_function", expr.line, ctx.func, "http_shards is internal to std/http");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "http_shards expects one argument");
                    } else {
                        let (srv, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !srv.matches(&Type::I64) {
                            err(diags, "type_mismatch", expr.line, ctx.func, "http_shards server expects i64");
                        }
                    }
                    return (Type::I64, 0);
                }
                "http_serve_start" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "http_serve_start requires needs { net }");
                    }
                    if ctx.current_file != Some("std/http.mg") {
                        err(diags, "private_function", expr.line, ctx.func, "http_serve_start is internal to std/http");
                    }
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "http_serve_start expects two arguments");
                    } else {
                        let (srv, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !srv.matches(&Type::I64) {
                            err(diags, "type_mismatch", expr.line, ctx.func, "http_serve_start server expects i64");
                        }
                        let (workers, _) = check_expr(&args[1].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !workers.matches(&Type::I64) {
                            err(diags, "type_mismatch", expr.line, ctx.func, "http_serve_start workers expects i64");
                        }
                    }
                    return (Type::Result(Box::new(Type::I64), Box::new(Type::Str)), 0);
                }
                "http_accept_timeout" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`http_accept_timeout` requires `needs { net }` on enclosing function");
                    }
                    let sharded = args.len() == 3 && ctx.current_file == Some("std/http.mg");
                    if args.len() != 2 && !sharded {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`http_accept_timeout(srv, timeout_ms)` expects 2 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t0.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`http_accept_timeout` srv expects i64, got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t1.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`http_accept_timeout` timeout_ms expects i64, got {}", t1.display()));
                        }
                        if sharded {
                            let (shard, _) = check_expr(&args[2].expr, Some(&Type::I64), env, ctx, diags, info);
                            if !shard.matches(&Type::I64) {
                                err(diags, "type_mismatch", expr.line, ctx.func, "http_accept_timeout shard expects i64");
                            }
                        }
                    }
                    return (Type::Result(Box::new(Type::Option(Box::new(Type::I64))), Box::new(Type::Str)), 0);
                }
                "http_close" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`http_close` requires `needs { net }` on enclosing function");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`http_close(srv)` expects 1 argument");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t0.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`http_close` srv expects i64, got {}", t0.display()));
                        }
                    }
                    return (Type::Void, 0);
                }
                "http_req_method" | "http_req_path" | "http_req_query" | "http_req_body" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}(conn)` expects 1 argument"));
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t0.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`{name}` conn expects i64, got {}", t0.display()));
                        }
                    }
                    return (Type::Str, 0);
                }
                "http_req_body_bytes" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`http_req_body_bytes` requires `needs { net }` on enclosing function");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`http_req_body_bytes(conn)` expects 1 argument");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t0.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`http_req_body_bytes` conn expects i64, got {}", t0.display()));
                        }
                    }
                    return (Type::List(Box::new(Type::U8)), 0);
                }
                "http_req_headers" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`http_req_headers(conn)` expects 1 argument");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t0.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`http_req_headers` conn expects i64, got {}", t0.display()));
                        }
                    }
                    return (Type::Map(Box::new(Type::Str), Box::new(Type::Str)), 0);
                }
                "http_req_header" => {
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`http_req_header(conn, name)` expects 2 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t0.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`http_req_header` conn expects i64, got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t1.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`http_req_header` name expects str, got {}", t1.display()));
                        }
                    }
                    return (Type::Str, 0);
                }
                "http_get" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`http_get` requires `needs { net }` on enclosing function");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`http_get(url)` expects 1 argument");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`http_get` url expects str, got {}", t0.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::Str), Box::new(Type::Str)), 0);
                }
                "http_post" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`http_post` requires `needs { net }` on enclosing function");
                    }
                    if args.len() != 3 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`http_post(url, content_type, body)` expects 3 arguments");
                    } else {
                        for (idx, label) in [(0, "url"), (1, "content_type"), (2, "body")] {
                            let (ti, _) = check_expr(&args[idx].expr, Some(&Type::Str), env, ctx, diags, info);
                            if !ti.matches(&Type::Str) {
                                err(diags, "type_mismatch", args[idx].expr.line, ctx.func, format!("`http_post` {label} expects str, got {}", ti.display()));
                            }
                        }
                    }
                    return (Type::Result(Box::new(Type::Str), Box::new(Type::Str)), 0);
                }
                "http_request" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`http_request` requires `needs { net }` on enclosing function");
                    }
                    let hdr_map_ty = Type::Map(Box::new(Type::Str), Box::new(Type::Str));
                    if args.len() != 4 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`http_request(method, url, headers, body)` expects 4 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`http_request` method expects str, got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t1.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`http_request` url expects str, got {}", t1.display()));
                        }
                        let (t2, _) = check_expr(&args[2].expr, Some(&hdr_map_ty), env, ctx, diags, info);
                        if !t2.matches(&hdr_map_ty) {
                            err(diags, "type_mismatch", args[2].expr.line, ctx.func, format!("`http_request` headers expects Map<str, str>, got {}", t2.display()));
                        }
                        let (t3, _) = check_expr(&args[3].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t3.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[3].expr.line, ctx.func, format!("`http_request` body expects str, got {}", t3.display()));
                        }
                    }
                    let ok_ty = Type::Tuple(vec![Type::I64, hdr_map_ty, Type::Str]);
                    return (Type::Result(Box::new(ok_ty), Box::new(Type::Str)), 0);
                }
                "http_request_timeout" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`http_request_timeout` requires `needs { net }` on enclosing function");
                    }
                    let hdr_map_ty = Type::Map(Box::new(Type::Str), Box::new(Type::Str));
                    if args.len() != 5 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`http_request_timeout(method, url, headers, body, timeout_ms)` expects 5 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`http_request_timeout` method expects str, got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t1.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`http_request_timeout` url expects str, got {}", t1.display()));
                        }
                        let (t2, _) = check_expr(&args[2].expr, Some(&hdr_map_ty), env, ctx, diags, info);
                        if !t2.matches(&hdr_map_ty) {
                            err(diags, "type_mismatch", args[2].expr.line, ctx.func, format!("`http_request_timeout` headers expects Map<str, str>, got {}", t2.display()));
                        }
                        let (t3, _) = check_expr(&args[3].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t3.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[3].expr.line, ctx.func, format!("`http_request_timeout` body expects str, got {}", t3.display()));
                        }
                        let (t4, _) = check_expr(&args[4].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t4.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[4].expr.line, ctx.func, format!("`http_request_timeout` timeout_ms expects i64, got {}", t4.display()));
                        }
                    }
                    let ok_ty = Type::Tuple(vec![Type::I64, hdr_map_ty, Type::Str]);
                    return (Type::Result(Box::new(ok_ty), Box::new(Type::Str)), 0);
                }
                "http_client_open" | "http_client_open_bytes" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, format!("`{name}` requires `needs {{ net }}` on enclosing function"));
                    }
                    let hdr_map_ty = Type::Map(Box::new(Type::Str), Box::new(Type::Str));
                    let body_ty = if name == "http_client_open_bytes" { Type::List(Box::new(Type::U8)) } else { Type::Str };
                    let params = [Type::Str, Type::Str, hdr_map_ty.clone(), body_ty, Type::I64];
                    if args.len() != params.len() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}(method, url, headers, body, timeout_ms)` expects 5 arguments"));
                    }
                    let labels = ["method", "url", "headers", "body", "timeout_ms"];
                    for ((arg, ty), label) in args.iter().zip(&params).zip(labels) {
                        let (actual, _) = check_expr(&arg.expr, Some(ty), env, ctx, diags, info);
                        if !actual.matches(ty) {
                            err(diags, "type_mismatch", arg.expr.line, ctx.func, format!("`{name}` {label} expects {}, got {}", ty.display(), actual.display()));
                        }
                    }
                    let ok_ty = Type::Tuple(vec![Type::I64, Type::I64, hdr_map_ty]);
                    return (Type::Result(Box::new(ok_ty), Box::new(Type::Str)), 0);
                }
                "http_client_read" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`http_client_read` requires `needs { net }` on enclosing function");
                    }
                    if args.len() != 3 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`http_client_read(handle, max_bytes, timeout_ms)` expects 3 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t0.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`http_client_read` handle expects i64, got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t1.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`http_client_read` max_bytes expects i64, got {}", t1.display()));
                        }
                        let (t2, _) = check_expr(&args[2].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t2.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[2].expr.line, ctx.func, format!("`http_client_read` timeout_ms expects i64, got {}", t2.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::List(Box::new(Type::U8))), Box::new(Type::Str)), 0);
                }
                "http_client_close" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "net", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`http_client_close` requires `needs { net }` on enclosing function");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`http_client_close(handle)` expects 1 argument");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t0.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`http_client_close` handle expects i64, got {}", t0.display()));
                        }
                    }
                    return (Type::Void, 0);
                }
                "signal_should_stop" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "io", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`signal_should_stop` requires `needs { io }` on enclosing function");
                    }
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`signal_should_stop()` takes 0 arguments");
                    }
                    return (Type::Bool, 0);
                }
                "ed25519_public_key" => {
                    let u8_list_ty = Type::List(Box::new(Type::U8));
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`ed25519_public_key(seed)` expects 1 argument");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&u8_list_ty), env, ctx, diags, info);
                        if !t0.matches(&u8_list_ty) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`ed25519_public_key` seed expects [u8], got {}", t0.display()));
                        }
                    }
                    return (Type::Result(Box::new(u8_list_ty), Box::new(Type::Str)), 0);
                }
                "ed25519_sign" => {
                    let u8_list_ty = Type::List(Box::new(Type::U8));
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`ed25519_sign(seed, msg)` expects 2 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&u8_list_ty), env, ctx, diags, info);
                        if !t0.matches(&u8_list_ty) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`ed25519_sign` seed expects [u8], got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&u8_list_ty), env, ctx, diags, info);
                        if !t1.matches(&u8_list_ty) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`ed25519_sign` msg expects [u8], got {}", t1.display()));
                        }
                    }
                    return (Type::Result(Box::new(u8_list_ty), Box::new(Type::Str)), 0);
                }
                "ed25519_verify" => {
                    let u8_list_ty = Type::List(Box::new(Type::U8));
                    if args.len() != 3 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`ed25519_verify(pubkey, msg, sig)` expects 3 arguments");
                    } else {
                        for (idx, label) in [(0, "pubkey"), (1, "msg"), (2, "sig")] {
                            let (ti, _) = check_expr(&args[idx].expr, Some(&u8_list_ty), env, ctx, diags, info);
                            if !ti.matches(&u8_list_ty) {
                                err(diags, "type_mismatch", args[idx].expr.line, ctx.func, format!("`ed25519_verify` {label} expects [u8], got {}", ti.display()));
                            }
                        }
                    }
                    return (Type::Bool, 0);
                }
                "json_valid" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`json_valid(s)` expects 1 argument");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`json_valid` expects str, got {}", t0.display()));
                        }
                    }
                    return (Type::Bool, 0);
                }
                "json_escape" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`json_escape(s)` expects 1 argument");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`json_escape` expects str, got {}", t0.display()));
                        }
                    }
                    return (Type::Str, 0);
                }
                "json_get_str" | "json_get_i64" | "json_get_bool" | "json_get_raw" => {
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}(obj, key)` expects 2 arguments"));
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`{name}` obj expects str, got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t1.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`{name}` key expects str, got {}", t1.display()));
                        }
                    }
                    let ok_ty = match name.as_str() {
                        "json_get_i64" => Type::I64,
                        "json_get_bool" => Type::Bool,
                        _ => Type::Str,
                    };
                    return (Type::Result(Box::new(ok_ty), Box::new(Type::Str)), 0);
                }
                "json_array_items" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`json_array_items(arr)` expects 1 argument");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`json_array_items` expects str, got {}", t0.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::List(Box::new(Type::Str))), Box::new(Type::Str)), 0);
                }
                "json_parse_str" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`json_parse_str(raw)` expects 1 argument");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`json_parse_str` expects str, got {}", t0.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::Str), Box::new(Type::Str)), 0);
                }
                "json_encode" => {
                    if !targs.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`json_encode(val)` does not take type arguments");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`json_encode(val)` expects 1 argument");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, None, env, ctx, diags, info);
                        if t0 != Type::Unknown && type_has_unknown(&t0) {
                            err(
                                diags,
                                "type_inference",
                                args[0].expr.line,
                                ctx.func,
                                format!("cannot infer concrete type for `json_encode` (got {}); add a type annotation", t0.display()),
                            );
                        } else if let Err(msg) = validate_json_type(&t0, &info.mono.concrete_structs, &info.mono.concrete_enums, &mut HashSet::new()) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, msg);
                        }
                    }
                    return (Type::Str, 0);
                }
                "json_decode" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`json_decode<T>(s)` expects 1 argument");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`json_decode` expects str, got {}", t0.display()));
                        }
                    }
                    let target = if targs.len() == 1 {
                        info.resolve_ty(&targs[0], expr.line, ctx.func, diags)
                    } else if targs.is_empty() {
                        if let Some(t) = exp_ok.filter(|t| !type_has_unknown(t)) {
                            t.clone()
                        } else {
                            err(
                                diags,
                                "type_inference",
                                expr.line,
                                ctx.func,
                                "`json_decode<T>(s)` requires a target type argument, e.g. `json_decode<MyStruct>(s)`",
                            );
                            Type::Unknown
                        }
                    } else {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`json_decode<T>(s)` expects 1 type argument");
                        Type::Unknown
                    };
                    if target != Type::Unknown {
                        if type_has_unknown(&target) {
                            err(diags, "type_inference", expr.line, ctx.func, format!("`json_decode` target type `{}` must be concrete", target.display()));
                        } else if let Err(msg) = validate_json_type(&target, &info.mono.concrete_structs, &info.mono.concrete_enums, &mut HashSet::new()) {
                            err(diags, "type_mismatch", expr.line, ctx.func, msg);
                        }
                    }
                    return (Type::Result(Box::new(target), Box::new(Type::Str)), 0);
                }
                "argon2id_hash" | "argon2id_hash_ex" | "argon2id_verify" => {
                    let bytes = Type::List(Box::new(Type::U8));
                    let mut params = vec![Type::Str, bytes.clone()];
                    if name == "argon2id_hash_ex" {
                        params.extend([bytes.clone(), bytes.clone()]);
                    }
                    let verify = name == "argon2id_verify";
                    params.extend([Type::I64, Type::I64, Type::I64, if verify { bytes.clone() } else { Type::I64 }]);
                    if args.len() != params.len() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("{name} expects {} arguments", params.len()));
                    }
                    for (arg, param) in args.iter().zip(&params) {
                        let (actual, _) = check_expr(&arg.expr, Some(param), env, ctx, diags, info);
                        if !actual.matches(param) {
                            err(diags, "type_mismatch", arg.expr.line, ctx.func, format!("{name} expects {}, got {}", param.display(), actual.display()));
                        }
                    }
                    let output = if verify { Type::Bool } else { bytes };
                    return (Type::Result(Box::new(output), Box::new(Type::Str)), 0);
                }
                "sha256_bytes" | "sha512_bytes" => {
                    let bytes_ty = Type::List(Box::new(Type::U8));
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}(data)` expects 1 argument"));
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&bytes_ty), env, ctx, diags, info);
                        if !t0.matches(&bytes_ty) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`{name}` expects [u8], got {}", t0.display()));
                        }
                    }
                    return (bytes_ty, 0);
                }
                "sha256_hex" | "sha512_hex" | "url_encode" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}(s)` expects 1 argument"));
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`{name}` expects str, got {}", t0.display()));
                        }
                    }
                    return (Type::Str, 0);
                }
                "hmac_sha256" => {
                    let bytes_ty = Type::List(Box::new(Type::U8));
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`hmac_sha256(key, msg)` expects 2 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&bytes_ty), env, ctx, diags, info);
                        if !t0.matches(&bytes_ty) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`hmac_sha256` key expects [u8], got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&bytes_ty), env, ctx, diags, info);
                        if !t1.matches(&bytes_ty) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`hmac_sha256` msg expects [u8], got {}", t1.display()));
                        }
                    }
                    return (bytes_ty, 0);
                }
                "hmac_sha256_hex" => {
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`hmac_sha256_hex(key, msg)` expects 2 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`hmac_sha256_hex` key expects str, got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t1.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`hmac_sha256_hex` msg expects str, got {}", t1.display()));
                        }
                    }
                    return (Type::Str, 0);
                }
                "const_time_eq" => {
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`const_time_eq(a, b)` expects 2 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`const_time_eq` expects str, got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t1.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`const_time_eq` expects str, got {}", t1.display()));
                        }
                    }
                    return (Type::Bool, 0);
                }
                "hex_encode" | "base64_encode" | "base64url_encode" => {
                    let bytes_ty = Type::List(Box::new(Type::U8));
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}(data)` expects 1 argument"));
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&bytes_ty), env, ctx, diags, info);
                        if !t0.matches(&bytes_ty) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`{name}` expects [u8], got {}", t0.display()));
                        }
                    }
                    return (Type::Str, 0);
                }
                "hex_decode" | "base64_decode" | "base64url_decode" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}(s)` expects 1 argument"));
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`{name}` expects str, got {}", t0.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::List(Box::new(Type::U8))), Box::new(Type::Str)), 0);
                }
                "url_decode" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`url_decode(s)` expects 1 argument");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`url_decode` expects str, got {}", t0.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::Str), Box::new(Type::Str)), 0);
                }
                "rand_bytes" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "rand", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`rand_bytes` requires `needs { rand }` on enclosing function");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`rand_bytes(n)` expects 1 argument");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t0.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`rand_bytes` expects i64, got {}", t0.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::List(Box::new(Type::U8))), Box::new(Type::Str)), 0);
                }
                "rand_u64" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "rand", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`rand_u64` requires `needs { rand }` on enclosing function");
                    }
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`rand_u64()` expects 0 arguments");
                    }
                    return (Type::U64, 0);
                }
                "fs_mkdir_all" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "fs", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`fs_mkdir_all` requires `needs { fs }` on enclosing function");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`fs_mkdir_all(path)` expects 1 argument");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`fs_mkdir_all` path expects str, got {}", t0.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::Bool), Box::new(Type::Str)), 0);
                }
                "fs_list_dir" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "fs", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`fs_list_dir` requires `needs { fs }` on enclosing function");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`fs_list_dir(path)` expects 1 argument");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`fs_list_dir` path expects str, got {}", t0.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::List(Box::new(Type::Str))), Box::new(Type::Str)), 0);
                }
                "fs_is_dir" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "fs", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`fs_is_dir` requires `needs { fs }` on enclosing function");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`fs_is_dir(path)` expects 1 argument");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`fs_is_dir` path expects str, got {}", t0.display()));
                        }
                    }
                    return (Type::Bool, 0);
                }
                "fs_stat_size" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "fs", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`fs_stat_size` requires `needs { fs }` on enclosing function");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`fs_stat_size(path)` expects 1 argument");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`fs_stat_size` path expects str, got {}", t0.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::I64), Box::new(Type::Str)), 0);
                }
                "fs_chmod" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "fs", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`fs_chmod` requires `needs { fs }` on enclosing function");
                    }
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`fs_chmod(path, mode)` expects 2 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`fs_chmod` path expects str, got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t1.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`fs_chmod` mode expects i64, got {}", t1.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::Bool), Box::new(Type::Str)), 0);
                }
                "fs_create_private" | "fs_write_atomic" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "fs", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, format!("`{name}` requires `needs {{ fs }}` on enclosing function"));
                    }
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}(path, data)` expects 2 arguments"));
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`{name}` path expects str, got {}", t0.display()));
                        }
                        let expected_buf = Type::List(Box::new(Type::U8));
                        let (t1, _) = check_expr(&args[1].expr, Some(&expected_buf), env, ctx, diags, info);
                        if !t1.matches(&expected_buf) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`{name}` data expects [u8], got {}", t1.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::I64), Box::new(Type::Str)), 0);
                }
                "exec_run" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "exec", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`exec_run` requires `needs { exec }` on enclosing function");
                    }
                    let str_list_ty = Type::List(Box::new(Type::Str));
                    if args.len() != 4 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`exec_run(cmd, args, stdin_text, timeout_ms)` expects 4 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`exec_run` cmd expects str, got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&str_list_ty), env, ctx, diags, info);
                        if !t1.matches(&str_list_ty) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`exec_run` args expects [str], got {}", t1.display()));
                        }
                        let (t2, _) = check_expr(&args[2].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t2.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[2].expr.line, ctx.func, format!("`exec_run` stdin_text expects str, got {}", t2.display()));
                        }
                        let (t3, _) = check_expr(&args[3].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t3.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[3].expr.line, ctx.func, format!("`exec_run` timeout_ms expects i64, got {}", t3.display()));
                        }
                    }
                    let ok_ty = Type::Tuple(vec![Type::I64, Type::Str, Type::Str]);
                    return (Type::Result(Box::new(ok_ty), Box::new(Type::Str)), 0);
                }
                "exec_run_ex" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "exec", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`exec_run_ex` requires `needs { exec }` on enclosing function");
                    }
                    let str_list_ty = Type::List(Box::new(Type::Str));
                    let env_map_ty = Type::Map(Box::new(Type::Str), Box::new(Type::Str));
                    if args.len() != 6 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`exec_run_ex(cmd, args, cwd, env_map, stdin_text, timeout_ms)` expects 6 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`exec_run_ex` cmd expects str, got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&str_list_ty), env, ctx, diags, info);
                        if !t1.matches(&str_list_ty) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`exec_run_ex` args expects [str], got {}", t1.display()));
                        }
                        let (t2, _) = check_expr(&args[2].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t2.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[2].expr.line, ctx.func, format!("`exec_run_ex` cwd expects str, got {}", t2.display()));
                        }
                        let (t3, _) = check_expr(&args[3].expr, Some(&env_map_ty), env, ctx, diags, info);
                        if !t3.matches(&env_map_ty) {
                            err(diags, "type_mismatch", args[3].expr.line, ctx.func, format!("`exec_run_ex` env_map expects Map<str, str>, got {}", t3.display()));
                        }
                        let (t4, _) = check_expr(&args[4].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t4.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[4].expr.line, ctx.func, format!("`exec_run_ex` stdin_text expects str, got {}", t4.display()));
                        }
                        let (t5, _) = check_expr(&args[5].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t5.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[5].expr.line, ctx.func, format!("`exec_run_ex` timeout_ms expects i64, got {}", t5.display()));
                        }
                    }
                    let ok_ty = Type::Tuple(vec![Type::I64, Type::Str, Type::Str]);
                    return (Type::Result(Box::new(ok_ty), Box::new(Type::Str)), 0);
                }
                "exec_spawn" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "exec", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`exec_spawn` requires `needs { exec }` on enclosing function");
                    }
                    let str_list_ty = Type::List(Box::new(Type::Str));
                    let env_map_ty = Type::Map(Box::new(Type::Str), Box::new(Type::Str));
                    if args.len() != 6 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`exec_spawn(cmd, args, cwd, env_map, clean_env, stdin_text)` expects 6 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t0.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`exec_spawn` cmd expects str, got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&str_list_ty), env, ctx, diags, info);
                        if !t1.matches(&str_list_ty) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`exec_spawn` args expects [str], got {}", t1.display()));
                        }
                        let (t2, _) = check_expr(&args[2].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t2.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[2].expr.line, ctx.func, format!("`exec_spawn` cwd expects str, got {}", t2.display()));
                        }
                        let (t3, _) = check_expr(&args[3].expr, Some(&env_map_ty), env, ctx, diags, info);
                        if !t3.matches(&env_map_ty) {
                            err(diags, "type_mismatch", args[3].expr.line, ctx.func, format!("`exec_spawn` env_map expects Map<str, str>, got {}", t3.display()));
                        }
                        let (t4, _) = check_expr(&args[4].expr, Some(&Type::Bool), env, ctx, diags, info);
                        if !t4.matches(&Type::Bool) {
                            err(diags, "type_mismatch", args[4].expr.line, ctx.func, format!("`exec_spawn` clean_env expects bool, got {}", t4.display()));
                        }
                        let (t5, _) = check_expr(&args[5].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t5.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[5].expr.line, ctx.func, format!("`exec_spawn` stdin_text expects str, got {}", t5.display()));
                        }
                    }
                    return (Type::Result(Box::new(Type::I64), Box::new(Type::Str)), 0);
                }
                "exec_kill" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "exec", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`exec_kill` requires `needs { exec }` on enclosing function");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`exec_kill(handle)` expects 1 argument");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t0.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`exec_kill` handle expects i64, got {}", t0.display()));
                        }
                    }
                    return (Type::Bool, 0);
                }
                "exec_wait" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "exec", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`exec_wait` requires `needs { exec }` on enclosing function");
                    }
                    if args.len() != 3 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`exec_wait(handle, timeout_ms, max_bytes)` expects 3 arguments");
                    } else {
                        let (t0, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t0.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`exec_wait` handle expects i64, got {}", t0.display()));
                        }
                        let (t1, _) = check_expr(&args[1].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t1.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`exec_wait` timeout_ms expects i64, got {}", t1.display()));
                        }
                        let (t2, _) = check_expr(&args[2].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t2.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[2].expr.line, ctx.func, format!("`exec_wait` max_bytes expects i64, got {}", t2.display()));
                        }
                    }
                    let ok_ty = Type::Tuple(vec![Type::I64, Type::Str, Type::Str]);
                    return (Type::Result(Box::new(ok_ty), Box::new(Type::Str)), 0);
                }
                "consume" => {
                    if args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`consume` expects at least 1 argument");
                        return (Type::Void, 0);
                    }
                    let inflight_mark = info.in_flight_linear.len();
                    for a in args {
                        let (aty, _) = check_expr(&a.expr, None, env, ctx, diags, info);
                        if !ctx.in_spec {
                            check_private_linear_consume(&aty, a.expr.line, ctx, diags, info);
                            if !a.is_move {
                                err(diags, "missing_move", a.expr.line, ctx.func, "`consume` takes ownership: write `consume(move ...)`");
                            }
                            if let ExprKind::Var(v) = &a.expr.kind {
                                move_var_in_env(v, a.expr.line, true, env, ctx, diags);
                            }
                            if is_linear(&aty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                                info.in_flight_linear.push(ctx.loop_depth);
                            }
                        }
                    }
                    info.in_flight_linear.truncate(inflight_mark);
                    return (Type::Void, 0);
                }
                "now_ms" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "clock", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`now_ms` requires `needs { clock }` on enclosing function");
                    }
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`now_ms()` takes 0 arguments");
                    }
                    return (Type::I64, 0);
                }
                "sleep_ms" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "clock", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`sleep_ms` requires `needs { clock }` on enclosing function");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`sleep_ms(ms)` expects 1 argument");
                    } else {
                        let (t, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`sleep_ms` expects i64, got {}", t.display()));
                        }
                    }
                    return (Type::Void, 0);
                }
                "advance_clock" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "clock", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`advance_clock` requires `needs { clock }` on enclosing function");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`advance_clock(delta_ms)` expects 1 argument");
                    } else {
                        let (t, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`advance_clock` expects i64, got {}", t.display()));
                        }
                    }
                    return (Type::Void, 0);
                }
                "captured_output" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "io", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`captured_output` requires `needs { io }`");
                    }
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`captured_output()` takes 0 arguments");
                    }
                    return (Type::Str, 0);
                }
                "fuzz_int" => {
                    if !ctx.in_fuzz {
                        err(diags, "fuzz_only", expr.line, ctx.func, "`fuzz_int` can only be called inside a `fuzz` block");
                    }
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`fuzz_int(lo, hi)` expects 2 arguments");
                    } else {
                        for a in args {
                            let (t, _) = check_expr(&a.expr, Some(&Type::I64), env, ctx, diags, info);
                            if !t.matches(&Type::I64) {
                                err(diags, "type_mismatch", a.expr.line, ctx.func, format!("`fuzz_int` expects i64, got {}", t.display()));
                            }
                        }
                    }
                    return (Type::I64, 0);
                }
                "fuzz_slice" => {
                    if !ctx.in_fuzz {
                        err(diags, "fuzz_only", expr.line, ctx.func, "`fuzz_slice` can only be called inside a `fuzz` block");
                    }
                    if args.len() != 3 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`fuzz_slice(len, lo, hi)` expects 3 arguments");
                    } else {
                        for a in args {
                            let (t, _) = check_expr(&a.expr, Some(&Type::I64), env, ctx, diags, info);
                            if !t.matches(&Type::I64) {
                                err(diags, "type_mismatch", a.expr.line, ctx.func, format!("`fuzz_slice` expects i64, got {}", t.display()));
                            }
                        }
                    }
                    return (Type::List(Box::new(Type::I64)), 0);
                }
                "host_log" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "io", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`host_log` requires `needs { io }` on enclosing function");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`host_log(x)` expects 1 argument");
                    } else {
                        let (t, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`host_log` expects i64, got {}", t.display()));
                        }
                    }
                    return (Type::Void, 0);
                }
                "print" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "io", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`print` requires `needs { io }` on enclosing function");
                    }
                    for a in args {
                        let (t, _) = check_expr(&a.expr, None, env, ctx, diags, info);
                        check_temp_linear_borrow(&a.expr, &t, env, ctx, diags, info, "`print` call");
                        check_opaque_display(&t, a.expr.line, ctx, diags, info);
                    }
                    return (Type::Void, 0);
                }
                "list" => {
                    let mut elem_ty = match expected {
                        Some(Type::List(inner)) if **inner != Type::Unknown => inner.as_ref().clone(),
                        _ => Type::Unknown,
                    };
                    if elem_ty == Type::Unknown || type_has_unknown(&elem_ty) {
                        for a in args {
                            if elem_ty != Type::Unknown && !type_has_unknown(&elem_ty) {
                                break;
                            }
                            if !is_untyped_int_expr(&a.expr) && !is_untyped_float_expr(&a.expr) {
                                let hint = if elem_ty == Type::Unknown { None } else { Some(&elem_ty) };
                                let t = probe_expr_type(&a.expr, hint, env, ctx, info);
                                if t != Type::Unknown && elem_ty.matches(&t) {
                                    elem_ty = merge_type(&elem_ty, &t);
                                }
                            }
                        }
                        elem_ty = resolve_concrete_generics(&elem_ty, expr.line, ctx.func, diags, info);
                    }
                    let mut max_reg = 0;
                    let mut saw_linear = false;
                    let inflight_mark = info.in_flight_linear.len();
                    for a in args {
                        let hint = if elem_ty == Type::Unknown { None } else { Some(&elem_ty) };
                        let (t, r) = check_expr(&a.expr, hint, env, ctx, diags, info);
                        max_reg = max_reg.max(r);
                        if !ctx.in_spec && is_linear(&t, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                            saw_linear = true;
                            if let ExprKind::Var(v) = &a.expr.kind {
                                move_var_in_env(v, a.expr.line, true, env, ctx, diags);
                            }
                            info.in_flight_linear.push(ctx.loop_depth);
                        }
                        if elem_ty == Type::Unknown {
                            elem_ty = t;
                        } else if !elem_ty.matches(&t) {
                            err(diags, "type_mismatch", a.expr.line, ctx.func, format!("list element mismatch: expected {}, got {}", elem_ty.display(), t.display()));
                        } else {
                            elem_ty = merge_type(&elem_ty, &t);
                        }
                    }
                    info.in_flight_linear.truncate(inflight_mark);
                    if !ctx.in_spec && (saw_linear || is_linear(&elem_ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props)) {
                        err(
                            diags,
                            "linear_in_collection",
                            expr.line,
                            ctx.func,
                            format!("cannot store linear type {} in list `[{}]`", elem_ty.display(), elem_ty.display()),
                        );
                    }
                    return (Type::List(Box::new(elem_ty)), max_reg);
                }
                "len" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`len` expects 1 argument");
                    } else {
                        let (t, _) = check_expr(&args[0].expr, None, env, ctx, diags, info);
                        if !matches!(t, Type::List(_) | Type::Map(_, _) | Type::Set(_) | Type::Table(_) | Type::Bytes | Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`len` expects list, map, set, table, bytes, or str, got {}", t.display()));
                        }
                    }
                    return (Type::I64, 0);
                }
                "range" => {
                    let mut elem_ty = Type::I64;
                    if args.is_empty() || args.len() > 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`range(n)` or `range(start, end)` expects 1 or 2 arguments");
                    } else if args.len() == 1 {
                        let (t, _) = check_expr(&args[0].expr, None, env, ctx, diags, info);
                        if !t.is_int() && t != Type::Unknown {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`range` expects integer, got {}", t.display()));
                        } else if t.is_int() {
                            elem_ty = t;
                        }
                    } else {
                        let (lt, rt) = if is_untyped_int_expr(&args[0].expr) && !is_untyped_int_expr(&args[1].expr) {
                            let (rt, _) = check_expr(&args[1].expr, None, env, ctx, diags, info);
                            let lh = if rt.is_int() { Some(&rt) } else { None };
                            let (lt, _) = check_expr(&args[0].expr, lh, env, ctx, diags, info);
                            (lt, rt)
                        } else {
                            let (lt, _) = check_expr(&args[0].expr, None, env, ctx, diags, info);
                            let rh = if lt.is_int() { Some(&lt) } else { None };
                            let (rt, _) = check_expr(&args[1].expr, rh, env, ctx, diags, info);
                            (lt, rt)
                        };
                        if !lt.is_int() || !rt.is_int() || !lt.matches(&rt) {
                            err(diags, "type_mismatch", expr.line, ctx.func, format!("`range` expects matching integer types, got {} and {}", lt.display(), rt.display()));
                        } else {
                            elem_ty = lt;
                        }
                    }
                    return (Type::List(Box::new(elem_ty)), 0);
                }
                "map" => {
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`map(xs, f)` expects 2 arguments");
                        return (Type::List(Box::new(Type::Unknown)), 0);
                    }
                    let (lty, lreg) = check_expr(&args[0].expr, None, env, ctx, diags, info);
                    if let Type::List(elem) = lty {
                        let (out_ty, out_reg) = check_callback(&args[1].expr, &elem, false, env, ctx, diags, info);
                        return (Type::List(Box::new(out_ty)), lreg.max(out_reg));
                    }
                    err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`map` expects a list, got {}", lty.display()));
                    return (Type::List(Box::new(Type::Unknown)), 0);
                }
                "filter" => {
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`filter(xs, f)` expects 2 arguments");
                        return (Type::List(Box::new(Type::Unknown)), 0);
                    }
                    let (lty, lreg) = check_expr(&args[0].expr, None, env, ctx, diags, info);
                    if let Type::List(ref elem) = lty {
                        let (pty, _) = check_callback(&args[1].expr, elem, false, env, ctx, diags, info);
                        if !pty.matches(&Type::Bool) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`filter` predicate must return bool, got {}", pty.display()));
                        }
                        return (lty, lreg);
                    }
                    err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`filter` expects a list, got {}", lty.display()));
                    return (Type::List(Box::new(Type::Unknown)), 0);
                }
                "any" => {
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`any(xs, f)` expects 2 arguments");
                        return (Type::Bool, 0);
                    }
                    let (lty, _) = check_expr(&args[0].expr, None, env, ctx, diags, info);
                    if let Type::List(ref elem) = lty {
                        let (pty, _) = check_callback(&args[1].expr, elem, false, env, ctx, diags, info);
                        if !pty.matches(&Type::Bool) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`any` predicate must return bool, got {}", pty.display()));
                        }
                        return (Type::Bool, 0);
                    }
                    err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`any` expects a list, got {}", lty.display()));
                    return (Type::Bool, 0);
                }
                "sum" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`sum(xs)` expects 1 argument");
                        return (Type::I64, 0);
                    }
                    let (lty, _) = check_expr(&args[0].expr, None, env, ctx, diags, info);
                    if !lty.matches(&Type::List(Box::new(Type::I64))) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`sum` expects [i64], got {}", lty.display()));
                    }
                    return (Type::I64, 0);
                }
                "bytes" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`bytes(s)` expects 1 argument");
                    } else {
                        let (t, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`bytes` expects str, got {}", t.display()));
                        }
                    }
                    return (Type::Bytes, 0);
                }
                "arena_bytes" => {
                    if ctx.arena_depth == 0 {
                        err(diags, "arena_required", expr.line, ctx.func, "`arena_bytes` can only be called inside an `arena` block");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`arena_bytes(s)` expects 1 argument");
                    } else {
                        let (t, _) = check_expr(&args[0].expr, Some(&Type::Str), env, ctx, diags, info);
                        if !t.matches(&Type::Str) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`arena_bytes` expects str, got {}", t.display()));
                        }
                    }
                    return (Type::Bytes, ctx.arena_depth);
                }
                "slice" => {
                    if args.len() != 3 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`slice(buf, start, end)` expects 3 arguments");
                        return (Type::Bytes, 0);
                    }
                    let (bty, breg) = check_expr(&args[0].expr, Some(&Type::Bytes), env, ctx, diags, info);
                    if !bty.matches(&Type::Bytes) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`slice` expects bytes, got {}", bty.display()));
                    }
                    for a in &args[1..] {
                        let (t, _) = check_expr(&a.expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t.matches(&Type::I64) {
                            err(diags, "type_mismatch", a.expr.line, ctx.func, format!("`slice` bound expects i64, got {}", t.display()));
                        }
                    }
                    return (Type::Bytes, breg);
                }
                "find_byte" => {
                    if args.len() < 2 || args.len() > 3 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`find_byte(buf, byte [, from])` expects 2 or 3 arguments");
                        return (Type::I64, 0);
                    }
                    let (bty, _) = check_expr(&args[0].expr, Some(&Type::Bytes), env, ctx, diags, info);
                    if !bty.matches(&Type::Bytes) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`find_byte` expects bytes, got {}", bty.display()));
                    }
                    for a in &args[1..] {
                        let (t, _) = check_expr(&a.expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t.matches(&Type::I64) {
                            err(diags, "type_mismatch", a.expr.line, ctx.func, format!("`find_byte` arg expects i64, got {}", t.display()));
                        }
                    }
                    return (Type::I64, 0);
                }
                "bytes_eq" => {
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`bytes_eq(a, b)` expects 2 arguments");
                    } else {
                        for a in args {
                            let (t, _) = check_expr(&a.expr, Some(&Type::Bytes), env, ctx, diags, info);
                            if !t.matches(&Type::Bytes) {
                                err(diags, "type_mismatch", a.expr.line, ctx.func, format!("`bytes_eq` expects bytes, got {}", t.display()));
                            }
                        }
                    }
                    return (Type::Bool, 0);
                }
                "bytes_to_str" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`bytes_to_str(b)` expects 1 argument");
                        return (Type::Result(Box::new(Type::Str), Box::new(Type::Str)), 0);
                    }
                    let expected_list = Type::List(Box::new(Type::U8));
                    let (t, _) = check_expr(&args[0].expr, Some(&expected_list), env, ctx, diags, info);
                    if t == Type::Bytes {
                        return (Type::Str, 0);
                    }
                    if !t.matches(&expected_list) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`bytes_to_str` expects [u8], got {}", t.display()));
                    }
                    return (Type::Result(Box::new(Type::Str), Box::new(Type::Str)), 0);
                }
                "runtime_stats" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "io", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`runtime_stats` requires `needs { io }` on enclosing function");
                    }
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`runtime_stats()` takes 0 arguments");
                    }
                    return (Type::Str, 0);
                }
                "arena_pos" | "arena_resets" | "arena_heap_allocs" | "sched_executed" | "sched_stolen" | "sched_workers" | "cpu_threads" | "clock_us" => {
                    if !args.is_empty() {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}()` takes 0 arguments"));
                    }
                    return (Type::I64, 0);
                }
                "mutex_new" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`mutex_new(val)` expects 1 argument");
                        return (Type::Mutex(Box::new(Type::Unknown)), 0);
                    }
                    let val_hint = match expected {
                        Some(Type::Mutex(inner)) if **inner != Type::Unknown => Some(inner.as_ref()),
                        _ => None,
                    };
                    let (vty, vreg) = check_expr(&args[0].expr, val_hint, env, ctx, diags, info);
                    if vreg > 0 {
                        err(diags, "arena_escape", args[0].expr.line, ctx.func, "cannot store arena-allocated value in `Mutex`");
                    }
                    if !ctx.in_spec && is_linear(&vty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                        err(
                            diags,
                            "linear_in_mutex",
                            args[0].expr.line,
                            ctx.func,
                            format!("cannot store linear type {} in `Mutex<{}>`", vty.display(), vty.display()),
                        );
                        if let ExprKind::Var(v) = &args[0].expr.kind {
                            move_var_in_env(v, args[0].expr.line, true, env, ctx, diags);
                        }
                    }
                    let elem = match val_hint {
                        Some(h) if h.matches(&vty) => merge_type(h, &vty),
                        _ => vty,
                    };
                    return (Type::Mutex(Box::new(elem)), 0);
                }
                "chan" | "chan_new" => {
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, format!("`{name}(cap)` expects 1 argument"));
                    } else {
                        let (t, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                        if !t.matches(&Type::I64) {
                            err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`{name}` capacity expects i64, got {}", t.display()));
                        }
                    }
                    if let Some(Type::Chan(inner)) = expected {
                        if **inner != Type::Unknown {
                            return (Type::Chan(inner.clone()), 0);
                        }
                    }
                    info.unresolved_chans.push((expr.id, expr.line));
                    return (Type::Chan(Box::new(Type::Unknown)), 0);
                }
                "send" | "http_dispatch_request" => {
                    if name == "http_dispatch_request" && ctx.current_file != Some("std/http.mg") {
                        err(diags, "private_function", expr.line, ctx.func, "http_dispatch_request is internal to std/http");
                    }
                    if !ctx.in_spec && !has_async_or_par(ctx.needs, info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`send` requires `needs { async }` or `needs { par }`");
                    }
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`send(ch, val)` expects 2 arguments");
                        return (Type::Void, 0);
                    }
                    let (cty, _) = check_expr(&args[0].expr, None, env, ctx, diags, info);
                    let val_hint = match &cty {
                        Type::Chan(elem) if **elem != Type::Unknown => Some(elem.as_ref()),
                        _ => None,
                    };
                    let (vty, vreg) = check_expr(&args[1].expr, val_hint, env, ctx, diags, info);
                    if vreg > 0 {
                        err(diags, "arena_escape", args[1].expr.line, ctx.func, "cannot send arena-allocated value over channel");
                    }
                    if !ctx.in_spec {
                        if contains_unclonable_chan_mut(
                            &vty,
                            &info.mono.concrete_structs,
                            &info.mono.concrete_enums,
                            &info.type_props,
                        ) {
                            err(
                                diags,
                                "chan_shared_mut",
                                args[1].expr.line,
                                ctx.func,
                                format!("cannot send `{}` (contains Pool or StrBuf) over a channel", vty.display()),
                            );
                        }
                        if is_linear(&vty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                            if let ExprKind::Var(v) = &args[1].expr.kind {
                                move_var_in_env(v, args[1].expr.line, true, env, ctx, diags);
                            }
                        }
                    }
                    if let Type::Chan(elem) = cty {
                        if !elem.matches(&vty) {
                            err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("channel expects {}, got {}", elem.display(), vty.display()));
                        }
                        if *elem == Type::Unknown && vty != Type::Unknown {
                            refine_var_type(&args[0].expr, &Type::Chan(Box::new(vty)), env, info);
                        }
                    } else {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`send` expects a channel, got {}", cty.display()));
                    }
                    return (Type::Void, 0);
                }
                "recv" => {
                    if !ctx.in_spec && !has_async_or_par(ctx.needs, info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`recv` requires `needs { async }` or `needs { par }`");
                    }
                    if args.len() != 1 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`recv(ch)` expects 1 argument");
                        return (Type::I64, 0);
                    }
                    let (cty, _) = check_expr(&args[0].expr, None, env, ctx, diags, info);
                    if let Type::Chan(elem) = cty {
                        if *elem == Type::Unknown {
                            let inferred = match expected {
                                Some(t) if *t != Type::Unknown => t.clone(),
                                _ => Type::I64,
                            };
                            refine_var_type(&args[0].expr, &Type::Chan(Box::new(inferred.clone())), env, info);
                            return (inferred, 0);
                        }
                        return (*elem, 0);
                    }
                    err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`recv` expects a channel, got {}", cty.display()));
                    return (Type::I64, 0);
                }
                "recv_timeout" => {
                    if !ctx.in_spec && !has_async_or_par(ctx.needs, info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`recv_timeout` requires `needs { async }` or `needs { par }`");
                    }
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`recv_timeout(ch, timeout_ms)` expects 2 arguments");
                        return (Type::Option(Box::new(Type::I64)), 0);
                    }
                    let (cty, _) = check_expr(&args[0].expr, None, env, ctx, diags, info);
                    let (tty, _) = check_expr(&args[1].expr, Some(&Type::I64), env, ctx, diags, info);
                    if !tty.matches(&Type::I64) {
                        err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`recv_timeout` timeout_ms expects i64, got {}", tty.display()));
                    }
                    if let Type::Chan(elem) = cty {
                        if *elem == Type::Unknown {
                            let inferred = match expected {
                                Some(Type::Option(inner)) if **inner != Type::Unknown => (**inner).clone(),
                                _ => Type::I64,
                            };
                            refine_var_type(&args[0].expr, &Type::Chan(Box::new(inferred.clone())), env, info);
                            return (Type::Option(Box::new(inferred)), 0);
                        }
                        return (Type::Option(elem), 0);
                    }
                    err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`recv_timeout` expects a channel, got {}", cty.display()));
                    return (Type::Option(Box::new(Type::I64)), 0);
                }
                "parallel_map" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "par", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`parallel_map` requires `needs { par }` on enclosing function");
                    }
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`parallel_map(xs, f)` expects 2 arguments");
                        return (Type::List(Box::new(Type::Unknown)), 0);
                    }
                    let (lty, lreg) = check_expr(&args[0].expr, None, env, ctx, diags, info);
                    if lreg > 0 {
                        err(diags, "arena_escape", args[0].expr.line, ctx.func, "cannot pass arena-allocated list to `parallel_map`");
                    }
                    if let Type::List(elem) = lty {
                        let (out_ty, _) = check_callback(&args[1].expr, &elem, true, env, ctx, diags, info);
                        if !ctx.in_spec && is_linear(&out_ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                            err(
                                diags,
                                "linear_in_collection",
                                expr.line,
                                ctx.func,
                                format!("cannot store linear type {} in list `[{}]`", out_ty.display(), out_ty.display()),
                            );
                        }
                        return (Type::List(Box::new(out_ty)), 0);
                    }
                    err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`parallel_map` expects a list, got {}", lty.display()));
                    return (Type::List(Box::new(Type::Unknown)), 0);
                }
                "parallel_map_with" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "par", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`parallel_map_with` requires `needs { par }` on enclosing function");
                    }
                    if args.len() != 3 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`parallel_map_with(xs, workers, f)` expects 3 arguments");
                        return (Type::List(Box::new(Type::Unknown)), 0);
                    }
                    let (lty, lreg) = check_expr(&args[0].expr, None, env, ctx, diags, info);
                    if lreg > 0 {
                        err(diags, "arena_escape", args[0].expr.line, ctx.func, "cannot pass arena-allocated list to `parallel_map_with`");
                    }
                    let (wty, _) = check_expr(&args[1].expr, Some(&Type::I64), env, ctx, diags, info);
                    if !wty.matches(&Type::I64) {
                        err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`parallel_map_with` workers expects i64, got {}", wty.display()));
                    }
                    if let Type::List(elem) = lty {
                        let (out_ty, _) = check_callback(&args[2].expr, &elem, true, env, ctx, diags, info);
                        if !ctx.in_spec && is_linear(&out_ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                            err(
                                diags,
                                "linear_in_collection",
                                expr.line,
                                ctx.func,
                                format!("cannot store linear type {} in list `[{}]`", out_ty.display(), out_ty.display()),
                            );
                        }
                        return (Type::List(Box::new(out_ty)), 0);
                    }
                    err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`parallel_map_with` expects a list, got {}", lty.display()));
                    return (Type::List(Box::new(Type::Unknown)), 0);
                }
                "parallel_sum" => {
                    if !ctx.in_spec && !has_cap(ctx.needs, "par", info) {
                        err(diags, "missing_capability", expr.line, ctx.func, "`parallel_sum` requires `needs { par }` on enclosing function");
                    }
                    if args.len() != 2 {
                        err(diags, "arity_mismatch", expr.line, ctx.func, "`parallel_sum(n, f)` expects 2 arguments");
                        return (Type::I64, 0);
                    }
                    let (nty, _) = check_expr(&args[0].expr, Some(&Type::I64), env, ctx, diags, info);
                    if !nty.matches(&Type::I64) {
                        err(diags, "type_mismatch", args[0].expr.line, ctx.func, format!("`parallel_sum` count expects i64, got {}", nty.display()));
                    }
                    let (rty, _) = check_callback(&args[1].expr, &Type::I64, true, env, ctx, diags, info);
                    if !rty.matches(&Type::I64) {
                        err(diags, "type_mismatch", args[1].expr.line, ctx.func, format!("`parallel_sum` worker must return i64, got {}", rty.display()));
                    }
                    return (Type::I64, 0);
                }
                _ => {}
            }

            if name == "None" {
                return (Type::Option(Box::new(Type::Unknown)), 0);
            }
            if let Some((ename, vdef)) = find_unique_variant(&info.mono.concrete_enums, name) {
                let ename = ename.to_string();
                let vfields = vdef.fields.clone();
                if args.len() != vfields.len() {
                    err(diags, "arity_mismatch", expr.line, ctx.func, format!("variant `{ename}.{name}` expects {} arg(s), got {}", vfields.len(), args.len()));
                }
                let mut max_reg = 0;
                let inflight_mark = info.in_flight_linear.len();
                for (a, exp) in args.iter().zip(&vfields) {
                    let (aty, areg) = check_expr(&a.expr, Some(exp), env, ctx, diags, info);
                    max_reg = max_reg.max(areg);
                    if !aty.matches(exp) {
                        err(diags, "type_mismatch", a.expr.line, ctx.func, format!("variant `{ename}.{name}` expects {}, got {}", exp.display(), aty.display()));
                    }
                    if !ctx.in_spec && is_linear(&aty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                        if let ExprKind::Var(v) = &a.expr.kind {
                            move_var_in_env(v, a.expr.line, true, env, ctx, diags);
                        }
                        info.in_flight_linear.push(ctx.loop_depth);
                    }
                }
                info.in_flight_linear.truncate(inflight_mark);
                return (Type::Enum(ename), max_reg);
            }

            let resolved_fn = info.resolve_func_name(name, ctx);
            if let Some(ref resolved_name) = resolved_fn
                && let Some(template) = info.mono.generic_funcs.get(resolved_name.as_str()).cloned()
            {
                let concrete_args = if !targs.is_empty() {
                    targs
                        .iter()
                        .map(|t| info.resolve_ty(t, expr.line, ctx.func, diags))
                        .collect::<Vec<_>>()
                } else {
                    let mut bindings: HashMap<String, Type> = HashMap::new();
                    if let Some(exp) = expected {
                        info.mono.unify_type(&template.ret, exp, &template.type_params, &mut bindings);
                    }
                    for pass in 0..2 {
                        for (a, p) in args.iter().zip(&template.params) {
                            if pass == 0 && (is_untyped_int_expr(&a.expr) || is_untyped_float_expr(&a.expr)) {
                                continue;
                            }
                            if type_contains_param(&p.ty, &template.type_params) {
                                if template.type_params.iter().all(|tp| bindings.get(tp).is_some_and(|t| !type_has_unknown(t))) {
                                    break;
                                }
                                let p_hint = substitute_partial_type(&p.ty, &bindings, &template.type_params);
                                let hint_opt = if p_hint == Type::Unknown { None } else { Some(&p_hint) };
                                let aty = probe_expr_type(&a.expr, hint_opt, env, ctx, info);
                                info.mono.unify_type(&p.ty, &aty, &template.type_params, &mut bindings);
                            }
                        }
                    }
                    let mut out = Vec::with_capacity(template.type_params.len());
                    for tp in &template.type_params {
                        if let Some(t) = bindings.get(tp) {
                            out.push(resolve_concrete_generics(t, expr.line, ctx.func, diags, info));
                        } else {
                            err(diags, "type_mismatch", expr.line, ctx.func, format!("cannot infer type parameter `{tp}` for generic function `{name}`"));
                            return (Type::I64, 0);
                        }
                    }
                    out
                };
                if concrete_args.iter().any(type_has_unknown) {
                    err(diags, "type_mismatch", expr.line, ctx.func, format!("cannot infer concrete type arguments for `{name}`"));
                    return (Type::I64, 0);
                }
                let mut bounds_ok = true;
                for (tp, bounds) in &template.type_bounds {
                    if let Some(pos) = template.type_params.iter().position(|p| p == tp) {
                        if let Some(arg_ty) = concrete_args.get(pos) {
                            let satisfies = |tr: &str| -> bool {
                                match arg_ty {
                                    Type::Struct(sn) => {
                                        info.trait_impls.contains(&(sn.clone(), tr.to_string()))
                                            || info.mono.reverse_struct.get(sn).is_some_and(|(base, _)| {
                                                info.generic_trait_impls.contains(&(base.clone(), tr.to_string()))
                                            })
                                    }
                                    Type::Enum(en) => info.trait_impls.contains(&(en.clone(), tr.to_string())),
                                    _ => false,
                                }
                            };
                            for tr in bounds {
                                if !satisfies(tr) {
                                    bounds_ok = false;
                                    err(
                                        diags,
                                        "trait_bound_unsatisfied",
                                        expr.line,
                                        ctx.func,
                                        format!(
                                            "type `{}` does not implement trait `{tr}` required by `{name}`",
                                            arg_ty.display()
                                        ),
                                    );
                                }
                            }
                        }
                    }
                }
                if !bounds_ok {
                    let mut map = HashMap::new();
                    for (p, a) in template.type_params.iter().zip(&concrete_args) {
                        map.insert(p.clone(), a.clone());
                    }
                    let ret = crate::mono::subst_type(&template.ret, &map);
                    return (ret, 0);
                }
                match info.mono.instantiate_func(resolved_name, &concrete_args, &mut info.info.expr_types) {
                    Ok(mangled) => {
                        info.insert_call_target(expr.id, mangled.clone());
                        let callee = info.mono.concrete_funcs.get_arc(&mangled).unwrap();
                        return check_call_args_against_params(&mangled, &callee, None, args, expr.id, expr.line, env, ctx, diags, info);
                    }
                    Err(msg) => {
                        err(diags, "type_mismatch", expr.line, ctx.func, msg);
                        return (Type::I64, 0);
                    }
                }
            }
            if !targs.is_empty() {
                err(diags, "type_mismatch", expr.line, ctx.func, format!("function `{name}` does not take type arguments"));
            }

            let callee = if let Some(f) = resolved_fn
                .as_deref()
                .and_then(|r| info.mono.concrete_funcs.get_arc(r))
                .or_else(|| library::function(info, name))
            {
                info.insert_call_target(expr.id, f.name.clone());
                f
            } else if let Some(command) = Command::lookup(name) {
                if ctx.in_spec {
                    err(diags, "impure_contract", expr.line, ctx.func, format!("`{name}` cannot be used in a contract or invariant"));
                }
                Arc::new(command.signature(name))
            } else if info.priv_func_names.contains(name) {
                err(diags, "private_function", expr.line, ctx.func, format!("cannot call private function `{name}` outside its defining module"));
                return (Type::I64, 0);
            } else {
                err(diags, "unbound_name", expr.line, ctx.func, format!("unknown function `{name}`"));
                return (Type::Error, 0);
            };
            check_call_args_against_params(name, &callee, None, args, expr.id, expr.line, env, ctx, diags, info)
            }
            check_call_inner(expr, name, targs, args, expected, env, ctx, diags, info)
        }
        ExprKind::If(cond, then_e, else_opt) => {
            let (cty, _) = check_expr(cond, Some(&Type::Bool), env, ctx, diags, info);
            if !cty.matches(&Type::Bool) {
                err(diags, "type_mismatch", cond.line, ctx.func, format!("if condition must be bool, got {}", cty.display()));
            }
            let Some(else_e) = else_opt else {
                err(diags, "missing_else", expr.line, ctx.func, "`if` expression requires an `else` branch");
                let tx = env.begin_tx();
                let res = check_expr(then_e, expected, env, ctx, diags, info);
                env.rollback_tx(tx);
                return res;
            };
            let then_moved = std::cell::RefCell::new(HashMap::new());
            let else_moved = std::cell::RefCell::new(HashMap::new());
            let eval_arm = |arm_e: &Expr,
                            arm_expected: Option<&Type>,
                            arm_moved: &std::cell::RefCell<HashMap<usize, (String, bool)>>,
                            env: &mut VarEnv,
                            diags: &mut Vec<Diagnostic>,
                            info: &mut CheckInfo|
             -> ((Type, usize), Option<BranchDelta>) {
                let arm_ctx = CheckCtx { moved_outer: Some(arm_moved), ..*ctx };
                let tx = env.begin_tx();
                let (ty, reg) = check_expr(arm_e, arm_expected, env, &arm_ctx, diags, info);
                if !ctx.in_spec && is_linear(&ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                    if let ExprKind::Var(v) = &arm_e.kind {
                        move_var_in_env(v, arm_e.line, true, env, &arm_ctx, diags);
                    }
                }
                let delta = if !expr_always_diverges(arm_e) {
                    Some(capture_branch_delta(env, &tx, ctx.loop_depth))
                } else {
                    None
                };
                env.rollback_tx(tx);
                ((ty, reg), delta)
            };
            let (((tt, tr), then_delta), ((et, er), else_delta)) = if expected.is_some() {
                let t = eval_arm(then_e, expected, &then_moved, env, diags, info);
                let e = eval_arm(else_e, expected, &else_moved, env, diags, info);
                (t, e)
            } else if is_untyped_int_expr(then_e) && !is_untyped_int_expr(else_e) {
                let e = eval_arm(else_e, None, &else_moved, env, diags, info);
                let th = if e.0.0.is_int() { Some(&e.0.0) } else { None };
                let t = eval_arm(then_e, th, &then_moved, env, diags, info);
                (t, e)
            } else if is_untyped_float_expr(then_e) && !is_untyped_float_expr(else_e) {
                let e = eval_arm(else_e, None, &else_moved, env, diags, info);
                let th = if e.0.0.is_float() { Some(&e.0.0) } else { None };
                let t = eval_arm(then_e, th, &then_moved, env, diags, info);
                (t, e)
            } else if is_untyped_chan_expr(then_e) && !is_untyped_chan_expr(else_e) {
                let e = eval_arm(else_e, None, &else_moved, env, diags, info);
                let th = matches!(e.0.0, Type::Chan(_)).then_some(&e.0.0);
                let t = eval_arm(then_e, th, &then_moved, env, diags, info);
                (t, e)
            } else if is_partially_untyped_expr(then_e) && !is_partially_untyped_expr(else_e) {
                let e = eval_arm(else_e, None, &else_moved, env, diags, info);
                let th = if e.0.0 != Type::Unknown { Some(&e.0.0) } else { None };
                let t = eval_arm(then_e, th, &then_moved, env, diags, info);
                (t, e)
            } else {
                let t = eval_arm(then_e, None, &then_moved, env, diags, info);
                let eh = if t.0.0 != Type::Unknown { Some(&t.0.0) } else { None };
                let e = eval_arm(else_e, eh, &else_moved, env, diags, info);
                (t, e)
            };
            let t_div = expr_always_diverges(then_e);
            let e_div = expr_always_diverges(else_e);
            if let Some(ref delta) = then_delta {
                apply_branch_delta(env, delta, info);
            }
            if let Some(ref delta) = else_delta {
                apply_branch_delta(env, delta, info);
            }
            if !(t_div && e_div) {
                merge_two_branch_moves(
                    env,
                    &then_moved.borrow(),
                    &else_moved.borrow(),
                    t_div,
                    e_div,
                    expr.line,
                    ctx,
                    diags,
                );
            }
            if !tt.matches(&et) {
                err(
                    diags,
                    "type_mismatch",
                    expr.line,
                    ctx.func,
                    format!("`if` branches must have the same type, got {} and {}", tt.display(), et.display()),
                );
            }
            let merged_ty = merge_type(&tt, &et);
            propagate_concrete_branch_type(then_e, &merged_ty, info);
            propagate_concrete_branch_type(else_e, &merged_ty, info);
            (merged_ty, tr.max(er))
        }
        ExprKind::Match(scrutinee, arms) => check_match_expr(expr.id, expr.line, scrutinee, arms, expected, env, ctx, diags, info),
        ExprKind::Lock { mutex, binding, is_mut, stmts, value } => {
            if ctx.in_spec {
                err(diags, "impure_contract", expr.line, ctx.func, "cannot use `lock` inside a contract or invariant");
            }
            let (mty, _) = check_expr(mutex, None, env, ctx, diags, info);
            let inner_ty = match mty {
                Type::Mutex(inner) => *inner,
                Type::Unknown => Type::Unknown,
                other => {
                    err(
                        diags,
                        "type_mismatch",
                        mutex.line,
                        ctx.func,
                        format!("`lock` expects a `Mutex<T>`, got {}", other.display()),
                    );
                    Type::Unknown
                }
            };
            let lock_key = lock_target_key(mutex);
            let pushed = if let Some(ref key) = lock_key {
                if info.locked_targets.iter().any(|k| k == key) {
                    err(
                        diags,
                        "mutex_reentrant_lock",
                        expr.line,
                        ctx.func,
                        format!("cannot lock `{key}` while it is already locked in an enclosing `lock` block"),
                    );
                    false
                } else {
                    info.locked_targets.push(key.clone());
                    true
                }
            } else {
                false
            };
            let bind_block_id = info.alloc_block_id();
            let body_block_id = info.alloc_block_id();
            if !*is_mut {
                info.insert_readonly_lock_block(bind_block_id);
            }
            let inner_moved = std::cell::RefCell::new(HashMap::new());
            let inner_ctx = CheckCtx { block_id: body_block_id, moved_outer: Some(&inner_moved), ..*ctx };
            let inner_tx = env.begin_tx();
            insert_var(
                env,
                binding.clone(),
                VarState {
                    inferred_collection: None,
                    ty: inner_ty,
                    owned: false,
                    mutable: *is_mut,
                    moved: false,
                    linear: false,
                    region: 0,
                    scope_depth: ctx.arena_depth,
                    created_block_id: bind_block_id,
                    live_loop_depth: ctx.loop_depth,
                deferred_moved: false,
                scoped: false,
                readonly: false,
                assigned_linear_depth: 0,
                    binding_id: info.alloc_binding_id(),
                },
            );
            let returned = check_block(stmts, env, &inner_ctx, diags, info);
            let (vty, vreg) = if let Some(v) = value {
                let (t, r) = check_expr(v, expected, env, &inner_ctx, diags, info);
                if !ctx.in_spec && is_linear(&t, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                    if let ExprKind::Var(vn) = &v.kind {
                        move_var_in_env(vn, v.line, true, env, &inner_ctx, diags);
                    }
                }
                (t, r)
            } else if returned {
                (expected.cloned().unwrap_or(Type::Unknown), 0)
            } else {
                (Type::Void, 0)
            };
            if pushed {
                info.locked_targets.pop();
            }
            let delta = if !returned {
                let touched = env.touched_keys_since(&inner_tx);
                check_block_local_linear_touched(env, &touched, body_block_id, expr.line, ctx, "`lock` expression", diags, info);
                Some(capture_branch_delta_from_touched(env, touched, ctx.loop_depth))
            } else {
                None
            };
            env.rollback_tx(inner_tx);
            if let Some(ref delta) = delta {
                apply_branch_delta(env, delta, info);
                apply_single_block_moves(env, &inner_moved.borrow(), ctx);
            }
            (vty, vreg)
        }
        ExprKind::Pipe(lhs, rhs) => {
            let (name, targs, args) = match &rhs.kind {
                ExprKind::Call(n, ta, a) => (n.clone(), ta.clone(), a.clone()),
                ExprKind::Var(n) => (n.clone(), Vec::new(), Vec::new()),
                _ => {
                    err(diags, "type_mismatch", rhs.line, ctx.func, "right side of `|>` must be a function name or call");
                    return (Type::Unknown, 0);
                }
            };
            if is_known_free_callable(&name, ctx, info) || !targs.is_empty() {
                let mut full_args = Vec::with_capacity(args.len() + 1);
                full_args.push(CallArg { is_move: false, is_mut: false, expr: (**lhs).clone() });
                full_args.extend(args);
                let call_expr = Expr { id: expr.id, kind: ExprKind::Call(name, targs, full_args), line: expr.line };
                check_expr(&call_expr, expected, env, ctx, diags, info)
            } else {
                info.insert_pipe_as_method(expr.id);
                let method_expr = Expr { id: expr.id, kind: ExprKind::MethodCall(lhs.clone(), name, args), line: expr.line };
                check_expr(&method_expr, expected, env, ctx, diags, info)
            }
        }
        ExprKind::Old(inner) => {
            if !ctx.in_ensures {
                err(diags, "invalid_old", expr.line, ctx.func, "`old(...)` is only allowed inside `ensures` or loop `invariant` clauses");
            }
            let mut old_env = ctx.old_env.cloned().unwrap_or_default();
            let old_ctx = CheckCtx { in_ensures: false, old_env: None, ..*ctx };
            check_expr(inner, expected, &mut old_env, &old_ctx, diags, info)
        }
        ExprKind::Quantifier { var, start, end, body, .. } => {
            let (st, et) = if is_untyped_int_expr(start) && !is_untyped_int_expr(end) {
                let (et, _) = check_expr(end, None, env, ctx, diags, info);
                let sh = if et.is_int() { Some(&et) } else { None };
                let (st, _) = check_expr(start, sh, env, ctx, diags, info);
                (st, et)
            } else {
                let (st, _) = check_expr(start, None, env, ctx, diags, info);
                let eh = if st.is_int() { Some(&st) } else { None };
                let (et, _) = check_expr(end, eh, env, ctx, diags, info);
                (st, et)
            };
            if (!st.is_int() && st != Type::Unknown)
                || (!et.is_int() && et != Type::Unknown)
                || !st.matches(&et)
            {
                err(
                    diags,
                    "type_mismatch",
                    expr.line,
                    ctx.func,
                    format!("quantifier range bounds must be matching integer types, got {} and {}", st.display(), et.display()),
                );
            }
            let elem_ty = if st.is_int() {
                st
            } else if et.is_int() {
                et
            } else {
                Type::I64
            };
            let q_block_id = info.alloc_block_id();
            let q_moved = std::cell::RefCell::new(HashMap::new());
            let q_var_state = VarState {
                inferred_collection: None,
                ty: elem_ty,
                owned: false,
                mutable: false,
                moved: false,
                linear: false,
                region: 0,
                scope_depth: ctx.arena_depth,
                created_block_id: q_block_id,
                live_loop_depth: ctx.loop_depth + 1,
                deferred_moved: false,
                scoped: false,
                readonly: false,
                assigned_linear_depth: 0,
                binding_id: info.alloc_binding_id(),
            };
            let q_old_env = if ctx.in_spec {
                ctx.old_env.map(|oe| {
                    let mut m = oe.clone();
                    m.insert(var.clone(), q_var_state.clone());
                    m
                })
            } else {
                None
            };
            let q_ctx = CheckCtx {
                loop_depth: ctx.loop_depth + 1,
                break_depth: 0,
                block_id: q_block_id,
                moved_outer: Some(&q_moved),
                loop_breaks: None,
                old_env: q_old_env.as_ref().or(ctx.old_env),
                ..*ctx
            };
            let q_tx = env.begin_tx();
            insert_var(env, var.clone(), q_var_state);
            let (bty, _) = check_expr(body, Some(&Type::Bool), env, &q_ctx, diags, info);
            let touched = env.touched_keys_since(&q_tx);
            check_loop_local_linear_touched(env, &touched, q_block_id, q_ctx.loop_depth, expr.line, ctx, "quantifier", diags, info);
            check_loop_refined_linear_overwrite_touched(q_ctx.loop_depth, env, &touched, expr.line, ctx, diags, info);
            let q_delta = capture_branch_delta_from_touched(env, touched, ctx.loop_depth);
            env.rollback_tx(q_tx);
            apply_branch_delta(env, &q_delta, info);
            apply_true_moves(env, &q_moved.borrow(), ctx);
            if !bty.matches(&Type::Bool) {
                err(
                    diags,
                    "type_mismatch",
                    body.line,
                    ctx.func,
                    format!("quantifier body must be bool, got {}", bty.display()),
                );
            }
            (Type::Bool, 0)
        }
        ExprKind::Try(inner) => {
            let (ity, ireg) = check_expr(inner, None, env, ctx, diags, info);
            if !ctx.in_spec && is_linear(&ity, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                if let ExprKind::Var(v) = &inner.kind {
                    move_var_in_env(v, expr.line, true, env, ctx, diags);
                }
            }
            if ctx.in_spec {
                err(diags, "invalid_try", expr.line, ctx.func, "cannot use `?` inside a contract or invariant");
                return (Type::Unknown, 0);
            }
            if ctx.in_defer {
                err(diags, "invalid_try", expr.line, ctx.func, "cannot use `?` inside `defer`");
                return (Type::Unknown, 0);
            }
            match ity {
                Type::Result(ok_ty, err_ty) => {
                    if !ctx.in_test {
                        match ctx.ret_ty {
                            Type::Result(_, fn_err_ty) => {
                                if !err_ty.matches(fn_err_ty) {
                                    err(
                                        diags,
                                        "invalid_try",
                                        expr.line,
                                        ctx.func,
                                        format!("`?` error type mismatch: expression has error {}, enclosing function returns error {}", err_ty.display(), fn_err_ty.display()),
                                    );
                                }
                            }
                            other => {
                                err(
                                    diags,
                                    "invalid_try",
                                    expr.line,
                                    ctx.func,
                                    format!("`?` on Result requires enclosing function to return Result<..., {}>, but returns {}", err_ty.display(), other.display()),
                                );
                            }
                        }
                    }
                    if ireg > 0 && !err_ty.is_scalar() {
                        err(diags, "arena_escape", expr.line, ctx.func, "`?` early return cannot return arena-allocated error outside its `arena` block");
                    }
                    check_linear_consumed(env, expr.line, ctx, diags, info);
                    check_inflight_linear(&info.in_flight_linear, 0, expr.line, ctx.func, "use `?`", diags);
                    let reg = if ok_ty.is_scalar() { 0 } else { ireg };
                    (*ok_ty, reg)
                }
                Type::Option(some_ty) => {
                    if !ctx.in_test && !matches!(ctx.ret_ty, Type::Option(_)) {
                        err(
                            diags,
                            "invalid_try",
                            expr.line,
                            ctx.func,
                            format!("`?` on Option requires enclosing function to return Option<...>, but returns {}", ctx.ret_ty.display()),
                        );
                    }
                    check_linear_consumed(env, expr.line, ctx, diags, info);
                    check_inflight_linear(&info.in_flight_linear, 0, expr.line, ctx.func, "use `?`", diags);
                    let reg = if some_ty.is_scalar() { 0 } else { ireg };
                    (*some_ty, reg)
                }
                other => {
                    err(diags, "invalid_try", expr.line, ctx.func, format!("`?` operator requires Result<T, E> or Option<T>, got {}", other.display()));
                    (Type::Unknown, 0)
                }
            }
        }
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn check_match_expr(
    _expr_id: usize,
    line: usize,
    scrutinee: &Expr,
    arms: &[MatchExprArm],
    expected: Option<&Type>,
    env: &mut VarEnv,
    ctx: &CheckCtx,
    diags: &mut Vec<Diagnostic>,
    info: &mut CheckInfo,
) -> (Type, usize) {
    let (sty, sreg) = check_expr(scrutinee, None, env, ctx, diags, info);
    if is_linear(&sty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
        if let ExprKind::Var(v) = &scrutinee.kind {
            move_var_in_env(v, line, true, env, ctx, diags);
        }
    }
    let mut covered_variants: HashSet<String> = HashSet::new();
    let mut covered_bools: HashSet<bool> = HashSet::new();
    let mut has_wildcard = false;
    let mut arm_bindings: Vec<(usize, Vec<(String, VarState)>)> = Vec::with_capacity(arms.len());

    for arm in arms {
        let arm_block_id = info.alloc_block_id();
        let mut binds_vec: Vec<(String, VarState)> = Vec::new();
        match &arm.pattern {
            Pattern::Wildcard => {
                if !ctx.in_spec
                    && uncovered_variants_have_linear(
                        &sty,
                        &covered_variants,
                        &info.mono.concrete_structs,
                        &info.mono.concrete_enums,
                        &info.type_props,
                    )
                {
                    linear_error(
                        diags,
                        arm.line,
                        ctx.func,
                        ctx.current_module,
                        &sty,
                        info,
                        format!("cannot discard linear value ({}) with `_`", sty.display()),
                    );
                }
                has_wildcard = true;
            }
            Pattern::Bool(b) => {
                if !sty.matches(&Type::Bool) {
                    err(diags, "type_mismatch", arm.line, ctx.func, format!("bool pattern on non-bool type {}", sty.display()));
                }
                covered_bools.insert(*b);
            }
            Pattern::Int(n) => {
                check_int_range(*n, &sty, arm.line, ctx.func, diags);
                if !sty.is_int() && sty != Type::Unknown {
                    err(diags, "type_mismatch", arm.line, ctx.func, format!("int pattern on non-integer type {}", sty.display()));
                }
            }
            Pattern::Variant(opt_e, vname, binds) => match &sty {
                Type::Result(ok_ty, err_ty) => {
                    if let Some(given_e) = opt_e {
                        if given_e != "Result" {
                            err(diags, "type_mismatch", arm.line, ctx.func, format!("pattern `{given_e}.{vname}` does not match Result"));
                        }
                    }
                    let expected_ty = match vname.as_str() {
                        "Ok" => Some(ok_ty.as_ref()),
                        "Err" => Some(err_ty.as_ref()),
                        _ => None,
                    };
                    if let Some(bty) = expected_ty {
                        if binds.is_empty() && *bty == Type::Void {
                        } else if binds.len() != 1 {
                            err(diags, "arity_mismatch", arm.line, ctx.func, format!("variant `Result.{vname}` has 1 payload, pattern binds {}", binds.len()));
                        } else {
                            let breg = if bty.is_scalar() { 0 } else { sreg };
                            let linear = is_linear(bty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props);
                            if binds[0] == "_" {
                                if linear {
                                    linear_error(diags, arm.line, ctx.func, ctx.current_module, bty, info, format!("cannot discard linear payload ({}) with `_`", bty.display()));
                                }
                            } else {
                                binds_vec.push((
                                    binds[0].clone(),
                                    VarState {
                                        inferred_collection: None,
                                        ty: bty.clone(),
                                        owned: true,
                                        mutable: true,
                                        moved: false,
                                        linear,
                                        region: breg,
                                        scope_depth: ctx.arena_depth,
                                        created_block_id: arm_block_id,
                                        live_loop_depth: ctx.loop_depth,
                deferred_moved: false,
                scoped: false,
                readonly: false,
                assigned_linear_depth: 0,
                                        binding_id: info.alloc_binding_id(),
                                    },
                                ));
                            }
                        }
                        covered_variants.insert(vname.clone());
                    } else {
                        err(diags, "unknown_variant", arm.line, ctx.func, format!("Result has no variant `{vname}` (expected Ok or Err)"));
                    }
                }
                Type::Option(inner_ty) => {
                    if let Some(given_e) = opt_e {
                        if given_e != "Option" {
                            err(diags, "type_mismatch", arm.line, ctx.func, format!("pattern `{given_e}.{vname}` does not match Option"));
                        }
                    }
                    match vname.as_str() {
                        "Some" => {
                            if binds.len() != 1 {
                                err(diags, "arity_mismatch", arm.line, ctx.func, format!("variant `Option.Some` has 1 payload, pattern binds {}", binds.len()));
                            } else {
                                let breg = if inner_ty.is_scalar() { 0 } else { sreg };
                                let linear = is_linear(inner_ty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props);
                                if binds[0] == "_" {
                                    if linear {
                                        linear_error(diags, arm.line, ctx.func, ctx.current_module, inner_ty, info, format!("cannot discard linear payload ({}) with `_`", inner_ty.display()));
                                    }
                                } else {
                                    binds_vec.push((
                                        binds[0].clone(),
                                        VarState {
                                            inferred_collection: None,
                                            ty: inner_ty.as_ref().clone(),
                                            owned: true,
                                            mutable: true,
                                            moved: false,
                                            linear,
                                            region: breg,
                                            scope_depth: ctx.arena_depth,
                                            created_block_id: arm_block_id,
                                            live_loop_depth: ctx.loop_depth,
                deferred_moved: false,
                scoped: false,
                readonly: false,
                assigned_linear_depth: 0,
                                            binding_id: info.alloc_binding_id(),
                                        },
                                    ));
                                }
                            }
                            covered_variants.insert("Some".into());
                        }
                        "None" => {
                            if !binds.is_empty() {
                                err(diags, "arity_mismatch", arm.line, ctx.func, format!("variant `Option.None` has 0 payloads, pattern binds {}", binds.len()));
                            }
                            covered_variants.insert("None".into());
                        }
                        _ => {
                            err(diags, "unknown_variant", arm.line, ctx.func, format!("Option has no variant `{vname}` (expected Some or None)"));
                        }
                    }
                }
                Type::Enum(ename) => {
                    if let Some(given_e) = opt_e {
                        if given_e != ename {
                            err(diags, "type_mismatch", arm.line, ctx.func, format!("pattern `{given_e}.{vname}` does not match enum `{ename}`"));
                        }
                    }
                    if let Some(edef) = info.mono.concrete_enums.get(ename.as_str()).cloned() {
                        if let Some(vdef) = edef.variants.iter().find(|v| v.name == *vname) {
                            if binds.len() != vdef.fields.len() {
                                err(
                                    diags,
                                    "arity_mismatch",
                                    arm.line,
                                    ctx.func,
                                    format!("variant `{ename}.{vname}` has {} payload(s), pattern binds {}", vdef.fields.len(), binds.len()),
                                );
                            }
                            let mut seen_binds: HashSet<&str> = HashSet::new();
                            for (bname, bty) in binds.iter().zip(&vdef.fields) {
                                let breg = if bty.is_scalar() { 0 } else { sreg };
                                let linear = is_linear(bty, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props);
                                if bname == "_" {
                                    if linear {
                                        linear_error(diags, arm.line, ctx.func, ctx.current_module, bty, info, format!("cannot discard linear payload ({}) with `_`", bty.display()));
                                    }
                                } else if !seen_binds.insert(bname.as_str()) {
                                    err(diags, "duplicate_binding", arm.line, ctx.func, format!("duplicate binding `{bname}` in pattern `{ename}.{vname}`"));
                                } else {
                                    binds_vec.push((
                                        bname.clone(),
                                        VarState {
                                            inferred_collection: None,
                                            ty: bty.clone(),
                                            owned: true,
                                            mutable: true,
                                            moved: false,
                                            linear,
                                            region: breg,
                                            scope_depth: ctx.arena_depth,
                                            created_block_id: arm_block_id,
                                            live_loop_depth: ctx.loop_depth,
                deferred_moved: false,
                scoped: false,
                readonly: false,
                assigned_linear_depth: 0,
                                            binding_id: info.alloc_binding_id(),
                                        },
                                    ));
                                }
                            }
                            covered_variants.insert(vname.clone());
                        } else {
                            err(diags, "unknown_variant", arm.line, ctx.func, format!("enum `{ename}` has no variant `{vname}`"));
                        }
                    }
                }
                _ => {
                    err(diags, "type_mismatch", arm.line, ctx.func, format!("variant pattern `{vname}` on non-enum type {}", sty.display()));
                }
            },
        }
        arm_bindings.push((arm_block_id, binds_vec));
    }

    if !has_wildcard {
        match &sty {
            Type::Result(_, _) => {
                let missing: Vec<&str> = ["Ok", "Err"].into_iter().filter(|v| !covered_variants.contains(*v)).collect();
                if !missing.is_empty() {
                    err(diags, "non_exhaustive_match", line, ctx.func, format!("non-exhaustive match on `Result`: missing {}", missing.join(", ")));
                }
            }
            Type::Option(_) => {
                let missing: Vec<&str> = ["Some", "None"].into_iter().filter(|v| !covered_variants.contains(*v)).collect();
                if !missing.is_empty() {
                    err(diags, "non_exhaustive_match", line, ctx.func, format!("non-exhaustive match on `Option`: missing {}", missing.join(", ")));
                }
            }
            Type::Enum(ename) => {
                if let Some(edef) = info.mono.concrete_enums.get(ename.as_str()) {
                    let missing: Vec<&str> = edef
                        .variants
                        .iter()
                        .filter(|v| !covered_variants.contains(&v.name))
                        .map(|v| v.name.as_str())
                        .collect();
                    if !missing.is_empty() {
                        err(diags, "non_exhaustive_match", line, ctx.func, format!("non-exhaustive match on `{ename}`: missing {}", missing.join(", ")));
                    }
                }
            }
            Type::Bool => {
                if !covered_bools.contains(&true) || !covered_bools.contains(&false) {
                    err(diags, "non_exhaustive_match", line, ctx.func, "non-exhaustive match on `bool`");
                }
            }
            _ => {
                err(diags, "non_exhaustive_match", line, ctx.func, format!("non-exhaustive match on `{}`: add `_` arm", sty.display()));
            }
        }
    }

    let mut arm_order: Vec<usize> = (0..arms.len()).collect();
    if expected.is_none() {
        if let Some(typed_idx) = arms.iter().position(|a| {
            a.value.as_ref().is_some_and(|v| {
                !is_untyped_int_expr(v)
                    && !is_untyped_float_expr(v)
                    && !is_partially_untyped_expr(v)
            })
        }) {
            arm_order.retain(|&i| i != typed_idx);
            arm_order.insert(0, typed_idx);
        }
    }

    let mut result_ty: Option<Type> = expected.cloned();
    let mut max_reg = 0usize;
    let mut non_ret_moves: Vec<HashMap<usize, (String, bool)>> = Vec::new();
    let mut fallthrough_deltas: Vec<BranchDelta> = Vec::new();
    for idx in arm_order {
        let arm = &arms[idx];
        let (arm_block_id, binds_vec) = &arm_bindings[idx];
        let arm_moved = std::cell::RefCell::new(HashMap::new());
        let arm_old_env = if ctx.in_spec {
            ctx.old_env.map(|oe| {
                let mut m = oe.clone();
                for (b, st) in binds_vec {
                    m.insert(b.clone(), st.clone());
                }
                m
            })
        } else {
            None
        };
        let arm_ctx = CheckCtx {
            block_id: *arm_block_id,
            moved_outer: Some(&arm_moved),
            old_env: arm_old_env.as_ref().or(ctx.old_env),
            ..*ctx
        };
        let arm_tx = env.begin_tx();
        for (b, st) in binds_vec {
            insert_var(env, b.clone(), st.clone());
        }
        let arm_ret = check_block(&arm.stmts, env, &arm_ctx, diags, info);
        if !arm_ret {
            let (aty, areg) = if let Some(v) = &arm.value {
                let exp_ref = result_ty.as_ref().filter(|t| **t != Type::Unknown);
                let (vt, vr) = check_expr(v, exp_ref, env, &arm_ctx, diags, info);
                if !ctx.in_spec && is_linear(&vt, &info.mono.concrete_structs, &info.mono.concrete_enums, &info.type_props) {
                    if let ExprKind::Var(vn) = &v.kind {
                        move_var_in_env(vn, v.line, true, env, &arm_ctx, diags);
                    }
                }
                (vt, vr)
            } else {
                (Type::Void, 0)
            };
            max_reg = max_reg.max(areg);
            if let Some(ref cur) = result_ty {
                if !cur.matches(&aty) {
                    err(
                        diags,
                        "type_mismatch",
                        arm.line,
                        ctx.func,
                        format!("`match` arms must have the same type, expected {}, got {}", cur.display(), aty.display()),
                    );
                } else {
                    result_ty = Some(merge_type(cur, &aty));
                }
            } else {
                result_ty = Some(aty);
            }
            let arm_falls = !block_does_not_fallthrough(&arm.stmts)
                && !arm.value.as_deref().is_some_and(expr_always_diverges);
            if arm_falls {
                let touched = env.touched_keys_since(&arm_tx);
                check_block_local_linear_touched(env, &touched, *arm_block_id, arm.line, ctx, "`match` arm", diags, info);
                non_ret_moves.push(arm_moved.into_inner());
                fallthrough_deltas.push(capture_branch_delta_from_touched(env, touched, ctx.loop_depth));
            }
        }
        env.rollback_tx(arm_tx);
    }

    if !non_ret_moves.is_empty() {
        for delta in &fallthrough_deltas {
            apply_branch_delta(env, delta, info);
        }
        merge_multi_branch_moves(env, &non_ret_moves, line, ctx, "only some arms of `match`", diags);
    }

    let final_ty = result_ty.unwrap_or(Type::Void);
    for arm in arms {
        if let Some(v) = &arm.value {
            propagate_concrete_branch_type(v, &final_ty, info);
        }
    }
    (final_ty, max_reg)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_alias_test(source: &str, expect_alias: bool) {
        let source = format!("fn pair(mut x: i64, mut y: i64) {{ x = 4; y = y + 1 }}\n{source}");
        let tokens = crate::lexer::lex(&source).expect("lex alias test");
        let mut program = crate::parser::Parser::new(tokens).parse_program().expect("parse alias test");
        let count = assign_expr_ids(&mut program);
        let (diagnostics, _, _) = check_program(&program, count);
        assert_eq!(diagnostics.iter().any(|d| d.code == "mut_alias"), expect_alias, "{source}\n{diagnostics:?}");
        assert!(diagnostics.iter().all(|d| d.code == "mut_alias"), "{source}\n{diagnostics:?}");
    }

    #[test]
    fn mut_alias_bindings() {
        check_alias_test("fn f() { let mut xs = [10]; let mut ys = xs; pair(mut xs[0], mut ys[0]) }", true);
        check_alias_test("fn f(a: [i64], b: [i64]) { let mut x = a; let mut y = b; pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn f() { let mut xs = [10]; let mut ys = [20]; pair(mut xs[0], mut ys[0]) }", false);
        check_alias_test("fn f(mut a: [i64], mut b: [i64]) { pair(mut a[0], mut b[0]) }", false);
        check_alias_test("fn f() { let mut xs = [10]; let mut ys = xs; xs = [20]; pair(mut xs[0], mut ys[0]) }", false);
    }

    #[test]
    fn mut_alias_control_flow() {
        check_alias_test("fn f(c: bool) { let mut xs = [10]; let zs = [20]; let mut ys = if c { xs } else { zs }; pair(mut xs[0], mut ys[0]) }", true);
        check_alias_test("fn f(c: bool) { let mut xs = [10]; let mut ys = [20]; if c { ys = xs }; pair(mut xs[0], mut ys[0]) }", true);
        check_alias_test("fn f(c: bool) { let mut xs = [10]; let zs = [20]; let mut ys = match c { true => { let a = xs; a }, false => zs }; pair(mut xs[0], mut ys[0]) }", true);
        check_alias_test("fn f(c: bool) { let mut xs = [10]; let mut ys = [20]; while c { pair(mut xs[0], mut ys[0]); ys = xs; continue } }", true);
        check_alias_test("fn f(c: bool) { let mut xs = [10]; let mut ys = [20]; while c { ys = xs; break }; pair(mut xs[0], mut ys[0]) }", true);
        check_alias_test("fn f() { let mut xs = [10]; let mut ys = [20]; for i in [1, 2] { pair(mut xs[0], mut ys[0]); ys = xs } }", true);
    }

    #[test]
    fn mut_alias_calls() {
        check_alias_test("fn identity(xs: [i64]) -> [i64] { return xs } fn f() { let mut xs = [10]; let mut ys = identity(xs); pair(mut ys[0], mut xs[0]) }", true);
        check_alias_test("fn fresh(n: i64) -> [i64] { return [n] } fn f() { let mut xs = fresh(10); let mut ys = fresh(20); pair(mut xs[0], mut ys[0]) }", false);
        check_alias_test("fn f() { let mut xs = [10]; let mut ys = xs.copy(); pair(mut xs[0], mut ys[0]) }", false);
        check_alias_test("fn step(mut a: [i64], b: [i64]) {} fn f() { let mut xs = [10]; let ys = xs; step(mut xs, ys) }", true);
        check_alias_test("fn step(a: [i64], mut b: [i64]) {} fn f() { let mut xs = [10]; let ys = xs; step(ys, mut xs) }", true);
        check_alias_test("fn set(mut n: i64) -> i64 { n = 8; return n } fn step(mut n: i64, t: i64) { n = t } fn f() { let mut xs = [10]; step(mut xs[0], set(mut xs[0])) }", false);
        check_alias_test("fn set(mut xs: [i64]) -> i64 { xs[0] = 8; return 0 } fn f() -> i64 { let mut xs = [10]; return xs[set(mut xs)] }", false);
    }

    #[test]
    fn mut_alias_aggregate_assignments_and_receiver() {
        check_alias_test("struct Bag {\n    xs: [i64]\n}\nfn f() {\n let mut xs = [10]\n let mut bag = Bag(xs: [20])\n bag.xs = xs\n pair(mut xs[0], mut bag.xs[0])\n}", true);
        check_alias_test("fn f() {\n let mut xs = [10]\n let mut matrix = [[20]]\n let mut ys = matrix\n matrix[0] = xs\n pair(mut xs[0], mut ys[0][0])\n}", true);
        check_alias_test("struct Bag {\n    xs: [i64]\n}\nimpl Bag {\n    fn set(mut self, mut item: i64) { item = 4 }\n}\nfn f() {\n let mut xs = [10]\n let mut bag = Bag(xs: xs)\n bag.set(mut xs[0])\n}", true);
    }

    #[test]
    fn mut_alias_helpers_push_and_indexed_reads() {
        check_alias_test("fn wr(mut x: i64, ys: [i64]) -> i64 { x = 4; return ys[0] } fn f() -> i64 { let mut a = [10]; return wr(mut a[0], a) }", true);
        check_alias_test("fn wr(ys: [i64], mut x: i64) -> i64 { x = 4; return ys[0] } fn f() -> i64 { let mut a = [10]; return wr(a, mut a[0]) }", true);
        check_alias_test("fn share(src: [i64], mut dst: [i64]) { dst = src } fn f() { let mut a = [10]; let mut b = [20]; share(a, mut b); pair(mut a[0], mut b[0]) }", true);
        check_alias_test("fn tie(mut a: [i64], mut b: [i64]) { let xs = [10]; a = xs; b = xs } fn f() { let mut a = [1]; let mut b = [2]; tie(mut a, mut b); pair(mut a[0], mut b[0]) }", true);
        check_alias_test("fn make_share(mut a: [i64]) -> [i64] { let xs = [10]; a = xs; return xs } fn f() { let mut a = [1]; let mut b = make_share(mut a); pair(mut a[0], mut b[0]) }", true);
        check_alias_test("fn f() { let mut x = [10]; let mut rows: [[i64]] = []; rows.push(x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn f() { let mut x = [10]; let mut rows: [[i64]] = []; let mut alias_rows = rows; rows.push(x); pair(mut x[0], mut alias_rows[0][0]) }", true);
        check_alias_test("fn f() { let mut x = [10]; let mut rows: [[i64]] = []; rows.extend([x]); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn f() { let mut x = [10]; let mut m: Map<str, [i64]> = {}; m.set(\"k\", x); let mut y = m.get(\"k\").unwrap_or([]); pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn f() { let mut x = [10]; let mut rows = [1].map(|_| x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn append_vals(mut a: [i64], mut b: [i64]) { a.push(1); b.push(2) } fn f() { let mut a = [1]; let mut b = [2]; append_vals(mut a, mut b); pair(mut a[0], mut b[0]) }", false);
    }

    #[test]
    fn mut_alias_late_args_local_helpers_stale_captures_and_callbacks() {
        check_alias_test("fn pair3(mut a: i64, mut b: i64, n: i64) -> i64 { a = 4; b = 8; return a } fn tie(mut x: [i64], mut y: [i64]) -> i64 { y = x; return 0 } fn f() -> i64 { let mut x = [10]; let mut y = [20]; return pair3(mut x[0], mut y[0], tie(mut x, mut y)) }", true);
        check_alias_test("fn store(mut rows: [[i64]], v: [i64]) { let mut r = rows; r.push(v) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; store(mut rows, x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn store(rows: [[i64]], v: [i64]) { let mut r = rows; r.push(v) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; store(rows, x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn store(mut rows: [[i64]], x: [i64]) { for i in 0..1 { let mut a = rows; a[i] = x } } fn f() { let mut x = [10]; let mut rows = [[1]]; store(mut rows, x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn set(mut rows: [[i64]], x: [i64]) -> i64 { rows[0] = x; return 0 } fn f() { let mut x = [10]; let mut rows = [[20]]; let mut y = rows[set(mut rows, x)]; pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn set(mut rows: [[i64]], x: [i64]) -> i64 { rows.push(x); return 0 } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; let mut y = rows[set(mut rows, x)]; pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn set(mut rows: [[i64]], x: [i64]) -> i64 { rows[0] = x; return 0 } fn f() { let mut x = [10]; let mut rows = [[20]]; let mut y = (rows, set(mut rows, x)); pair(mut x[0], mut y.0[0][0]) }", true);
        check_alias_test("fn store(mut rows: [[i64]], v: [i64]) -> i64 { rows.push(v); return 1 } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; let z = [1].map(|_| store(mut rows, x)); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn store(rows: [[i64]], v: [i64]) -> i64 { let mut r = rows; r.push(v); return 1 } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; let z = [1].map(|_| store(rows, x)); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn f() { let mut xs = [10]; let mut ys = xs.copy(); pair(mut xs[0], mut ys[0]) }", false);
    }

    #[test]
    fn mut_alias_indirect_storage_summaries_fixed_point_and_independent_siblings() {
        check_alias_test("fn f() { let mut x = [10]; let mut rows: [[i64]] = []; (rows, 0).0.push(x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn id(a: [[i64]]) -> [[i64]] { return a } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; id(rows).push(x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn id(a: [[i64]]) -> [[i64]] { return a } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; (rows |> id).push(x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn id(a: [[i64]]) -> [[i64]] { return a } fn store(rows: [[i64]], v: [i64]) { let mut r = rows; r.push(v) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; store(id(rows), x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn id(a: [[i64]]) -> [[i64]] { return a } fn store(rows: [[i64]], v: [i64]) -> i64 { let mut r = rows; r[0] = v; return 0 } fn pair3(mut a: i64, mut b: i64, n: i64) -> i64 { a = 4; b = 8; return a } fn f() -> i64 { let mut x = [10]; let mut rows = [[20]]; return pair3(mut x[0], mut rows[0][0], store(id(rows), x)) }", true);
        check_alias_test("fn id(a: [[i64]]) -> [[i64]] { return a } fn store(rows: [[i64]], v: [i64]) -> i64 { let mut r = rows; r[0] = v; return 0 } fn f() { let mut x = [10]; let mut rows = [[20]]; let mut y = rows[store(id(rows), x)]; pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn wrap(rows: [[i64]], v: [i64]) { let a = (rows, 0); let b = a.0; b.push(v) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; wrap(rows, x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("struct Box { rows: [[i64]] } fn wrap(rows: [[i64]], v: [i64]) { let mut a = Box(rows: [[0]]); a.rows = rows; a.rows.push(v) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; wrap(rows, x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn wrap(rows: [[i64]], v: [i64]) { let mut a: [[[i64]]] = []; a.push(rows); let mut b = a[0]; b.push(v) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; wrap(rows, x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn wrap(rows: [[i64]], v: [i64]) { let m: Map<str, [[i64]]> = {\"a\": rows}; let mut a = m.get(\"a\").unwrap_or([]); a.push(v) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; wrap(rows, x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("enum Wrap { One([[i64]]) } fn wrap(rows: [[i64]], v: [i64]) { let w = Wrap.One(rows); match w { One(a) => { let mut b = a; b.push(v) } } } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; wrap(rows, x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("enum Wrap { One([[i64]]) } fn wrap(rows: [[i64]], v: [i64]) { let w = Wrap.One(rows); let mut b = match w { One(a) => a }; b.push(v) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; wrap(rows, x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("struct Op { n: i64 } impl Op { fn store(self, a: [[i64]], v: [i64]) { let mut b = a; b.push(v) } } fn wrap(rows: [[i64]], v: [i64]) { let op = Op(n: 0); op.store(rows, v) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; wrap(rows, x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn wrap(rows: [[i64]], v: [i64]) { let mut a = [[0]]; let mut b = [[0]]; for i in 0..3 { b.push(v); b = a; a = rows } } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; wrap(rows, x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn store(rows: [[i64]], v: [i64]) -> i64 { let mut r = rows; r.push(v); return 0 } fn wrap(rows: [[i64]], v: [i64]) { let z = [rows].map(|a| store(a, v)) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; wrap(rows, x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn wrap(rows: [[i64]], v: [i64]) { let a = [1].map(|_| rows); a[0].push(v) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; wrap(rows, x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn pair_push(p: ([i64], [[i64]])) { let mut r = p.1; r.push(p.0) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; pair_push((x, rows)); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn pair_push(p: ([i64], [[i64]])) -> i64 { let mut r = p.1; r.push(p.0); return 0 } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; let z = [(x, rows)].map(pair_push); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn f() { let mut x = [10]; let mut rows: [[i64]] = []; for r in [rows] { r.push(x) }; pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn read(mut a: i64, b: [i64]) -> i64 { a = 4; return b[0] } fn f() -> i64 { let mut x = [10]; let y = [20]; let both = (x, y); return read(mut x[0], y) }", false);
        check_alias_test("fn read(mut a: i64, b: [i64]) -> i64 { a = 4; return b[0] } fn f() -> i64 { let mut x = [10]; let y = [20]; let both = [x, y]; return read(mut x[0], y) }", false);
        check_alias_test("fn read(mut a: i64, b: [i64]) -> i64 { a = 4; return b[0] } fn f() -> i64 { let mut x = [10]; let y = x.copy(); let both = (x, y); return read(mut x[0], y) }", false);
    }

    #[test]
    fn mut_alias_post_typecheck_pipes_fresh_returns_loops_methods_and_precision() {
        check_alias_test("fn write(x: [i64], mut dest: [i64]) { dest = x } fn wrap(mut y: [i64], x: [i64]) { x |> write(mut y) } fn f() { let mut x = [10]; let mut y = [20]; wrap(mut y, x); pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn write(x: [i64], dest: [[i64]]) { dest.push(x) } fn wrap(rows: [[i64]], v: [i64]) { v |> write(rows) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; wrap(rows, x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("struct Op { n: i64 } impl Op { fn write(self, dest: [[i64]], x: [i64]) { dest.push(x) } } fn wrap(rows: [[i64]], v: [i64]) { Op(n: 0) |> write(rows, v) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; wrap(rows, x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn nest(a: [i64]) -> [[i64]] { return [a] } fn f() { let mut x = [10]; let mut rows = nest([0]); let mut b = rows; b.push(x); pair(mut x[0], mut rows[1][0]) }", true);
        check_alias_test("struct Box { rows: [[i64]] } fn nest(a: [i64]) -> Box { return Box(rows: [a]) } fn f() { let mut x = [10]; let mut rows = nest([0]).rows; let mut b = rows; b.push(x); pair(mut x[0], mut rows[1][0]) }", true);
        check_alias_test("enum W { One([[i64]]) } fn nest(a: [i64]) -> W { return W.One([a]) } fn f() { let mut x = [10]; let mut rows = match nest([0]) { One(a) => a }; let mut b = rows; b.push(x); pair(mut x[0], mut rows[1][0]) }", true);
        check_alias_test("fn f() { let mut x = [10]; let mut rows: [[i64]] = []; wrap(rows, x); pair(mut x[0], mut rows[0][0]) } fn wrap(rows: [[i64]], v: [i64]) { let mut a = [[0]]; if true { a = rows }; a.push(v) }", true);
        check_alias_test("fn wrap(rows: [[i64]], v: [i64]) { let mut ns = [1, 2, 3, 4, 5]; let mut t = (rows, [[0]], [[0]], [[0]], [[0]]); while let Some(i) = ns.pop() { let b = t.4; b.push(v); t = (rows, t.0, t.1, t.2, t.3) } } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; wrap(rows, x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn wrap(rows: [[i64]], v: [i64]) { let t = if false { (rows, [[0]]) } else { ([[0]], rows) }; t.1.push(v) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; wrap(rows, x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn wrap(rows: [[i64]], v: [i64]) { let mut t = (rows, [[0]]); t.1 = rows; t.1.push(v) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; wrap(rows, x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn wrap(rows: [[i64]], v: [i64]) { let t = {\"a\": (rows, [[0]]), \"b\": ([[0]], rows)}; t.get(\"b\").unwrap_or(([[0]], [[0]])).1.push(v) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; wrap(rows, x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn wrap(rows: [[i64]], v: [i64]) { let mut a = [[[0]]]; let b = a; a[0] = rows; b[0].push(v) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; wrap(rows, x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn wrap(rows: [[i64]], v: [i64]) { let mut a: [[[i64]]] = []; (a, 0).0.push(rows); a[0].push(v) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; wrap(rows, x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("struct A { n: i64 } struct B { n: i64 } impl A { fn write(self, dest: [[i64]], x: [i64]) {} } impl B { fn write(self, dest: [[i64]], x: [i64]) { dest.push(x) } } fn wrap(rows: [[i64]], v: [i64]) { let a = A(n: 0); let b = B(n: 0); a.write(rows, v); b.write(rows, v) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; wrap(rows, x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("struct Box { rows: [[i64]] } impl Box { fn copy(self) -> [[i64]] { return self.rows } } fn wrap(rows: [[i64]], v: [i64]) { Box(rows: rows).copy().push(v) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; wrap(rows, x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("struct Op { n: i64 } impl Op { fn filter(self, a: [[i64]]) -> [[i64]] { return a } } fn wrap(rows: [[i64]], v: [i64]) { Op(n: 0).filter(rows).push(v) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; wrap(rows, x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn pair3(mut a: i64, mut b: i64, n: i64) -> i64 { a = 4; b = 8; return a } fn f() -> i64 { let mut x = [10]; let mut y = x; return pair3(mut x[0], mut y[0], match true { true => { y = [99]; 0 }, false => 0 }) }", true);
        check_alias_test("fn save(p: ([i64], [[i64]])) { p.1.push([1]) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; save((x, rows)); pair(mut x[0], mut rows[0][0]) }", false);
        check_alias_test("fn save(p: ([i64], [[i64]])) { p.1.push(p.0.copy()) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; save((x, rows)); pair(mut x[0], mut rows[0][0]) }", false);
        check_alias_test("fn id(a: [[i64]]) -> [[i64]] { return a } fn wrap(rows: [[i64]], v: [i64]) { id(rows).push([v[0]]) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; wrap(rows, x); pair(mut x[0], mut rows[0][0]) }", false);
        check_alias_test("fn save(p: ([i64], [[i64]])) -> i64 { p.1.push([1]); return 0 } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; let a = [(x, rows)].map(save); pair(mut x[0], mut rows[0][0]) }", false);
        check_alias_test("fn wrap(mut y: [i64], x: [i64], n: i64) { if n > 0 { wrap(mut y, x, n - 1) } } fn f() { let mut x = [10]; let mut y = [20]; wrap(mut y, x, 3); pair(mut x[0], mut y[0]) }", false);
    }

    #[test]
    fn mut_alias_projections_and_deep_paths() {
        check_alias_test("fn first(xs: [[i64]]) -> [i64] { return xs[0] } fn f() { let mut rows: [[i64]] = [[20]]; let mut y = first(rows); pair(mut rows[0][0], mut y[0]) }", true);
        check_alias_test("fn put(xs: [[[i64]]], v: [i64]) { let a = xs[0]; a.push(v) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; put([rows], x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn pick(m: Map<str, [[i64]]>) -> [[i64]] { return m.get(\"a\").unwrap_or([]) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; pick({\"a\": rows}).push(x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("fn pick(m: Map<str, [[i64]]>) -> [[i64]] { return m.get(\"a\").unwrap_or([]) } fn f() { let mut x = [10]; let mut rows: [[i64]] = []; pick({\"a\": [[1]]}).push(x); pair(mut x[0], mut rows[0][0]) }", false);
        check_alias_test("enum Holder {\n    Pack([[i64]])\n    Empty\n}\nfn unwrap_h(h: Holder) -> [[i64]] { return match h { Pack(r) => r, Empty => [] } }\nfn f() { let mut x = [10]; let mut rows: [[i64]] = []; unwrap_h(Holder.Pack(rows)).push(x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("struct L1 { a: [[i64]] }\nstruct L2 { b: L1 }\nstruct L3 { c: L2 }\nstruct L4 { d: L3 }\nstruct L5 { e: L4 }\nfn get_deep(v: L5) -> [[i64]] { return v.e.d.c.b.a }\nfn f() { let mut x = [10]; let mut rows: [[i64]] = []; get_deep(L5(e: L4(d: L3(c: L2(b: L1(a: rows)))))).push(x); pair(mut x[0], mut rows[0][0]) }", true);
        check_alias_test("enum Tree {\n    Leaf([i64])\n    Node(Tree)\n}\nfn build(mut t: Tree) -> Tree { let mut i = 0; while i < 4 { t = Tree.Node(t); i += 1 }; return t }\nfn f() -> i64 { let mut s = Tree.Leaf([1]); let t = build(mut s); return match t { Leaf(_) => 1, Node(_) => 2 } }", false);
    }

    #[test]
    fn mut_alias_indexed_fields_control_flow_and_builtins() {
        check_alias_test("struct Box { xs: [i64] }\nfn f() { let mut x = [10]; let mut boxes = [Box(xs: [20])]; boxes[0].xs = x; pair(mut x[0], mut boxes[0].xs[0]) }", true);
        check_alias_test("struct Inner { xs: [i64] }\nstruct Outer { inner: Inner }\nfn f() { let mut x = [10]; let mut arr = [Outer(inner: Inner(xs: [20]))]; arr[0].inner.xs = x; pair(mut x[0], mut arr[0].inner.xs[0]) }", true);
        check_alias_test("fn f() { let mut x = [10]; let mut arr = [([20], 0)]; arr[0].0 = x; pair(mut x[0], mut arr[0].0[0]) }", true);
        check_alias_test("fn f(c: bool) { let mut x = [10]; let mut y = x; while c { y = [20]; break }; pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn f(items: [i64]) { let mut x = [10]; let mut y = x; for _ in items { y = [20] }; pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn f(n: i64) { let mut x = [10]; let mut y = x; for _ in 0..n { y = [20] }; pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn helper(mut x: [i64], mut y: [i64]) { defer { y = x }; y = [20] }\nfn f() { let mut x = [10]; let mut y = [20]; helper(mut x, mut y); pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn helper(mut x: [i64], mut y: [i64]) { defer { y = [20] }; y = x }\nfn f() { let mut x = [10]; let mut y = [20]; helper(mut x, mut y); pair(mut x[0], mut y[0]) }", false);
        check_alias_test("fn maybe_tie(mut y: [i64], x: [i64]) -> Result<i64, str> { y = x; let z: Result<i64, str> = Err(\"stop\"); let k = z?; y = [20]; return Ok(k) }\nfn f() { let mut x = [10]; let mut y = [20]; let _ = maybe_tie(mut y, x); pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn f() { let mut x = [10]; arena { let mut rows = arena.slice(1, x); pair(mut x[0], mut rows[0][0]) } }", true);
        check_alias_test("fn tie(mut y: [i64], x: [i64]) -> bool { y = x; return true }\nfn f(c: bool) { let mut x = [10]; let mut y = [20]; let _ = c and tie(mut y, x); pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn tie(mut y: [i64], x: [i64]) -> bool { y = x; return true }\nfn f(c: bool) { let mut x = [10]; let mut y = [20]; let _ = c or tie(mut y, x); pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn unbind(mut y: [i64]) { y = [99] }\nfn f() { let mut x = [10]; let mut y = x; unbind(mut y); pair(mut x[0], mut y[0]) }", false);
        check_alias_test("fn make_pair() -> ([i64], [i64]) { return ([10], [20]) }\nfn f() { let p = make_pair(); let mut a = p.0; let mut b = p.1; pair(mut a[0], mut b[0]) }", false);
        check_alias_test("fn usebuf(mut a: StrBuf, b: StrBuf) -> i64 { a.push_byte(65); return b.len() }\nfn f() -> i64 { let mut a = StrBuf.new(8); let b = a; return usebuf(mut a, b) }", true);
        check_alias_test("fn pair_ret(mut a: i64, mut b: i64) -> i64 { a = 4; b = 8; return a }\nfn f() -> i64 needs { par } { let mut x = [10]; let mut y = x; return parallel_sum(1, |_| pair_ret(mut x[0], mut y[0])) }", true);
    }

    #[test]
    fn mut_alias_scoped_defer_shadowing_siblings_iter_and_deep_forwarding() {
        check_alias_test("fn f() { let mut x = [10]; let mut y = [20]; if true { defer { y = x } }; pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn f() { let mut x = [10]; let mut y = [20]; while true { defer { y = x }; break }; pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn f() { let mut x = [10]; let mut y = [20]; for i in 0..1 { defer { y = x }; continue }; pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn f() { let mut x = [10]; let mut y = [20]; if true { defer { y = x }; defer { y = [90] } }; pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn f() { let mut x = [10]; let mut y = [20]; let k = match true { true => { defer { y = x }; 1 }, false => 0 }; pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn work(mut y: [i64], x: [i64]) { defer { defer { y = x } } }\nfn f() { let mut x = [10]; let mut y = [20]; work(mut y, x); pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn work(mut y: [i64], x: [i64]) { defer { y = x }; let x = [33] }\nfn f() { let mut x = [10]; let mut y = [20]; work(mut y, x); pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn work(mut y: [i64], x: [i64], c: bool) { y = x; if c { defer { y = [0] } } }\nfn f() { let mut x = [10]; let mut y = [20]; work(mut y, x, false); pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn work(mut y: [i64], x: [i64]) { if true { defer { y = x } }; y = [11] }\nfn f() { let mut x = [10]; let mut y = [20]; work(mut y, x); pair(mut x[0], mut y[0]) }", false);
        check_alias_test("fn work(mut y: [i64]) { let y = [55] }\nfn f() { let mut x = [10]; let mut y = x; work(mut y); pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn work(mut y: [i64]) { if true { let y = [55]; return } else { y = [41] } }\nfn f() { let mut x = [10]; let mut y = x; work(mut y); pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn work(mut y: [i64]) { for y in [[42]] { return }; y = [41] }\nfn f() { let mut x = [10]; let mut y = x; work(mut y); pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn work(mut y: [i64]) { let s = Some([4]); match s { Some(y) => { return }, None => { y = [44] } } }\nfn f() { let mut x = [10]; let mut y = x; work(mut y); pair(mut x[0], mut y[0]) }", true);
        check_alias_test("struct Box { a: [i64], b: [i64] }\nfn work(mut p: [Box]) { let mut a = p[0].a; let mut b = p[0].b; pair(mut a[0], mut b[0]) }", true);
        check_alias_test("enum W {\n    One([i64], [i64])\n}\nfn work(mut p: W) { let t = match p { One(k, l) => (k, l) }; let mut a = t.0; let mut b = t.1; pair(mut a[0], mut b[0]) }", true);
        check_alias_test("fn work(mut p: ([i64], [i64])) { let mut a = p.0; let mut b = p.1; pair(mut a[0], mut b[0]) }", true);
        check_alias_test("fn f() { let mut x = [10]; let mut rows = [[20], [30]]; let mut y = [50]; for row in rows { y = row; rows[1] = x }; pair(mut x[0], mut y[0]) }", true);
        check_alias_test("struct Box { a: [i64] }\nfn f() { let mut x = [10]; let mut rows = [Box(a: [20]), Box(a: [30])]; let mut y = [50]; for row in rows { y = row.a; rows[1].a = x }; pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn pick(c: [[[[[[[[[i64]]]]]]]]]) -> [[i64]] { return c[0][0][0][0][0][0][0] }\nfn f0(z: [[[[[[[[[i64]]]]]]]]]) -> [[i64]] { return pick(z) }\nfn f() { let mut x = [10]; let mut rows: [[i64]] = []; f0([[[[[[[rows]]]]]]]).push(x); let mut y = rows[0]; pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn build() -> ([i64], [i64]) { return ([1], [2]) }\nfn make() -> ([i64], [i64]) { return build() }\nfn outer() -> ([i64], [i64]) { return make() }\nfn f() { let p = outer(); let mut a = p.0; let mut b = p.1; pair(mut a[0], mut b[0]) }", false);
        check_alias_test("struct Box { a: [[i64]], b: [[i64]] }\nfn work(mut p: Box) { let mut x = [10]; p.a[0] = x; let mut y = p.b[0]; pair(mut x[0], mut y[0]) }", true);
        check_alias_test("struct Box { a: [[i64]], b: [[i64]] }\nfn work(mut p: Box) { let mut x = [10]; p.a.push(x); let mut y = p.b[0]; pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn change(mut a: [i64], b: [i64]) -> i64 { a = b; return 0 }\nfn take(mut a: [i64], n: i64) -> [i64] { return a }\nfn f() { let mut x = [10]; let mut a = [20]; let mut y = take(mut a, change(mut a, x)); pair(mut x[0], mut y[0]) }", true);
        check_alias_test("struct Cell { n: i64, data: [i64] }\nfn f() { let mut a = [Cell(n: 1, data: [10])]; let mut b = a; pair(mut a[0].n, mut b[0].n) }", true);
        check_alias_test("struct Cell { n: i64, data: [i64] }\nfn f() { let d = [10]; let mut a = [Cell(n: 1, data: d)]; let mut b = [Cell(n: 1, data: d)]; pair(mut a[0].n, mut b[0].n) }", false);
        check_alias_test("fn f0() -> [i64] { return [1] }\nfn f1() -> [i64] { return f0() }\nfn f2() -> [i64] { return f1() }\nfn f3() -> [i64] { return f2() }\nfn f4() -> [i64] { return f3() }\nfn f5() -> [i64] { return f4() }\nfn f6() -> [i64] { return f5() }\nfn f7() -> [i64] { return f6() }\nfn f() { let mut x = f7(); let mut y = f7(); pair(mut x[0], mut y[0]) }", false);
        check_alias_test("struct Cell { n: i64, data: [i64] }\nfn pair_cell(mut a: i64, mut b: Cell) { a = 4; b.n = 8 }\nfn f() { let mut a = [Cell(n: 1, data: [10])]; let mut b = a; pair_cell(mut a[0].n, mut b[0]) }", true);
        check_alias_test("struct Cell { n: i64, data: [i64] }\nfn pair_cell(mut a: i64, mut b: Cell) { a = 4; b.n = 8 }\nfn f() { let d = [10]; let mut a = [Cell(n: 1, data: d)]; let mut b = [Cell(n: 1, data: d)]; pair_cell(mut a[0].n, mut b[0]) }", false);
        check_alias_test("struct Box { a: [[i64]], b: [[i64]] }\nfn wrap(mut p: Box, x: [i64]) -> [[i64]] { p.a[0] = x; return [p.b[0]] }\nfn f() { let mut x = [10]; let rows = [[20]]; let mut p = Box(a: rows, b: rows); let mut y = wrap(mut p, x)[0]; pair(mut x[0], mut y[0]) }", true);
        check_alias_test("struct Box { a: [[i64]], b: [[i64]], c: [[i64]] }\nfn wrap(mut p: Box, x: [i64]) { p.a[0] = x; p.c[0] = p.b[0] }\nfn f() { let mut x = [10]; let rows = [[20]]; let mut p = Box(a: rows, b: rows, c: [[30]]); wrap(mut p, x); let mut y = p.c[0]; pair(mut x[0], mut y[0]) }", true);
        check_alias_test("struct Cell { n: i64, data: [i64] }\nfn change(mut a: [Cell], b: [Cell], x: [i64]) -> [i64] { a = b; return x }\nfn f() { let mut x = [10]; let mut a = [Cell(n: 1, data: [20])]; let b = [Cell(n: 2, data: [30])]; a[0].data = change(mut a, b, x); let mut y = b[0].data; pair(mut x[0], mut y[0]) }", true);
        check_alias_test("struct Cell { n: i64, data: [i64] }\nfn change(mut a: [Cell], b: [Cell], x: [i64]) -> i64 { a = b; return 0 }\nfn f() { let mut x = [10]; let mut a = [Cell(n: 1, data: [20])]; let b = [Cell(n: 2, data: [30])]; a[change(mut a, b, x)].data = x; let mut y = b[0].data; pair(mut x[0], mut y[0]) }", true);
        check_alias_test("fn f0() -> [i64] { return [1] }\nfn f1() -> [i64] { return f0() }\nfn f2() -> [i64] { return f1() }\nfn f3() -> [i64] { return f2() }\nfn f4() -> [i64] { return f3() }\nfn f5() -> [i64] { return f4() }\nfn make() -> ([i64], [i64]) { return (f5(), f5()) }\nfn f() { let t = make(); let mut a = t.0; let mut b = t.1; pair(mut a[0], mut b[0]) }", false);
        check_alias_test("fn f0() -> [i64] { return [1] }\nfn f1() -> [i64] { return f0() }\nfn f2() -> [i64] { return f1() }\nfn f3() -> [i64] { return f2() }\nfn f4() -> [i64] { return f3() }\nfn f5() -> [i64] { return f4() }\nfn make() -> ([i64], [i64]) { return (f5(), f5()) }\nfn g0() -> ([i64], [i64]) { return make() }\nfn g1() -> ([i64], [i64]) { return g0() }\nfn g2() -> ([i64], [i64]) { return g1() }\nfn f() { let t = g2(); let mut a = t.0; let mut b = t.1; pair(mut a[0], mut b[0]) }", false);
        check_alias_test("fn select(mut a: [[i64]], b: [[i64]]) -> i64 { a = b; return 0 }\nfn source(mut a: [[i64]], x: [i64]) -> [i64] { a = [[30]]; return x }\nfn f() { let mut x = [10]; let mut a = [[20]]; let b = [[40]]; a[select(mut a, b)] = source(mut a, x); let mut y = b[0]; pair(mut x[0], mut y[0]) }", false);
        check_alias_test("fn select(mut a: [[i64]], b: [[i64]]) -> i64 { a = b; return 0 }\nfn f() { let mut x = [10]; let mut a = [[20]]; let b = [[40]]; a[select(mut a, b)] = x; let mut y = b[0]; pair(mut x[0], mut y[0]) }", false);
        check_alias_test("fn f0() -> [i64] { return [1] }\nfn f1() -> [i64] { return f0() }\nfn f2() -> [i64] { return f1() }\nfn f3() -> [i64] { return f2() }\nfn f4() -> [i64] { return f3() }\nfn f5() -> [i64] { return f4() }\nfn make() -> ([i64], [i64]) { return (f5(), f5()) }\nfn g0() -> ([i64], [i64]) { return make() }\nfn g1() -> ([i64], [i64]) { return g0() }\nfn g2() -> ([i64], [i64]) { return g1() }\nfn g3() -> ([i64], [i64]) { return g2() }\nfn g4() -> ([i64], [i64]) { return g3() }\nfn g5() -> ([i64], [i64]) { return g4() }\nfn g6() -> ([i64], [i64]) { return g5() }\nfn g7() -> ([i64], [i64]) { return g6() }\nfn g8() -> ([i64], [i64]) { return g7() }\nfn g9() -> ([i64], [i64]) { return g8() }\nfn f() { let t = g9(); let mut a = t.0; let mut b = t.1; pair(mut a[0], mut b[0]) }", false);
        check_alias_test("fn select(mut a: [i64], b: [i64]) -> i64 { a = b; return 0 }\nfn f() { let mut a = [20]; let mut y = a; let b = [40]; pair(mut a[select(mut a, b)], mut y[0]) }", true);
        check_alias_test("fn select(mut a: [[i64]]) -> i64 { a = [[40]]; return 0 }\nfn put(mut slot: [i64], x: [i64]) { slot = x }\nfn f() { let mut a = [[20]]; let old = a; let mut x = [10]; put(mut a[select(mut a)], x); let mut y = old[0]; pair(mut x[0], mut y[0]) }", true);
        check_alias_test("struct Cell { n: [i64] }\nfn select(mut a: [Cell], b: [Cell]) -> i64 { a = b; return 0 }\nfn f() { let mut a = [Cell(n: [20])]; let old = a; let b = [Cell(n: [40])]; let mut y = old.copy(); pair(mut a[select(mut a, b)].n[0], mut y[0].n[0]) }", true);
        check_alias_test("fn pick(mut a: [[i64]], x: [i64]) -> i64 { a[0] = x; a = [[40]]; return 0 }\nfn f() { let mut a = [[20]]; let x = [10]; let mut y = x; pair(mut a[pick(mut a, x)][0], mut y[0]) }", true);
        check_alias_test("fn pick(mut a: [[i64]], x: [i64]) -> i64 { a[0] = x; a = [[40]]; return 0 }\nfn see(mut a: i64, y: [i64]) -> i64 { a = 4; return y[0] }\nfn f() -> i64 { let mut a = [[20]]; let x = [10]; let y = x; return see(mut a[pick(mut a, x)][0], y) }", true);
        check_alias_test("fn pick(mut a: [[i64]], x: [i64]) -> i64 { a[0] = x; a = [[40]]; return 0 }\nfn f() { let mut a = [[20]]; let x = [10]; let mut y = [99]; pair(mut a[pick(mut a, x)][0], mut y[0]) }", false);
        check_alias_test("fn bind(mut a: [i64], b: [i64]) -> bool { a = b; return true }\nfn see(mut a: i64, b: [i64]) -> i64 { a = 9; return b[0] }\nfn f() -> i64 { let mut a = [1]; let b = [2]; let _ = forall j in 0..1 { bind(mut a, b) }; return see(mut a[0], b) }", true);
        check_alias_test("fn bind(mut a: [i64], b: [i64]) -> bool { a = b; return true }\nfn see(mut a: i64, b: [i64]) -> i64 { a = 9; return b[0] }\nfn f() -> i64 { let mut a = [1]; let b = [2]; let _ = forall j in 0..1 { exists k in 0..1 { bind(mut a, b) } }; return see(mut a[0], b) }", true);
        check_alias_test("fn bind(mut a: [i64], b: [i64]) -> bool { a = b; return true }\nfn f() { let mut a = [1]; let mut b = [2]; let _ = exists j in 0..1 { bind(mut a, b) }; pair(mut a[0], mut b[0]) }", true);
        check_alias_test("fn bind(mut a: [i64], b: [i64]) -> bool { a = b; return false }\nfn see(mut a: i64, b: [i64]) -> bool { a = 9; return b[0] == 9 }\nfn f() -> bool { let mut a = [1]; let b = [2]; return exists j in 0..2 { if j == 0 { bind(mut a, b) } else { see(mut a[0], b) } } }", true);
        check_alias_test("fn rebind_fresh(mut a: [i64]) -> bool { a = [4]; return true }\nfn f() { let mut a = [1]; let mut c = [3]; let _ = forall j in 0..2 { rebind_fresh(mut a) }; pair(mut a[0], mut c[0]) }", false);
        check_alias_test("fn link(mut a: [i64], b: [i64]) -> bool { a = b; return true }\nfn f() -> i64 { let mut a = [1]; let _ = forall i in 0..1 { link(mut a, [2]) }; return a[0] }", false);
        check_alias_test("fn link(mut a: [i64], b: [i64]) -> bool { a = b; return true }\nfn f() -> i64 { let mut a = [1]; let b = [2]; let _ = exists i in 0..1 { link(mut a, b) }; return a[0] }", false);
        check_alias_test("fn link(mut a: [i64], b: [i64]) -> bool { a = b; return true }\nfn peek(mut slot: i64, src: [i64]) -> bool { slot = 33; return src[0] == 33 }\nfn f() -> bool { let mut x = [3]; let y = [8]; return forall i in 0..1 { peek(mut x[0], y) or link(mut x, y) } }", false);
        check_alias_test("fn link(mut a: [i64], b: [i64]) -> bool { a = b; return true }\nfn peek(mut slot: i64, src: [i64]) -> bool { slot = 33; return src[0] == 33 }\nfn f() -> bool { let mut x = [3]; let y = [8]; let _ = exists i in 1..1 { link(mut x, y) }; return peek(mut x[0], y) }", false);
        let lin_src = r#"
linear struct Ticket { id: i64 }
fn spend(move t: Ticket) -> bool { consume(move t); return true }
fn main() -> i64 {
    let t = Ticket(id: 7)
    let _ = forall i in 0..2 { spend(move t) }
    return if spend(move t) { 1 } else { 0 }
}
"#;
        let lin_tokens = crate::lexer::lex(lin_src).expect("lex");
        let mut lin_prog = crate::parser::Parser::new(lin_tokens).parse_program().expect("parse");
        let lin_count = assign_expr_ids(&mut lin_prog);
        let (lin_diags, _, _) = check_program(&lin_prog, lin_count);
        assert!(lin_diags.iter().any(|d| d.code == "linear_moved_in_loop"), "{lin_diags:?}");
        let defer_lin_src = r#"
linear struct Ticket { id: i64 }
fn spend(move t: Ticket) -> bool { consume(move t); return true }
fn main() -> i64 {
    let t = Ticket(id: 7)
    let _ = forall i in 0..2 { match true { true => { defer { let _ = spend(move t) }; true }, false => false } }
    return if spend(move t) { 3 } else { 0 }
}
"#;
        let dl_tokens = crate::lexer::lex(defer_lin_src).expect("lex");
        let mut dl_prog = crate::parser::Parser::new(dl_tokens).parse_program().expect("parse");
        let dl_count = assign_expr_ids(&mut dl_prog);
        let (dl_diags, _, _) = check_program(&dl_prog, dl_count);
        assert!(dl_diags.iter().any(|d| d.code == "linear_moved_in_loop"), "{dl_diags:?}");
        let brk_src = r#"
fn main() -> i64 {
    let mut a = [1]
    let b = [2]
    let _ = forall i in 0..1 { match true { true => { a = b; break }, false => true } }
    return a[0]
}
"#;
        let brk_tokens = crate::lexer::lex(brk_src).expect("lex");
        let mut brk_prog = crate::parser::Parser::new(brk_tokens).parse_program().expect("parse");
        let brk_count = assign_expr_ids(&mut brk_prog);
        let (brk_diags, _, _) = check_program(&brk_prog, brk_count);
        assert!(brk_diags.iter().any(|d| d.code == "invalid_control_flow"), "{brk_diags:?}");
        check_alias_test("fn peek(mut slot: i64, src: [i64]) -> i64 { slot = 33; return src[0] }\nfn f() -> i64 { let mut rows = [[1]]; let b = [2]; let _ = forall i in 1..1 { match true { true => { rows[0] = b; true }, false => false } }; return peek(mut rows[0][0], b) }", false);
        let rec_inv_src = r#"
struct S {
    x: i64
    invariant T(x: x).x == x
}
struct T {
    x: i64
    invariant S(x: x).x == x
}
fn main() -> i64 { return S(x: 1).x }
"#;
        let ri_tokens = crate::lexer::lex(rec_inv_src).expect("lex");
        let mut ri_prog = crate::parser::Parser::new(ri_tokens).parse_program().expect("parse");
        let ri_count = assign_expr_ids(&mut ri_prog);
        let (ri_diags, _, _) = check_program(&ri_prog, ri_count);
        assert!(ri_diags.iter().any(|d| d.code == "recursive_invariant"), "{ri_diags:?}");
        let ind_inv_src = r#"
struct S {
    x: i64
    invariant helper(x).x == x
}
fn helper(x: i64) -> S { return S(x: x) }
fn main() -> i64 { return S(x: 1).x }
"#;
        let ii_tokens = crate::lexer::lex(ind_inv_src).expect("lex");
        let mut ii_prog = crate::parser::Parser::new(ii_tokens).parse_program().expect("parse");
        let ii_count = assign_expr_ids(&mut ii_prog);
        let (ii_diags, _, _) = check_program(&ii_prog, ii_count);
        assert!(ii_diags.iter().any(|d| d.code == "recursive_invariant"), "{ii_diags:?}");
        let shadow_double_src = r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let t = Ticket(id: 1)
    defer { consume(move t); let t = 0 }
    consume(move t)
    return 7
}
"#;
        let sd_tokens = crate::lexer::lex(shadow_double_src).expect("lex");
        let mut sd_prog = crate::parser::Parser::new(sd_tokens).parse_program().expect("parse");
        let sd_count = assign_expr_ids(&mut sd_prog);
        let (sd_diags, _, _) = check_program(&sd_prog, sd_count);
        assert!(sd_diags.iter().any(|d| d.code == "use_after_move"), "{sd_diags:?}");
        let shadow_ok_src = r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let t = Ticket(id: 1)
    defer { let t = Ticket(id: 2); consume(move t) }
    consume(move t)
    return 7
}
"#;
        let so_tokens = crate::lexer::lex(shadow_ok_src).expect("lex");
        let mut so_prog = crate::parser::Parser::new(so_tokens).parse_program().expect("parse");
        let so_count = assign_expr_ids(&mut so_prog);
        let (so_diags, _, _) = check_program(&so_prog, so_count);
        assert!(so_diags.is_empty(), "{so_diags:?}");

        let check_codes = |src: &str| -> Vec<String> {
            let toks = crate::lexer::lex(src).expect("lex");
            let mut p = crate::parser::Parser::new(toks).parse_program().expect("parse");
            let n = assign_expr_ids(&mut p);
            let (ds, _, _) = check_program(&p, n);
            ds.into_iter().map(|d| d.code.to_string()).collect()
        };

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let t = Ticket(id: 1)
    defer { if t.id == 0 { consume(move t); let t = 0 } }
    return 7
}
"#).iter().any(|c| c == "linear_branch_mismatch"));

        let dm = check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let t = Ticket(id: 1)
    defer {
        if true { consume(move t); let t = 0 }
        consume(move t)
    }
    return 7
}
"#);
        assert!(dm.iter().any(|c| c == "linear_branch_mismatch") && dm.iter().any(|c| c == "use_after_move"), "{dm:?}");

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let t = Ticket(id: 1)
    defer { if true { consume(move t); let t = 0 } else { consume(move t) } }
    return 7
}
"#).is_empty());

        let dr = check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut t = Ticket(id: 1)
    defer {
        if true { consume(move t); t = Ticket(id: 2); let t = 0 }
    }
    consume(move t)
    return 7
}
"#);
        assert!(dr.iter().any(|c| c == "linear_not_consumed") && dr.iter().any(|c| c == "use_after_move"), "{dr:?}");

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let t = Ticket(id: 1)
    match true {
        true => { consume(move t); let t = 0 }
        false => {}
    }
    return 7
}
"#).iter().any(|c| c == "linear_branch_mismatch"));

        assert!(check_codes(r#"
struct S { x: i64; invariant valid(x) }
fn valid(x: i64) -> bool { return x > 0 }
impl S { fn valid(self) -> bool { return self.x > 0 } }
fn main() -> i64 { return S(x: 7).x }
"#).is_empty());

        assert!(check_codes(r#"
struct S { x: i64; invariant valid(self) }
fn valid(s: S) -> bool { return s.x > 0 }
struct T { x: i64 }
impl T { fn valid(self) -> bool { return self.x > 0 } }
fn main() -> i64 { return S(x: 7).x }
"#).iter().any(|c| c == "recursive_invariant"));

        assert!(check_codes(r#"
struct S { x: i64; invariant valid(Box.Item(self)) }
enum Box { Item(S) }
fn valid(b: Box) -> bool { return true }
fn main() -> i64 { return S(x: 7).x }
"#).iter().any(|c| c == "recursive_invariant"));

        assert!(check_codes(r#"
struct S { x: i64; invariant [x].any(valid) }
fn valid(x: i64) -> bool { return S(x: x).x > 0 }
fn main() -> i64 { return S(x: 7).x }
"#).iter().any(|c| c == "recursive_invariant"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut t = Ticket(id: 1)
    defer { if true { consume(move t); let t = 0 } else { consume(move t) } }
    t = Ticket(id: 2)
    consume(move t)
    return 7
}
"#).iter().any(|c| c == "use_after_move"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut t = Ticket(id: 1)
    defer { consume(move t) }
    t = Ticket(id: 2)
    consume(move t)
    return 7
}
"#).iter().any(|c| c == "use_after_move"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let t = Ticket(id: 1)
    if true { let t = 0; return 9 }
    consume(move t)
    return 7
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut t = Ticket(id: 1)
    if true { consume(move t); t = Ticket(id: 2); let t = 0; return 9 }
    consume(move t)
    return 7
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn spend(move t: Ticket) -> bool { consume(move t); return true }
fn main() -> i64 {
    let t = Ticket(id: 1)
    let _ = t.id == 0 and spend(move t)
    return 0
}
"#).iter().any(|c| c == "linear_branch_mismatch"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    if true {
        let mut t = Ticket(id: 1)
        defer { consume(move t) }
        let t = Ticket(id: 2)
        consume(move t)
    }
    return 7
}
"#).is_empty());

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut t = Ticket(id: 1)
    arena { defer { consume(move t) } }
    t = Ticket(id: 2)
    consume(move t)
    return 7
}
"#).is_empty());

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut t = Ticket(id: 1)
    if t.id == 0 { defer { consume(move t) }; return 0 } else { consume(move t); t = Ticket(id: 2); consume(move t) }
    return 7
}
"#).is_empty());

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn spend(move t: Ticket, mut n: i64) -> bool { n = n + t.id; consume(move t); return n < 2 }
fn main() -> i64 {
    let mut n = 0
    let t = Ticket(id: 1)
    while spend(move t, mut n) { }
    return n
}
"#).iter().any(|c| c == "linear_moved_in_loop"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut t = Ticket(id: 1)
    consume(move t)
    for i in [2] {
        t = Ticket(id: i)
    }
    return 7
}
"#).iter().any(|c| c == "linear_not_consumed"));

        let rb_src = r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut t = Ticket(id: 1)
    consume(move t)
    for i in [2] {
        t = Ticket(id: i)
        if true { let t = 0; break }
    }
    return 7
}
"#;
        let rb_toks = crate::lexer::lex(rb_src).expect("lex");
        let mut rb_prog = crate::parser::Parser::new(rb_toks).parse_program().expect("parse");
        let rb_n = assign_expr_ids(&mut rb_prog);
        let (rb_diags, _, _) = check_program(&rb_prog, rb_n);
        assert!(rb_diags.iter().any(|d| d.code == "linear_not_consumed"), "{rb_diags:?}");
        assert!(rb_diags.iter().all(|d| !d.message.contains('\0') && d.hint.as_deref().is_none_or(|h| !h.contains('\0'))), "{rb_diags:?}");

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut t = Ticket(id: 1)
    consume(move t)
    for i in [1, 2] {
        let _ = match true { _ => { t = Ticket(id: 2); 0 } }
    }
    return 7
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut t = Ticket(id: 1)
    consume(move t)
    for i in [1, 2] {
        let _ = match true { _ => { t = Ticket(id: 2); 0 } }
        break
    }
    return 7
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut t = Ticket(id: 1)
    consume(move t)
    for i in [1, 2] {
        let _ = match true { _ => { t = Ticket(id: 2); 0 } }
        consume(move t)
    }
    return 7
}
"#).is_empty());

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut t = Ticket(id: 1)
    consume(move t)
    for i in [1, 2] {
        let _ = match true { _ => { t = Ticket(id: 2); 0 } }
        defer { consume(move t) }
    }
    return 7
}
"#).is_empty());

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut t = Ticket(id: 1)
    consume(move t)
    for i in [1, 2] {
        let _ = if i == 1 { match true { _ => { t = Ticket(id: i); 0 } } } else { match false { _ => { t = Ticket(id: i); 0 } } }
    }
    return 7
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut t = Ticket(id: 1)
    consume(move t)
    for i in [1, 2] {
        let _ = if i == 1 { match true { _ => { t = Ticket(id: i); 0 } } } else { match false { _ => { t = Ticket(id: i); 0 } } }
        consume(move t)
    }
    return 7
}
"#).is_empty());

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut t = Ticket(id: 1)
    consume(move t)
    let mut n = 0
    while match true { _ => { t = Ticket(id: n); n = n + 1; n < 2 } } { }
    consume(move t)
    return 7
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut t = Ticket(id: 1)
    consume(move t)
    let mut n = 0
    while match true { _ => { t = Ticket(id: n); consume(move t); n = n + 1; n < 2 } } { }
    return 7
}
"#).is_empty());

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut t = Ticket(id: 1)
    consume(move t)
    let mut n = 0
    while let true = match true { _ => { t = Ticket(id: n); n = n + 1; n < 2 } } { }
    consume(move t)
    return 7
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut t = Ticket(id: 1)
    consume(move t)
    let _ = forall i in 0..2 { match true { _ => { t = Ticket(id: i); true } } }
    return 7
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut t = Ticket(id: 1)
    consume(move t)
    let _ = [1, 2].map(|x| match true { _ => { t = Ticket(id: x); x } })
    return 7
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut t = Ticket(id: 0)
    consume(move t)
    for i in [1, 2] {
        let _ = match true { _ => { t = Ticket(id: i); 0 } }
        let _ = match t { _ => 0 }
    }
    return 7
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    match Ticket(id: 2) { _ => {} }
    return 7
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    while let _ = Ticket(id: 2) { break }
    return 7
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    while let None = Some(Ticket(id: 2)) { break }
    return 7
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn next_opt(n: i64) -> Option<Ticket> {
    if n < 1 { return Some(Ticket(id: n)) }
    return None
}
fn main() -> i64 {
    let mut n = 0
    while let Some(t) = next_opt(n) {
        consume(move t)
        n = n + 1
    }
    let o = next_opt(1)
    match o {
        Some(t) => { consume(move t) }
        _ => {}
    }
    return 7
}
"#).is_empty());

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
enum E { Pair(Ticket, i64) }
fn main() -> i64 {
    match E.Pair(Ticket(id: 1), 7) { E.Pair(x, x) => {} }
    return 7
}
"#).iter().any(|c| c == "duplicate_binding"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
enum E { Pair(Ticket, Ticket) }
fn main() -> i64 {
    let _ = match E.Pair(Ticket(id: 1), Ticket(id: 2)) { E.Pair(x, x) => { consume(move x); 0 } }
    return 7
}
"#).iter().any(|c| c == "duplicate_binding"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
enum E { Pair(Ticket, i64), Done }
fn main() -> i64 {
    while let E.Pair(x, x) = E.Pair(Ticket(id: 1), 7) { break }
    return 7
}
"#).iter().any(|c| c == "duplicate_binding"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn drop_it(move x: Ticket, x: i64) -> i64 { return x }
fn main() -> i64 { return drop_it(move Ticket(id: 1), 7) }
"#).iter().any(|c| c == "duplicate_binding"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn drop_wild(move _: Ticket, _: i64) -> i64 { return 7 }
fn main() -> i64 { return drop_wild(move Ticket(id: 1), 7) }
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
enum E { Pair(i64, i64) }
fn main() -> i64 {
    match E.Pair(1, 2) { E.Pair(_, _) => {} }
    return 7
}
"#).is_empty());

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn use_it(move a: Ticket, n: i64) -> i64 { consume(move a); return n }
fn main() -> i64 {
    let t = Ticket(id: 1)
    return use_it(move t, use_it(move t, 7))
}
"#).iter().any(|c| c == "use_after_move"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
impl Ticket {
    fn take(move self, n: i64) -> i64 { consume(move self); return n }
}
fn main() -> i64 {
    let t = Ticket(id: 1)
    return t.take(t.take(7))
}
"#).iter().any(|c| c == "use_after_move"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
enum E { Pair(Ticket, i64) }
fn use_it(move a: Ticket) -> i64 { consume(move a); return 7 }
fn main() -> i64 {
    let t = Ticket(id: 1)
    let e = E.Pair(t, use_it(move t))
    match e { E.Pair(x, n) => { consume(move x); return n } }
}
"#).iter().any(|c| c == "use_after_move"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
struct Boxed { a: Ticket, b: i64 }
fn use_it(move a: Ticket) -> i64 { consume(move a); return 7 }
fn main() -> i64 {
    let t = Ticket(id: 1)
    let b = Boxed(a: t, b: use_it(move t))
    consume(move b.a)
    return b.b
}
"#).iter().any(|c| c == "use_after_move"));

        assert!(check_codes(r#"
struct P { x: i64, y: i64 }
fn main() -> i64 { return P(x: 1, x: 2).x }
"#).iter().any(|c| c == "duplicate_field"));

        assert!(check_codes(r#"
struct P { x: i64, y: i64 }
fn main() -> i64 { return P(y: 2, x: 1).x }
"#).is_empty());

        assert!(check_codes(r#"
linear struct T { id: i64 }
fn f(move x: T, n: i64) -> i64 { consume(move x); return n }
fn main() -> i64 {
    let t = T(id: 1)
    return f(move t, match true { _ => { return 7 } })
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct T { id: i64 }
fn f(move x: T, n: i64) -> i64 { consume(move x); return n }
fn main() -> i64 {
    return f(move T(id: 1), match true { _ => { return 7 } })
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct T { id: i64 }
fn f(mut a: T, move b: T) -> i64 { consume(move b); return a.id }
fn main() -> i64 {
    let mut t = T(id: 1)
    return f(mut t, move t)
}
"#).iter().any(|c| c == "use_after_move"));

        assert!(check_codes(r#"
linear struct T { id: i64 }
struct T { id: i64 }
fn main() -> i64 {
    let t = T(id: 7)
    return t.id
}
"#).iter().any(|c| c == "duplicate_symbol"));

        assert!(check_codes(r#"
struct S<T> { a: T, a: T }
fn main() -> i64 { return 7 }
"#).iter().any(|c| c == "duplicate_field"));

        assert!(check_codes(r#"
linear struct T { id: i64 }
fn main() -> i64 {
    let t = T(id: 7)
    return (t, 7).1
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct T { id: i64 }
fn main() -> i64 { return T(id: 7).id }
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct T { id: i64 }
fn relay(move a: T) -> T { return a }
fn g(i: i64, n: i64) -> i64 { return n }
fn main() -> i64 {
    let mut t = T(id: 1)
    return g(relay(move t).id, match true { true => { return 7 }, false => 2 })
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct T { id: i64 }
impl T {
    fn get_id(self) -> i64 { return self.id }
}
fn main() -> i64 { return T(id: 7).get_id() }
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct T { id: i64 }
fn peek(x: T) -> i64 { return x.id }
fn main() -> i64 { return peek(T(id: 7)) }
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct T { id: i64 }
fn main() -> i64 {
    if Option.Some(T(id: 7)).is_some() { return 7 }
    return 0
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct T { id: i64 }
fn main() -> i64 {
    if T(id: 7) == T(id: 7) { return 7 }
    return 0
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct T { id: i64 }
fn main() -> i64 {
    let _s = to_str(T(id: 7))
    return 7
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
fn main() -> i64 {
    consume()
    return 7
}
"#).iter().any(|c| c == "arity_mismatch"));

        assert!(check_codes(r#"
linear struct T { id: i64 }
impl T {
    fn get_id(mut self) -> i64 { return self.id }
    fn finish(move self) -> i64 { let n = self.id; consume(move self); return n }
}
fn main() -> i64 {
    let mut t = T(id: 7)
    let x = t.get_id()
    let p = (t, x)
    let y = p.1
    let (t2, _) = p
    consume(move t2)
    return y + T(id: 0).finish()
}
"#).is_empty());

        assert!(check_codes(r#"
linear struct T { id: i64 }
fn main() -> i64 {
    let x = Some(T(id: 7))
    return len(list(None, x))
}
"#).iter().any(|c| c == "linear_in_collection"));

        assert!(check_codes(r#"
linear struct T { id: i64 }
fn main() -> i64 {
    let xs = [None, Some(T(id: 7))]
    return len(xs)
}
"#).iter().any(|c| c == "linear_in_collection"));

        assert!(check_codes(r#"
linear struct T { id: i64 }
fn main() -> i64 {
    let m = {"a": None, "b": Some(T(id: 7))}
    return len(m)
}
"#).iter().any(|c| c == "linear_in_collection"));

        let check_with_bank = |src: &str| -> Vec<String> {
            let tokens = crate::lexer::lex(src).expect("lex");
            let mut prog = crate::parser::Parser::new(tokens).parse_program().expect("parse");
            prog.structs[0].module = Some("bank".into());
            let count = assign_expr_ids(&mut prog);
            check_program(&prog, count).0.into_iter().map(|d| d.code.to_string()).collect()
        };

        assert!(check_with_bank(r#"
linear struct Receipt { id: i64 }
struct Boxed { r: Receipt }
enum Hold { One(Receipt), Empty }
fn issue() -> Receipt { return Receipt(id: 7) }
fn main() -> i64 {
    let r = issue()
    consume(move (r, 1))
    return 7
}
"#).iter().any(|c| c == "private_linear_consume"));

        assert!(check_with_bank(r#"
linear struct Receipt { id: i64 }
struct Wrap { r: Receipt }
fn issue() -> Receipt { return Receipt(id: 7) }
fn main() -> i64 {
    let w = Wrap(r: issue())
    consume(move w)
    return 7
}
"#).iter().any(|c| c == "private_linear_consume"));

        assert!(check_with_bank(r#"
linear struct Receipt { id: i64 }
fn issue() -> Receipt { return Receipt(id: 7) }
fn main() -> i64 {
    consume(move Some(issue()))
    return 7
}
"#).iter().any(|c| c == "private_linear_consume"));

        assert!(check_codes(r#"
fn choose<A>(x: A) -> A { ensures result <= 255; return x }
fn main() -> i64 {
    let y: u8 = 2
    return len([y, choose(1)])
}
"#).is_empty());

        assert!(check_codes(r#"
fn choose<A>(x: A) -> A { ensures result <= 255; return x }
fn main() -> i64 {
    let y: u8 = 2
    return len({1: (y, None), 2: (choose(1), Some(7))})
}
"#).is_empty());

        assert!(check_codes(r#"
linear struct T { id: i64 }
fn main() -> i64 {
    let mut x = None
    if true { x = Some(T(id: 7)) }
    return 7
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_with_bank(r#"
linear struct T { id: i64 }
fn issue() -> T { return T(id: 7) }
fn main() -> i64 {
    let mut x = None
    if true { x = Some(issue()) }
    let n = if x.is_some() { 7 } else { 0 }
    consume(move (1, x))
    return n
}
"#).iter().any(|c| c == "private_linear_consume"));

        assert!(check_with_bank(r#"
linear struct T { id: i64 }
fn issue() -> T { return T(id: 7) }
fn main() -> i64 {
    let mut x = None
    let mut i = 0
    while i < 1 { x = Some(issue()); i += 1 }
    let n = if x.is_some() { 7 } else { 0 }
    consume(move (1, x))
    return n
}
"#).iter().any(|c| c == "private_linear_consume"));

        assert!(check_codes(r#"
struct Box<A> { val: A }
fn read<A>(b: Box<A>) -> A { return b.val }
fn main() -> i64 {
    let v = read(Box(val: 7))
    return v
}
"#).is_empty());

        assert!(check_codes(r#"
fn choose<A>(x: A) -> A { ensures result <= 255; return x }
fn ident<A>(x: A) -> A { return x }
fn main() -> i64 {
    let y: u8 = 2
    return len([(y, None), ident((choose(1), Some(7)))])
}
"#).is_empty());

        assert!(check_with_bank(r#"
linear struct T { id: i64 }
fn issue() -> T { return T(id: 7) }
fn main() -> i64 {
    let (x, y) = (None, 0)
    if false { x = Some(1) } else { x = Some(issue()) }
    let n = if x.is_some() { 7 } else { 0 }
    consume(move x)
    return n
}
"#).iter().any(|c| c == "type_mismatch"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut x = None
    if true { x = Some(Ticket(id: 1)) } else { x = Some(Ticket(id: 2)) }
    consume(move x)
    return 7
}
"#).is_empty());

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut x = None
    while true { x = Some(Ticket(id: 1)); break }
    consume(move x)
    return 7
}
"#).is_empty());

        assert!(check_codes(r#"
struct Box<A> { val: A }
fn first<A>(xs: [Box<A>]) -> A { return xs[0].val }
fn main() -> i64 { return first([Box(val: 7)]) + first(list(Box(val: 7))) }
"#).is_empty());

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut x = None
    let mut n = 0
    for i in 0..3 { n += 1; x = Some(Ticket(id: n)); continue }
    consume(move x)
    return n
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut x = None
    while match true { _ => { x = Some(Ticket(id: 1)); false } } { break }
    return 7
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut x = None
    let mut n = 0
    for i in 1..4 { n += 1; x = Some(Ticket(id: n)); let x = 0; n += 1 }
    consume(move x)
    return n
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
fn choose<A>(x: A) -> A { ensures result <= 255; return x }
fn main() -> i64 {
    let y: u8 = 9
    let z: u8 = 6
    let mut x = None
    match false { true => { x = Some(y) } false => { x = Some(choose(6)) } }
    return if x.unwrap_or(z) == z { 7 } else { 1 }
}
"#).is_empty());

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut x = None
    while match true { _ => { x = Some(Ticket(id: 1)); true } } { break }
    for i in 0..2 { continue }
    consume(move x)
    return 7
}
"#).is_empty());

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut x = None
    let _ = forall i in 0..2 { match true { _ => { x = Some(Ticket(id: 1)); true } } }
    consume(move x)
    return 7
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut x = None
    let xs = [1, 2]
    let _ = xs.map(|i| match true { _ => { x = Some(Ticket(id: 1)); i } })
    consume(move x)
    return 7
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut x = None
    for i in 0..2 {
        if i == 1 { x = Some(Ticket(id: i)); break }
        continue
    }
    consume(move x)
    return 7
}
"#).is_empty());

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut x = None
    if false { x = Some(Ticket(id: 1)) } else {
        let _ = forall i in 0..2 { true and true }
    }
    consume(move x)
    return 7
}
"#).is_empty());

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut x = None
    for i in 0..2 {
        for j in 0..2 {
            if j == 1 { x = Some(Ticket(id: i)); break }
        }
        continue
    }
    consume(move x)
    return 7
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(!check_codes(r#"
fn choose<A>(x: A) -> A { ensures result <= 255; return x }
fn main() -> i64 {
    let a = None
    let (x, y) = (a, a)
    let v: u8 = 4
    x = Some(v)
    y = Some(300)
    return i64(choose(y.unwrap_or(v)))
}
"#).is_empty());

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn finish(move pair: (Option<Ticket>, i64)) -> i64 {
    let (v, k) = pair
    match v {
        Some(z) => { let n = z.id; consume(move z); return n }
        None => { return 0 }
    }
}
fn main() -> i64 {
    let mut t = (None, 0)
    for i in 1..3 { t.0 = Some(Ticket(id: i)); continue }
    return finish(move t)
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut x = None
    let mut n = 0
    for i in 0..2 {
        n += 1
        match i { 1 => { x = Some(Ticket(id: i)) } _ => { if true {}; continue } }
        break
    }
    consume(move x)
    return n
}
"#).is_empty());

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut x = None
    for i in [1, 0] {
        if i == 0 { x = Some(Ticket(id: i)); break }
        x = Some(Ticket(id: 1))
        break
    }
    consume(move x)
    return 9
}
"#).is_empty());

        assert!(!check_codes(r#"
fn choose<A>(x: A) -> A { ensures result <= 255; return x }
fn main() -> i64 {
    let a = None
    let mut t = (a, a)
    let v: u8 = 4
    t.1 = match 1 { _ => { t.0 = Some(v); Some(300) } }
    return i64(choose(t.1.unwrap_or(v)))
}
"#).is_empty());

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut t = (None, 0)
    t.0 = match 1 { _ => { t.0 = Some(Ticket(id: 1)); Some(Ticket(id: 2)) } }
    consume(move t)
    return 7
}
"#).iter().any(|c| c == "linear_not_consumed"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut t = ((None, 0), 1)
    for i in 0..2 {
        match i { 1 => { t.0.0 = Some(Ticket(id: 7)) } _ => { t.0.0 = Some(Ticket(id: 7)) } }
        break
    }
    consume(move t)
    return 7
}
"#).is_empty());

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut t = None
    if false { t = Some(Ticket(id: 1)); consume(move t); return 1 }
    arena {}
    t = Some(Ticket(id: 2))
    consume(move t)
    return 7
}
"#).is_empty());

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut t = (None, 0)
    t.0 = match 1 { _ => { t.0 = Some(Ticket(id: 1)); consume(move t); Some(Ticket(id: 2)) } }
    return 7
}
"#).iter().any(|c| c == "use_after_move"));

        assert!(check_codes(r#"
linear struct Ticket { id: i64 }
fn main() -> i64 {
    let mut t = (Ticket(id: 1), 0)
    t.1 += match 1 { _ => { consume(move t); 2 } }
    return 7
}
"#).iter().any(|c| c == "use_after_move"));
    }

    #[test]
    fn type_prop_cache_handles_cycles_without_stale_backedges() {
        let make_struct = |name: &str, linear: bool, fields: Vec<(&str, Type)>| {
            Arc::new(StructDef {
                source_file: None,
                name: name.into(),
                type_params: Vec::new(),
                linear,
                value: false,
                opaque: false,
                fields: fields
                    .into_iter()
                    .map(|(fnm, ty)| FieldDef {
                        name: fnm.into(),
                        ty,
                        json: None,
                        line: 1,
                    })
                    .collect(),
                invariants: Vec::new(),
                module: None,
                line: 1,
            })
        };
        let mut structs = HashMap::new();
        structs.insert("Tok".into(), make_struct("Tok", true, vec![("id", Type::I64)]));
        structs.insert(
            "A".into(),
            make_struct("A", false, vec![("b", Type::Struct("B".into()))]),
        );
        structs.insert(
            "B".into(),
            make_struct(
                "B",
                false,
                vec![
                    ("a", Type::Struct("A".into())),
                    ("t", Type::Struct("Tok".into())),
                ],
            ),
        );
        structs.insert(
            "C".into(),
            make_struct("C", false, vec![("d", Type::Struct("D".into()))]),
        );
        structs.insert(
            "D".into(),
            make_struct("D", false, vec![("c", Type::Struct("C".into())), ("x", Type::I64)]),
        );
        structs.insert(
            "W1".into(),
            make_struct("W1", false, vec![("w2", Type::Struct("W2".into()))]),
        );
        structs.insert(
            "W2".into(),
            make_struct("W2", false, vec![("w1", Type::Struct("W1".into())), ("s", Type::StrBuf)]),
        );
        structs.insert(
            "S1".into(),
            make_struct("S1", false, vec![("s2", Type::Struct("S2".into()))]),
        );
        structs.insert(
            "S2".into(),
            make_struct(
                "S2",
                false,
                vec![
                    ("s1", Type::Struct("S1".into())),
                    ("xs", Type::List(Box::new(Type::I64))),
                ],
            ),
        );
        let enums: HashMap<String, Arc<EnumDef>> = HashMap::new();

        for query_order in [
            vec!["B", "A"],
            vec!["A", "B"],
        ] {
            let cache = TypePropCache::new();
            for name in query_order {
                let ty = Type::Struct(name.into());
                assert!(is_linear(&ty, &structs, &enums, &cache));
                assert!(!arena_payload_allowed(&ty, &structs, &enums, &cache));
            }
            assert!(!is_linear(&Type::Struct("C".into()), &structs, &enums, &cache));
            assert!(!is_linear(&Type::Struct("D".into()), &structs, &enums, &cache));
            assert!(arena_payload_allowed(&Type::Struct("C".into()), &structs, &enums, &cache));
            assert!(arena_payload_allowed(&Type::Struct("D".into()), &structs, &enums, &cache));
        }

        let cache = TypePropCache::new();
        assert!(contains_unclonable_chan_mut(&Type::Struct("W2".into()), &structs, &enums, &cache));
        assert!(contains_unclonable_chan_mut(&Type::Struct("W1".into()), &structs, &enums, &cache));
        assert!(!contains_unclonable_chan_mut(&Type::Struct("C".into()), &structs, &enums, &cache));
        assert!(contains_shared_mut_collection(&Type::Struct("S2".into()), &structs, &enums, &cache));
        assert!(contains_shared_mut_collection(&Type::Struct("S1".into()), &structs, &enums, &cache));
        assert!(!contains_shared_mut_collection(&Type::Struct("C".into()), &structs, &enums, &cache));
        let mut seen = Vec::new();
        let mut vis = HashSet::new();
        let found = visit_shared_collections(
            &Type::Struct("S1".into()),
            &structs,
            &enums,
            &cache,
            &mut vis,
            &mut |t| {
                seen.push(t.clone());
                false
            },
        );
        assert!(!found);
        assert_eq!(seen, vec![Type::List(Box::new(Type::I64))]);
    }

    #[test]
    fn nested_probe_rollback_restores_private_queues_and_cache() {
        let src = r#"struct Box<T> { val: T }
impl<T> Box<T> {
    fn get(self) -> T { return self.val }
}
fn id<T>(x: T) -> T needs { io } { return x }
fn work(x: i32) -> i32 needs { io } {
    return x
}
"#;
        let tokens = crate::lexer::lex(src).expect("lex");
        let mut prog = crate::parser::Parser::new(tokens).parse_program().expect("parse");
        let count = assign_expr_ids(&mut prog);
        let mut info = CheckInfo {
            text_uses: HashMap::new(),
            systems: systems::Systems::default(),
            collection_origins: HashMap::new(),
            tuple_elem_origins: HashMap::new(),
            parent_tuple_origin: HashMap::new(),
            refined_types: HashMap::new(),
            unresolved_chans: Vec::new(),
            scoped_priv_funcs: HashMap::new(),
            priv_func_names: HashSet::new(),
            traits: HashMap::new(),
            trait_impls: HashSet::new(),
            generic_trait_impls: HashSet::new(),
            trait_impl_methods: HashSet::new(),
            used_caps: HashSet::new(),
            locked_targets: Vec::new(),
            readonly_lock_block_ids: HashSet::new(),
            view_loop_iters: HashSet::new(),
            viewed_vars: Vec::new(),
            in_flight_linear: Vec::new(),
            next_block_id: 1,
            info: TypeInfo::new(count),
            mono: MonoState::from_program(&prog, count),
            type_props: TypePropCache::new(),
            probe_depth: 0,
            undo_log: Vec::new(),
        };
        let orig_expr_len = info.info.expr_types.len();
        let orig_next_expr = info.mono.next_expr_id;
        let orig_func_count = info.mono.concrete_func_order.len();
        let orig_struct_count = info.mono.concrete_struct_order.len();
        let orig_impl_count = info.mono.concrete_impls.len();
        let orig_method_count = info.mono.concrete_methods.len();

        let outer = info.begin_probe();
        let s1 = info
            .mono
            .instantiate_struct("Box", &[Type::I32], &mut info.info.expr_types)
            .expect("box i32");
        let f1 = info
            .mono
            .instantiate_func("id", &[Type::I32], &mut info.info.expr_types)
            .expect("id i32");
        info.set(0, Type::I32);
        info.insert_call_target(0, f1.clone());
        info.insert_struct_target(0, s1.clone());
        info.mark_used_cap("io");
        assert!(!is_linear(
            &Type::Struct(s1.clone()),
            &info.mono.concrete_structs,
            &info.mono.concrete_enums,
            &info.type_props,
        ));

        let inner = info.begin_probe();
        let s2 = info
            .mono
            .instantiate_struct("Box", &[Type::Bool], &mut info.info.expr_types)
            .expect("box bool");
        let f2 = info
            .mono
            .instantiate_func("id", &[Type::Bool], &mut info.info.expr_types)
            .expect("id bool");
        info.set(0, Type::Bool);
        info.insert_call_target(0, f2.clone());
        assert!(info.mono.concrete_structs.contains_key(&s2));
        assert!(info.mono.concrete_funcs.contains_key(&f2));
        info.rollback_probe(inner);

        assert!(!info.mono.concrete_structs.contains_key(&s2));
        assert!(!info.mono.concrete_funcs.contains_key(&f2));
        assert!(info.mono.concrete_structs.contains_key(&s1));
        assert!(info.mono.concrete_funcs.contains_key(&f1));
        assert_eq!(info.info.expr_types[0], Type::I32);
        assert_eq!(info.info.call_targets.get(&0).map(String::as_str), Some(f1.as_str()));

        info.rollback_probe(outer);

        assert_eq!(info.probe_depth, 0);
        assert!(info.undo_log.is_empty());
        assert_eq!(info.info.expr_types.len(), orig_expr_len);
        assert_eq!(info.info.expr_types[0], Type::Unknown);
        assert_eq!(info.mono.next_expr_id, orig_next_expr);
        assert_eq!(info.mono.concrete_func_order.len(), orig_func_count);
        assert_eq!(info.mono.concrete_struct_order.len(), orig_struct_count);
        assert_eq!(info.mono.concrete_impls.len(), orig_impl_count);
        assert_eq!(info.mono.concrete_methods.len(), orig_method_count);
        assert!(info.mono.pending_funcs.is_empty());
        assert!(info.mono.pending_methods.is_empty());
        assert!(info.mono.reverse_struct.is_empty());
        assert!(info.mono.func_instantiations.is_empty());
        assert!(info.info.call_targets.is_empty());
        assert!(info.info.struct_targets.is_empty());
        assert!(info.used_caps.is_empty());
        assert_eq!(info.next_block_id, 1);
        assert!(info.type_props.0.borrow().struct_props.is_empty());
        assert!(info.type_props.0.borrow().probe_undo.is_empty());
    }

    #[test]
    fn invalid_lambda_forwards_handler_escape_and_rolls_back() {
        let src = r#"effect Clock { fn now() -> i64 }
fn tick<T>(x: T) -> i64 needs { Clock } { return Clock.now() }
fn bad() needs { io } {
    let f = |v| tick(true)
}
"#;
        let tokens = crate::lexer::lex(src).expect("lex");
        let mut prog = crate::parser::Parser::new(tokens).parse_program().expect("parse");
        let count = assign_expr_ids(&mut prog);
        let (diags, ti, cp) = check_program(&prog, count);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code, "handler_escape");
        assert!(ti.call_targets.is_empty());
        assert_eq!(cp.funcs.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), vec!["bad"]);
    }

    #[test]
    fn type_prop_cache_incomplete_defs_and_speculative_probe_rollback() {
        let mk_struct = |name: &str, linear: bool, fields: Vec<(&str, Type)>| {
            Arc::new(StructDef {
                source_file: None,
                name: name.into(),
                type_params: Vec::new(),
                linear,
                value: false,
                opaque: false,
                fields: fields
                    .into_iter()
                    .map(|(fnm, ty)| FieldDef {
                        name: fnm.into(),
                        ty,
                        json: None,
                        line: 1,
                    })
                    .collect(),
                invariants: Vec::new(),
                module: None,
                line: 1,
            })
        };
        let mut structs = HashMap::new();
        let enums = HashMap::new();
        structs.insert("Mid".into(), mk_struct("Mid", false, vec![("m", Type::Struct("Leaf".into()))]));
        structs.insert("Outer".into(), mk_struct("Outer", false, vec![("p", Type::Struct("Mid".into()))]));
        let cache = TypePropCache::new();
        let outer = Type::Struct("Outer".into());

        assert!(!cache.query(PROP_LINEAR, &outer, &structs, &enums));
        assert!(!cache.query(PROP_CHAN_UNCLONABLE, &outer, &structs, &enums));
        assert!(!cache.query(PROP_SHARED_COLLECTION, &outer, &structs, &enums));
        assert!(cache.query(PROP_ARENA_FORBIDDEN, &outer, &structs, &enums));
        assert!(cache.0.borrow().struct_props.is_empty());

        cache.begin_probe();
        structs.insert("Leaf".into(), mk_struct("Leaf", false, vec![("x", Type::I64)]));
        assert!(!cache.query(PROP_LINEAR, &outer, &structs, &enums));
        assert!(!cache.query(PROP_CHAN_UNCLONABLE, &outer, &structs, &enums));
        assert!(!cache.query(PROP_SHARED_COLLECTION, &outer, &structs, &enums));
        assert!(!cache.query(PROP_ARENA_FORBIDDEN, &outer, &structs, &enums));
        cache.rollback_probe();
        structs.remove("Leaf");

        assert!(cache.0.borrow().struct_props.is_empty());
        assert!(cache.query(PROP_ARENA_FORBIDDEN, &outer, &structs, &enums));

        structs.insert("Leaf".into(), mk_struct("Leaf", true, vec![("s", Type::StrBuf)]));
        assert!(cache.query(PROP_LINEAR, &outer, &structs, &enums));
        assert!(cache.query(PROP_CHAN_UNCLONABLE, &outer, &structs, &enums));
        assert!(cache.query(PROP_SHARED_COLLECTION, &outer, &structs, &enums));
        assert!(cache.query(PROP_ARENA_FORBIDDEN, &outer, &structs, &enums));
        assert!(cache.0.borrow().struct_props.contains_key("Outer"));
    }

    #[test]
    fn systems_operations_and_cleanups_undo_per_key_in_nested_probes() {
        let mut info = CheckInfo {
            text_uses: HashMap::new(),
            systems: systems::Systems::default(),
            collection_origins: HashMap::new(),
            tuple_elem_origins: HashMap::new(),
            parent_tuple_origin: HashMap::new(),
            refined_types: HashMap::new(),
            unresolved_chans: Vec::new(),
            scoped_priv_funcs: HashMap::new(),
            priv_func_names: HashSet::new(),
            traits: HashMap::new(),
            trait_impls: HashSet::new(),
            generic_trait_impls: HashSet::new(),
            trait_impl_methods: HashSet::new(),
            used_caps: HashSet::new(),
            locked_targets: Vec::new(),
            readonly_lock_block_ids: HashSet::new(),
            view_loop_iters: HashSet::new(),
            viewed_vars: Vec::new(),
            in_flight_linear: Vec::new(),
            next_block_id: 1,
            info: TypeInfo::new(4),
            mono: MonoState::from_program(
                &Program {
                    imports: Vec::new(),
                    items: Vec::new(),
                    structs: Vec::new(),
                    enums: Vec::new(),
                    traits: Vec::new(),
                    impls: Vec::new(),
                    funcs: Vec::new(),
                    tests: Vec::new(),
                    fuzzes: Vec::new(),
                },
                4,
            ),
            type_props: TypePropCache::new(),
            probe_depth: 0,
            undo_log: Vec::new(),
        };
        info.insert_system_operation(1, ("Clock".into(), "now".into()));
        info.insert_system_cleanup(2, ("drop_a".into(), Type::I64));

        let outer = info.begin_probe();
        info.insert_system_operation(1, ("Clock".into(), "override".into()));
        info.insert_system_operation(3, ("Log".into(), "emit".into()));
        info.insert_system_cleanup(2, ("drop_b".into(), Type::Bool));
        info.insert_system_cleanup(4, ("drop_c".into(), Type::Str));

        let inner = info.begin_probe();
        info.insert_system_operation(3, ("Log".into(), "inner".into()));
        info.insert_system_cleanup(4, ("drop_inner".into(), Type::F64));
        info.rollback_probe(inner);

        assert_eq!(info.systems.operations.get(&3), Some(&("Log".into(), "emit".into())));
        assert_eq!(info.systems.cleanups.get(&4), Some(&("drop_c".into(), Type::Str)));

        info.rollback_probe(outer);
        assert_eq!(info.systems.operations.len(), 1);
        assert_eq!(info.systems.operations.get(&1), Some(&("Clock".into(), "now".into())));
        assert_eq!(info.systems.cleanups.len(), 1);
        assert_eq!(info.systems.cleanups.get(&2), Some(&("drop_a".into(), Type::I64)));
    }

    #[test]
    fn zero_varenv_clones_in_active_tx_for_control_flow_probes() {
        let check_zero_clones = |label: &str, src: &str| {
            let tokens = crate::lexer::lex(src).expect("lex");
            let mut program = crate::parser::Parser::new(tokens).parse_program().expect("parse");
            let count = assign_expr_ids(&mut program);
            VAR_ENV_TX_CLONE_CALLS.with(|c| c.set(0));
            VAR_ENV_TX_CLONE_BINDINGS.with(|c| c.set(0));
            let (diags, _, _) = check_program(&program, count);
            let calls = VAR_ENV_TX_CLONE_CALLS.with(|c| c.get());
            let bindings = VAR_ENV_TX_CLONE_BINDINGS.with(|c| c.get());
            assert!(diags.is_empty(), "{label} diagnostics: {diags:?}");
            assert_eq!(calls, 0, "{label}: expected 0 VarEnv clones during tx_depth > 0, got {calls} ({bindings} bindings)");
            assert_eq!(bindings, 0, "{label}: expected 0 cloned bindings during tx_depth > 0, got {bindings}");
        };

        let mut cond_src = String::from("fn one() -> i64 { return 1 }\nfn work(p: i64) {\nlet xs = [1]\n");
        for i in 0..100 {
            cond_src.push_str(&format!("let x{i} = [if true {{ one() }} else {{ one() }}]\n"));
        }
        cond_src.push_str("}\n");
        check_zero_clones("conditional", &cond_src);

        let mut sc_src = String::from("fn work(p: i64) {\nlet xs = [1]\n");
        for i in 0..100 {
            sc_src.push_str(&format!("let x{i} = [true and false]\n"));
        }
        sc_src.push_str("}\n");
        check_zero_clones("short_circuit", &sc_src);

        let mut match_src = String::from("fn one() -> i64 { return 1 }\nfn work(p: i64) {\nlet xs = [1]\n");
        for i in 0..100 {
            match_src.push_str(&format!(
                "let x{i} = [match Some(one()) {{ Option.Some(v) => {{ let y = v; y + p }}, Option.None => one() }}]\n"
            ));
        }
        match_src.push_str("}\n");
        check_zero_clones("match_expr", &match_src);

        let mut unwrap_src = String::from("fn one() -> i64 { return 1 }\nfn work(p: i64) {\nlet xs = [1]\n");
        for i in 0..100 {
            unwrap_src.push_str(&format!("let x{i} = [Some(one()).unwrap_or(one() + p)]\n"));
        }
        unwrap_src.push_str("}\n");
        check_zero_clones("unwrap_or", &unwrap_src);

        let mut cb_src = String::from("fn work(p: i64) {\nlet xs = [1, 2]\n");
        for i in 0..100 {
            cb_src.push_str(&format!("let x{i} = [xs.map(|v| v + 1 + p).len()]\n"));
        }
        cb_src.push_str("}\n");
        check_zero_clones("callbacks", &cb_src);

        let nested_stmt_in_probe = r#"fn one() -> i64 { return 1 }
fn work(p: i64) {
    let a = 1
    let b = 2
    let c = [match Some(p) {
        Option.Some(v) => {
            let mut acc = v;
            if acc > 0 { acc = acc + a } else { acc = acc + b };
            for i in range(0, 3) { acc = acc + i };
            while acc < 0 { acc = acc + 1 };
            defer { let d = acc };
            acc
        }
        Option.None => one()
    }]
}
"#;
        check_zero_clones("nested_stmts_in_match_probe", nested_stmt_in_probe);
    }
}
