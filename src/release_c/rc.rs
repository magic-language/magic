use super::*;

fn mark_chan_heap_slices(
    ty: &CType,
    structs: &HashMap<&str, &MirStruct>,
    enums: &HashMap<&str, &MirEnum>,
    visited: &mut HashSet<String>,
    out: &mut BTreeSet<CType>,
) {
    match ty {
        CType::Slice(inner) => {
            out.insert((**inner).clone());
            mark_chan_heap_slices(inner, structs, enums, visited, out);
        }
        CType::Option(inner) | CType::Pool(inner) | CType::Table(inner) => mark_chan_heap_slices(inner, structs, enums, visited, out),
        CType::Result(ok, err) => {
            mark_chan_heap_slices(ok, structs, enums, visited, out);
            mark_chan_heap_slices(err, structs, enums, visited, out);
        }
        CType::Map(k, v) => {
            mark_chan_heap_slices(k, structs, enums, visited, out);
            mark_chan_heap_slices(v, structs, enums, visited, out);
        }
        CType::Set(k) => {
            mark_chan_heap_slices(k, structs, enums, visited, out);
        }
        CType::Struct(sname) => {
            let key = format!("S:{sname}");
            if !visited.insert(key.clone()) {
                return;
            }
            if let Some(sd) = structs.get(sname.as_str()) {
                for (_, ft) in &sd.fields {
                    mark_chan_heap_slices(&CType::from_mir(ft), structs, enums, visited, out);
                }
            }
            visited.remove(&key);
        }
        CType::Enum(ename) => {
            let key = format!("E:{ename}");
            if !visited.insert(key.clone()) {
                return;
            }
            if let Some(ed) = enums.get(ename.as_str()) {
                for (_, fields) in &ed.variants {
                    for ft in fields {
                        mark_chan_heap_slices(&CType::from_mir(ft), structs, enums, visited, out);
                    }
                }
            }
            visited.remove(&key);
        }
        _ => {}
    }
}

pub(super) fn collect_heap_slices(
    mir: &MirProgram,
    eligible: &HashSet<&str>,
    compound_types: &[CType],
    growing: &BTreeSet<CType>,
    structs: &HashMap<&str, &MirStruct>,
    enums: &HashMap<&str, &MirEnum>,
) -> BTreeSet<CType> {
    let mut out = growing.clone();
    for ty in compound_types {
        match ty {
            CType::Map(k, v) => {
                out.insert((**k).clone());
                out.insert((**v).clone());
            }
            CType::Set(k) => {
                out.insert((**k).clone());
            }
            CType::Chan(inner) | CType::Mutex(inner) | CType::Table(inner) => {
                let mut visited = HashSet::new();
                mark_chan_heap_slices(inner, structs, enums, &mut visited, &mut out);
            }
            _ => {}
        }
    }
    let struct_map: HashMap<&str, &MirStruct> = mir.structs.iter().map(|s| (s.name.as_str(), s)).collect();
    for f in &mir.funcs {
        if eligible.contains(f.name.as_str()) {
            collect_heap_slices_stmts(&f.body, &struct_map, enums, &mut out);
        }
    }
    out
}

fn collect_json_decode_slices(
    ty: &Type,
    structs: &HashMap<&str, &MirStruct>,
    visiting: &mut HashSet<String>,
    out: &mut BTreeSet<CType>,
) {
    match ty {
        Type::List(elem) => {
            out.insert(CType::from_mir(elem));
            collect_json_decode_slices(elem, structs, visiting, out);
        }
        Type::Option(inner) => collect_json_decode_slices(inner, structs, visiting, out),
        Type::Result(ok, err) => {
            collect_json_decode_slices(ok, structs, visiting, out);
            collect_json_decode_slices(err, structs, visiting, out);
        }
        Type::Map(k, v) => {
            out.insert(CType::from_mir(k));
            collect_json_decode_slices(v, structs, visiting, out);
        }
        Type::Struct(name) => {
            if visiting.insert(name.clone()) {
                if let Some(sd) = structs.get(name.as_str()) {
                    for (_, fty) in &sd.fields {
                        collect_json_decode_slices(fty, structs, visiting, out);
                    }
                }
                visiting.remove(name);
            }
        }
        _ => {}
    }
}

fn collect_heap_slices_expr(
    e: &MirExpr,
    structs: &HashMap<&str, &MirStruct>,
    enums: &HashMap<&str, &MirEnum>,
    out: &mut BTreeSet<CType>,
) {
    match &e.kind {
        MirExprKind::ListLit(items) => {
            if let Type::List(ref elem_ty) = e.ty {
                out.insert(CType::from_mir(elem_ty));
            }
            for it in items {
                collect_heap_slices_expr(it, structs, enums, out);
            }
        }
        MirExprKind::Intrinsic { name, args } => {
            if name == "args" || name == "json_array_items" || name == "fs_list_dir" {
                out.insert(CType::Str);
            } else if name == "json_decode" {
                collect_json_decode_slices(&e.ty, structs, &mut HashSet::new(), out);
            } else if matches!(
                name.as_str(),
                "fs_pread" | "fs_read_bytes" | "str_to_bytes" | "to_le_bytes" | "view_to_owned"
                    | "sha256_bytes" | "sha512_bytes" | "argon2id_hash" | "argon2id_hash_ex" | "hmac_sha256" | "hex_decode"
                    | "base64_decode" | "base64url_decode" | "rand_bytes"
                    | "ed25519_public_key" | "ed25519_sign" | "tcp_read_bytes" | "tcp_read_ctx" | "http_req_body_bytes" | "http_client_read"
                    | "http_request_ctx_bytes"
            ) {
                out.insert(CType::U8);
            } else if name == "list_slice" || name == "list_copy" || name == "parallel_map_with" {
                if let Type::List(ref elem_ty) = e.ty {
                    out.insert(CType::from_mir(elem_ty));
                }
            } else if name == "map_keys" {
                if let Some(Type::Map(k, _)) = args.first().map(|a| &a.ty) {
                    out.insert(CType::from_mir(k));
                }
            } else if name == "map_values" {
                if let Some(Type::Map(_, v)) = args.first().map(|a| &a.ty) {
                    out.insert(CType::from_mir(v));
                }
            } else if name == "set_items" {
                if let Some(Type::Set(k)) = args.first().map(|a| &a.ty) {
                    out.insert(CType::from_mir(k));
                }
            }
            for a in args {
                collect_heap_slices_expr(a, structs, enums, out);
            }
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
        | MirExprKind::Try { expr, .. } => collect_heap_slices_expr(expr, structs, enums, out),
        MirExprKind::DeepClone(expr) => {
            let mut visited = HashSet::new();
            mark_chan_heap_slices(&CType::from_mir(&e.ty), structs, enums, &mut visited, out);
            collect_heap_slices_expr(expr, structs, enums, out);
        }
        MirExprKind::ConstructWrapper { payload: Some(expr), .. } => collect_heap_slices_expr(expr, structs, enums, out),
        MirExprKind::BinOp { lhs, rhs, .. }
        | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
        | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
        | MirExprKind::PoolInsert { pool: lhs, val: rhs }
        | MirExprKind::PoolGet { pool: lhs, id: rhs }
        | MirExprKind::PoolRemove { pool: lhs, id: rhs } => {
            collect_heap_slices_expr(lhs, structs, enums, out);
            collect_heap_slices_expr(rhs, structs, enums, out);
        }
        MirExprKind::PoolSet { pool, id, val } => {
            collect_heap_slices_expr(pool, structs, enums, out);
            collect_heap_slices_expr(id, structs, enums, out);
            collect_heap_slices_expr(val, structs, enums, out);
        }
        MirExprKind::If { cond, then_expr, else_expr } => {
            collect_heap_slices_expr(cond, structs, enums, out);
            collect_heap_slices_expr(then_expr, structs, enums, out);
            collect_heap_slices_expr(else_expr, structs, enums, out);
        }
        MirExprKind::Construct { fields, .. }
        | MirExprKind::ConstructEnum { fields, .. }
        | MirExprKind::Interp(fields) => {
            for f in fields {
                collect_heap_slices_expr(f, structs, enums, out);
            }
        }
        MirExprKind::MapLit(entries) => {
            for (k, v) in entries {
                collect_heap_slices_expr(k, structs, enums, out);
                collect_heap_slices_expr(v, structs, enums, out);
            }
        }
        MirExprKind::Call { args, .. } => {
            for a in args {
                collect_heap_slices_expr(&a.expr, structs, enums, out);
            }
        }
        _ => {}
    }
}

fn collect_heap_slices_stmts(
    stmts: &[MirStmt],
    structs: &HashMap<&str, &MirStruct>,
    enums: &HashMap<&str, &MirEnum>,
    out: &mut BTreeSet<CType>,
) {
    for s in stmts {
        match s {
            MirStmt::Assign { expr, .. }
            | MirStmt::Expr(expr)
            | MirStmt::Assert { cond: expr, .. } => collect_heap_slices_expr(expr, structs, enums, out),
            MirStmt::PlaceSet { place, val, .. } => {
                fn walk_place(
                    p: &MirPlace,
                    structs: &HashMap<&str, &MirStruct>,
                    enums: &HashMap<&str, &MirEnum>,
                    out: &mut BTreeSet<CType>,
                ) {
                    match p {
                        MirPlace::Local(_) => {}
                        MirPlace::Field(b, ..) => walk_place(b, structs, enums, out),
                        MirPlace::Index(b, idx, ..) => {
                            walk_place(b, structs, enums, out);
                            collect_heap_slices_expr(idx, structs, enums, out);
                        }
                    }
                }
                walk_place(place, structs, enums, out);
                collect_heap_slices_expr(val, structs, enums, out);
            }
            MirStmt::SliceSet { slice, idx, val, .. } => {
                collect_heap_slices_expr(slice, structs, enums, out);
                collect_heap_slices_expr(idx, structs, enums, out);
                collect_heap_slices_expr(val, structs, enums, out);
            }
            MirStmt::If { cond, then_body, else_body } => {
                collect_heap_slices_expr(cond, structs, enums, out);
                collect_heap_slices_stmts(then_body, structs, enums, out);
                collect_heap_slices_stmts(else_body, structs, enums, out);
            }
            MirStmt::While { cond, step, body } => {
                collect_heap_slices_expr(cond, structs, enums, out);
                collect_heap_slices_stmts(step, structs, enums, out);
                collect_heap_slices_stmts(body, structs, enums, out);
            }
            MirStmt::Match { scrutinee, arms } => {
                collect_heap_slices_expr(scrutinee, structs, enums, out);
                for a in arms {
                    collect_heap_slices_stmts(&a.body, structs, enums, out);
                }
            }
            MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } => {
                collect_heap_slices_stmts(body, structs, enums, out);
            }
            MirStmt::LockScope { mutex, body, .. } => {
                collect_heap_slices_expr(mutex, structs, enums, out);
                collect_heap_slices_stmts(body, structs, enums, out);
            }
            MirStmt::Spawn { args, .. } => {
                for a in args {
                    collect_heap_slices_expr(a, structs, enums, out);
                }
            }
            MirStmt::Return { val: Some(e), .. } => collect_heap_slices_expr(e, structs, enums, out),
            _ => {}
        }
    }
}

pub(super) fn ty_needs_rc(
    ty: &CType,
    managed_structs: &HashSet<String>,
    managed_enums: &HashSet<String>,
    heap_slices: &BTreeSet<CType>,
) -> bool {
    match ty {
        CType::Context | CType::Str | CType::StrBuf | CType::Map(_, _) | CType::Set(_) | CType::Pool(_) | CType::Table(_) | CType::Chan(_) | CType::Mutex(_) => true,
        CType::Slice(inner) => heap_slices.contains(inner),
        CType::Option(inner) => ty_needs_rc(inner, managed_structs, managed_enums, heap_slices),
        CType::Result(ok, err) => {
            ty_needs_rc(ok, managed_structs, managed_enums, heap_slices)
                || ty_needs_rc(err, managed_structs, managed_enums, heap_slices)
        }
        CType::Struct(name) => managed_structs.contains(name),
        CType::Enum(name) => managed_enums.contains(name),
        _ => false,
    }
}

pub(super) fn compute_managed_types(
    structs: &HashMap<&str, &MirStruct>,
    enums: &HashMap<&str, &MirEnum>,
    heap_slices: &BTreeSet<CType>,
) -> (HashSet<String>, HashSet<String>) {
    let mut managed_structs = HashSet::new();
    let mut managed_enums = HashSet::new();
    loop {
        let before = managed_structs.len() + managed_enums.len();
        for (name, sd) in structs {
            if managed_structs.contains(*name) {
                continue;
            }
            if sd.fields.iter().any(|(_, ft)| {
                ty_needs_rc(&CType::from_mir(ft), &managed_structs, &managed_enums, heap_slices)
            }) {
                managed_structs.insert((*name).to_string());
            }
        }
        for (name, ed) in enums {
            if managed_enums.contains(*name) {
                continue;
            }
            if ed.variants.iter().any(|(_, fields)| {
                fields.iter().any(|ft| {
                    ty_needs_rc(&CType::from_mir(ft), &managed_structs, &managed_enums, heap_slices)
                })
            }) {
                managed_enums.insert((*name).to_string());
            }
        }
        if managed_structs.len() + managed_enums.len() == before {
            return (managed_structs, managed_enums);
        }
    }
}

fn place_root(place: &MirPlace) -> usize {
    match place {
        MirPlace::Local(id) => *id,
        MirPlace::Field(base, _, _) | MirPlace::Index(base, ..) => place_root(base),
    }
}

fn collect_mutated_params_place(place: &MirPlace, f: &MirFunc, out: &mut HashSet<usize>) {
    match place {
        MirPlace::Local(_) => {}
        MirPlace::Field(base, ..) => collect_mutated_params_place(base, f, out),
        MirPlace::Index(base, idx, ..) => {
            collect_mutated_params_place(base, f, out);
            collect_mutated_params_expr(idx, f, out);
        }
    }
}

fn collect_mutated_params_expr(e: &MirExpr, f: &MirFunc, out: &mut HashSet<usize>) {
    match &e.kind {
        MirExprKind::Call { args, .. } => {
            for a in args {
                if let Some(ref p) = a.mut_place {
                    let root = place_root(p);
                    if f.locals.get(root).is_some_and(|l| l.is_param && !l.is_mut_param) {
                        out.insert(root);
                    }
                }
                collect_mutated_params_expr(&a.expr, f, out);
            }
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
        | MirExprKind::Try { expr, .. }
        | MirExprKind::DeepClone(expr) => collect_mutated_params_expr(expr, f, out),
        MirExprKind::ConstructWrapper { payload: Some(expr), .. } => collect_mutated_params_expr(expr, f, out),
        MirExprKind::BinOp { lhs, rhs, .. }
        | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
        | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
        | MirExprKind::PoolInsert { pool: lhs, val: rhs }
        | MirExprKind::PoolGet { pool: lhs, id: rhs }
        | MirExprKind::PoolRemove { pool: lhs, id: rhs } => {
            collect_mutated_params_expr(lhs, f, out);
            collect_mutated_params_expr(rhs, f, out);
        }
        MirExprKind::PoolSet { pool, id, val } => {
            collect_mutated_params_expr(pool, f, out);
            collect_mutated_params_expr(id, f, out);
            collect_mutated_params_expr(val, f, out);
        }
        MirExprKind::If { cond, then_expr, else_expr } => {
            collect_mutated_params_expr(cond, f, out);
            collect_mutated_params_expr(then_expr, f, out);
            collect_mutated_params_expr(else_expr, f, out);
        }
        MirExprKind::Construct { fields, .. }
        | MirExprKind::ConstructEnum { fields, .. }
        | MirExprKind::Intrinsic { args: fields, .. }
        | MirExprKind::ListLit(fields)
        | MirExprKind::Interp(fields) => {
            for item in fields {
                collect_mutated_params_expr(item, f, out);
            }
        }
        MirExprKind::MapLit(entries) => {
            for (k, v) in entries {
                collect_mutated_params_expr(k, f, out);
                collect_mutated_params_expr(v, f, out);
            }
        }
        _ => {}
    }
}

fn collect_mutated_params_stmts(stmts: &[MirStmt], f: &MirFunc, out: &mut HashSet<usize>) {
    for s in stmts {
        match s {
            MirStmt::Assign { dst, is_decl, expr } => {
                if !*is_decl && f.locals.get(*dst).is_some_and(|l| l.is_param && !l.is_mut_param) {
                    out.insert(*dst);
                }
                collect_mutated_params_expr(expr, f, out);
            }
            MirStmt::PlaceSet { place, val, .. } => {
                let root = place_root(place);
                if f.locals.get(root).is_some_and(|l| l.is_param && !l.is_mut_param) {
                    out.insert(root);
                }
                collect_mutated_params_place(place, f, out);
                collect_mutated_params_expr(val, f, out);
            }
            MirStmt::SliceSet { slice, idx, val, .. } => {
                collect_mutated_params_expr(slice, f, out);
                collect_mutated_params_expr(idx, f, out);
                collect_mutated_params_expr(val, f, out);
            }
            MirStmt::Expr(e) | MirStmt::Assert { cond: e, .. } | MirStmt::Return { val: Some(e), .. } => {
                collect_mutated_params_expr(e, f, out);
            }
            MirStmt::If { cond, then_body, else_body } => {
                collect_mutated_params_expr(cond, f, out);
                collect_mutated_params_stmts(then_body, f, out);
                collect_mutated_params_stmts(else_body, f, out);
            }
            MirStmt::While { cond, step, body } => {
                collect_mutated_params_expr(cond, f, out);
                collect_mutated_params_stmts(step, f, out);
                collect_mutated_params_stmts(body, f, out);
            }
            MirStmt::Match { scrutinee, arms } => {
                collect_mutated_params_expr(scrutinee, f, out);
                for a in arms {
                    collect_mutated_params_stmts(&a.body, f, out);
                }
            }
            MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } => collect_mutated_params_stmts(body, f, out),
            MirStmt::LockScope { mutex, body, .. } => {
                collect_mutated_params_expr(mutex, f, out);
                collect_mutated_params_stmts(body, f, out);
            }
            MirStmt::Spawn { args, .. } => {
                for a in args {
                    collect_mutated_params_expr(a, f, out);
                }
            }
            _ => {}
        }
    }
}

pub(super) fn collect_mutated_params(f: &MirFunc) -> HashSet<usize> {
    let mut out = HashSet::new();
    collect_mutated_params_stmts(&f.body, f, &mut out);
    out
}

pub(super) fn expr_has_try(e: &MirExpr) -> bool {
    match &e.kind {
        MirExprKind::Try { .. } => true,
        MirExprKind::UnaryOp { expr, .. }
        | MirExprKind::Cast { expr, .. }
        | MirExprKind::FieldGet { base: expr, .. }
        | MirExprKind::SliceLen { slice: expr }
        | MirExprKind::PoolNew { cap: expr, .. }
        | MirExprKind::PoolLen { pool: expr }
        | MirExprKind::PoolCap { pool: expr }
        | MirExprKind::IdIndex { id: expr }
        | MirExprKind::IdGen { id: expr }
        | MirExprKind::DeepClone(expr) => expr_has_try(expr),
        MirExprKind::ConstructWrapper { payload: Some(expr), .. } => expr_has_try(expr),
        MirExprKind::BinOp { lhs, rhs, .. }
        | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
        | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
        | MirExprKind::PoolInsert { pool: lhs, val: rhs }
        | MirExprKind::PoolGet { pool: lhs, id: rhs }
        | MirExprKind::PoolRemove { pool: lhs, id: rhs } => expr_has_try(lhs) || expr_has_try(rhs),
        MirExprKind::PoolSet { pool, id, val } => expr_has_try(pool) || expr_has_try(id) || expr_has_try(val),
        MirExprKind::If { cond, then_expr, else_expr } => {
            expr_has_try(cond) || expr_has_try(then_expr) || expr_has_try(else_expr)
        }
        MirExprKind::Construct { fields, .. }
        | MirExprKind::ConstructEnum { fields, .. }
        | MirExprKind::Intrinsic { args: fields, .. }
        | MirExprKind::ListLit(fields)
        | MirExprKind::Interp(fields) => fields.iter().any(expr_has_try),
        MirExprKind::MapLit(entries) => entries.iter().any(|(k, v)| expr_has_try(k) || expr_has_try(v)),
        MirExprKind::Call { args, .. } => args.iter().any(|a| expr_has_try(&a.expr)),
        _ => false,
    }
}

fn place_reads_local(place: &MirPlace, target: usize) -> bool {
    match place {
        MirPlace::Local(id) => *id == target,
        MirPlace::Field(base, ..) => place_reads_local(base, target),
        MirPlace::Index(base, index, ..) => place_reads_local(base, target) || expr_reads_local(index, target),
    }
}

pub(super) fn stmt_uses_local(stmt: &MirStmt, target: usize) -> bool {
    let uses = |e: &MirExpr| expr_reads_local(e, target);
    let block_uses = |body: &[MirStmt]| body.iter().any(|stmt| stmt_uses_local(stmt, target));
    match stmt {
        MirStmt::Assign { dst, expr, .. } => *dst == target || uses(expr),
        MirStmt::PlaceSet { place, val, .. } => place_reads_local(place, target) || uses(val),
        MirStmt::SliceSet { slice, idx, val, .. } => uses(slice) || uses(idx) || uses(val),
        MirStmt::Expr(expr) | MirStmt::Assert { cond: expr, .. } | MirStmt::Return { val: Some(expr), .. } => uses(expr),
        MirStmt::If { cond, then_body, else_body } => uses(cond) || block_uses(then_body) || block_uses(else_body),
        MirStmt::While { cond, step, body } => uses(cond) || block_uses(step) || block_uses(body),
        MirStmt::Match { scrutinee, arms } => uses(scrutinee) || arms.iter().any(|arm| block_uses(&arm.body)),
        MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } => block_uses(body),
        MirStmt::LockScope { mutex, body, .. } => uses(mutex) || block_uses(body),
        MirStmt::Spawn { args, .. } => args.iter().any(uses),
        MirStmt::Break { .. } | MirStmt::Continue { .. } | MirStmt::Return { val: None, .. } => false,
    }
}

pub(super) fn expr_reads_local(e: &MirExpr, target: usize) -> bool {
    match &e.kind {
        MirExprKind::Local(id) => *id == target,
        MirExprKind::UnaryOp { expr, .. }
        | MirExprKind::Cast { expr, .. }
        | MirExprKind::FieldGet { base: expr, .. }
        | MirExprKind::SliceLen { slice: expr }
        | MirExprKind::PoolNew { cap: expr, .. }
        | MirExprKind::PoolLen { pool: expr }
        | MirExprKind::PoolCap { pool: expr }
        | MirExprKind::IdIndex { id: expr }
        | MirExprKind::IdGen { id: expr }
        | MirExprKind::Try { expr, .. }
        | MirExprKind::DeepClone(expr) => expr_reads_local(expr, target),
        MirExprKind::ConstructWrapper { payload: Some(expr), .. } => expr_reads_local(expr, target),
        MirExprKind::BinOp { lhs, rhs, .. }
        | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
        | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
        | MirExprKind::PoolInsert { pool: lhs, val: rhs }
        | MirExprKind::PoolGet { pool: lhs, id: rhs }
        | MirExprKind::PoolRemove { pool: lhs, id: rhs } => {
            expr_reads_local(lhs, target) || expr_reads_local(rhs, target)
        }
        MirExprKind::PoolSet { pool, id, val } => {
            expr_reads_local(pool, target) || expr_reads_local(id, target) || expr_reads_local(val, target)
        }
        MirExprKind::If { cond, then_expr, else_expr } => {
            expr_reads_local(cond, target)
                || expr_reads_local(then_expr, target)
                || expr_reads_local(else_expr, target)
        }
        MirExprKind::Construct { fields, .. }
        | MirExprKind::ConstructEnum { fields, .. }
        | MirExprKind::Intrinsic { args: fields, .. }
        | MirExprKind::ListLit(fields)
        | MirExprKind::Interp(fields) => fields.iter().any(|f| expr_reads_local(f, target)),
        MirExprKind::MapLit(entries) => {
            entries.iter().any(|(k, v)| expr_reads_local(k, target) || expr_reads_local(v, target))
        }
        MirExprKind::Call { args, .. } => args.iter().any(|a| {
            expr_reads_local(&a.expr, target)
                || a.mut_place.as_ref().is_some_and(|p| place_reads_local(p, target))
        }),
        MirExprKind::Lambda { captures, .. } => captures.iter().any(|(id, _)| *id == target),
        _ => false,
    }
}

fn plain_scalar(ty: &Type) -> bool {
    ty.is_numeric() || *ty == Type::Bool
}

pub(super) fn is_borrowable_place(expr: &MirExpr) -> bool {
    match &expr.kind {
        MirExprKind::Local(_) => true,
        MirExprKind::FieldGet { base, .. } => is_borrowable_place(base),
        MirExprKind::SliceGet { slice, idx, .. } => {
            matches!(slice.ty, Type::List(_) | Type::Array(..))
                && is_borrowable_place(slice)
                && readonly_index(idx)
        }
        _ => false,
    }
}

fn readonly_index(expr: &MirExpr) -> bool {
    match &expr.kind {
        MirExprKind::Local(_) | MirExprKind::ConstInt(_) => true,
        MirExprKind::BinOp { lhs, rhs, .. } => readonly_index(lhs) && readonly_index(rhs),
        MirExprKind::UnaryOp { expr, .. } | MirExprKind::Cast { expr, .. } => readonly_index(expr),
        _ => false,
    }
}

pub(super) fn borrowed_struct_functions<'a>(
    funcs: &HashMap<&'a str, &MirFunc>,
    eligible: &HashSet<&str>,
    managed_structs: &HashSet<String>,
) -> HashSet<&'a str> {
    let mut readers: HashSet<_> = funcs.iter().filter_map(|(&name, f)| {
        let borrowable = |ty: &Type| matches!(ty, Type::Struct(s) if managed_structs.contains(s));
        (eligible.contains(name) && f.extern_c.is_none() && plain_scalar(&f.ret)
            && f.params.iter().any(|p| borrowable(&p.ty))
            && f.params.iter().all(|p| !p.is_mut && (plain_scalar(&p.ty) || borrowable(&p.ty))))
            .then_some(name)
    }).collect();
    loop {
        let rejected: Vec<_> = readers.iter().copied()
            .filter(|name| !scalar_reader_block(&funcs[name].body, funcs[name], &readers))
            .collect();
        if rejected.is_empty() {
            return readers;
        }
        for name in rejected {
            readers.remove(name);
        }
    }
}

fn scalar_reader_block(stmts: &[MirStmt], f: &MirFunc, readers: &HashSet<&str>) -> bool {
    let read = |expr| scalar_reader_expr(expr, readers);
    let block = |stmts| scalar_reader_block(stmts, f, readers);
    stmts.iter().all(|stmt| match stmt {
        MirStmt::Assign { dst, expr, .. } => plain_scalar(&f.locals[*dst].ty) && read(expr),
        MirStmt::If { cond, then_body, else_body } => read(cond) && block(then_body) && block(else_body),
        MirStmt::While { cond, step, body } => read(cond) && block(step) && block(body),
        MirStmt::Return { val: Some(expr), .. } | MirStmt::Assert { cond: expr, .. } => read(expr),
        MirStmt::Break { .. } | MirStmt::Continue { .. } => true,
        _ => false,
    })
}

fn scalar_reader_expr(expr: &MirExpr, readers: &HashSet<&str>) -> bool {
    if !plain_scalar(&expr.ty) {
        return false;
    }
    let read = |expr| scalar_reader_expr(expr, readers);
    match &expr.kind {
        MirExprKind::ConstInt(_) | MirExprKind::ConstFloat(_) | MirExprKind::ConstBool(_)
        | MirExprKind::Zero | MirExprKind::Local(_) => true,
        MirExprKind::BinOp { lhs, rhs, .. } => read(lhs) && read(rhs),
        MirExprKind::UnaryOp { expr, .. } | MirExprKind::Cast { expr, .. } => read(expr),
        MirExprKind::SliceLen { slice } => matches!(slice.ty, Type::List(_) | Type::Array(..))
            && is_borrowable_place(slice),
        MirExprKind::FieldGet { .. } | MirExprKind::SliceGet { .. } => is_borrowable_place(expr),
        MirExprKind::Call { func, args } => readers.contains(func.as_str()) && args.iter().all(|arg| {
            arg.mut_place.is_none()
                && if matches!(arg.expr.ty, Type::Struct(_)) {
                    is_borrowable_place(&arg.expr)
                } else {
                    read(&arg.expr)
                }
        }),
        MirExprKind::If { cond, then_expr, else_expr } => read(cond) && read(then_expr) && read(else_expr),
        _ => false,
    }
}

pub(super) fn is_scalar_atom(expr: &MirExpr) -> bool {
    plain_scalar(&expr.ty) && matches!(expr.kind, MirExprKind::Local(_) | MirExprKind::ConstBool(_)
        | MirExprKind::ConstInt(_) | MirExprKind::ConstFloat(_))
}

pub(super) struct SliceReservation {
    pub local: usize,
    pub elem: CType,
    pub len: usize,
}

#[derive(Default)]
pub(super) struct Moves {
    pub reads: HashMap<*const MirExpr, bool>,
    pub no_cleanup: HashSet<usize>,
    pub bounded_lists: HashSet<usize>,
    pub reserve_before: HashMap<*const MirStmt, Vec<SliceReservation>>,
    pub reserved_lists: HashMap<*const MirExpr, usize>,
}

pub(super) fn collect_moves(stmts: &[MirStmt], f: &MirFunc, ctx: &CEmitCtx, out: &mut Moves) {
    let mut owned = HashMap::new();
    for (i, stmt) in stmts.iter().enumerate() {
        let transfer = |local| -> Option<bool> {
            let start = *owned.get(&local)?;
            let between = &stmts[start..i];
            if between.iter().chain(&stmts[i + 1..]).any(|s| stmt_uses_local(s, local)) {
                return None;
            }
            let needs_reset = !between.iter().all(|s| {
                matches!(s, MirStmt::Assign { expr, .. } if !expr_has_try(expr))
            });
            Some(needs_reset)
        };
        match stmt {
            MirStmt::Assign { dst, is_decl: true, expr } => {
                find_moves(expr, &|local| {
                    (local != *dst).then(|| transfer(local)).flatten()
                        .map(|needs_reset| needs_reset || expr_has_try(expr))
                }, out);
                if ctx.needs_rc(&CType::from_mir(&f.locals[*dst].ty)) {
                    owned.insert(*dst, i + 1);
                }
                if matches!(&expr.kind, MirExprKind::Intrinsic { name, .. } if name == "arena_list")
                    && !stmts[i + 1..].iter().any(|s| stmt_mutates_local(s, *dst))
                {
                    out.bounded_lists.insert(*dst);
                }
            }
            MirStmt::Return { val: Some(expr), .. } => {
                find_moves(expr, &|local| {
                    transfer(local).map(|needs_reset| needs_reset || expr_has_try(expr))
                }, out);
            }
            MirStmt::If { then_body, else_body, .. } => {
                collect_moves(then_body, f, ctx, out);
                collect_moves(else_body, f, ctx, out);
            }
            MirStmt::While { body, .. } | MirStmt::ArenaScope { body }
            | MirStmt::LockScope { body, .. } => collect_moves(body, f, ctx, out),
            MirStmt::Match { arms, .. } => {
                for arm in arms {
                    collect_moves(&arm.body, f, ctx, out);
                }
            }
            _ => {}
        }
    }
    if ctx.small_slices {
        reserve_owned_lists(stmts, ctx, out);
    }
    collect_borrow_aliases(stmts, f, ctx, out);
}

fn place_root_local(place: &MirPlace) -> usize {
    match place {
        MirPlace::Local(id) => *id,
        MirPlace::Field(base, ..) | MirPlace::Index(base, ..) => place_root_local(base),
    }
}

fn expr_mutates_local(e: &MirExpr, target: usize) -> bool {
    match &e.kind {
        MirExprKind::Call { args, .. } => args.iter().any(|a| {
            a.mut_place.as_ref().is_some_and(|p| place_root_local(p) == target)
                || expr_mutates_local(&a.expr, target)
        }),
        MirExprKind::UnaryOp { expr, .. }
        | MirExprKind::Cast { expr, .. }
        | MirExprKind::FieldGet { base: expr, .. }
        | MirExprKind::SliceLen { slice: expr }
        | MirExprKind::PoolNew { cap: expr, .. }
        | MirExprKind::PoolLen { pool: expr }
        | MirExprKind::PoolCap { pool: expr }
        | MirExprKind::IdIndex { id: expr }
        | MirExprKind::IdGen { id: expr }
        | MirExprKind::Try { expr, .. }
        | MirExprKind::DeepClone(expr) => expr_mutates_local(expr, target),
        MirExprKind::ConstructWrapper { payload: Some(expr), .. } => expr_mutates_local(expr, target),
        MirExprKind::BinOp { lhs, rhs, .. }
        | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
        | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
        | MirExprKind::PoolInsert { pool: lhs, val: rhs }
        | MirExprKind::PoolGet { pool: lhs, id: rhs }
        | MirExprKind::PoolRemove { pool: lhs, id: rhs } => {
            expr_mutates_local(lhs, target) || expr_mutates_local(rhs, target)
        }
        MirExprKind::PoolSet { pool, id, val } => {
            expr_mutates_local(pool, target) || expr_mutates_local(id, target) || expr_mutates_local(val, target)
        }
        MirExprKind::If { cond, then_expr, else_expr } => {
            expr_mutates_local(cond, target) || expr_mutates_local(then_expr, target) || expr_mutates_local(else_expr, target)
        }
        MirExprKind::Construct { fields, .. }
        | MirExprKind::ConstructEnum { fields, .. }
        | MirExprKind::ListLit(fields)
        | MirExprKind::Interp(fields)
        | MirExprKind::Intrinsic { args: fields, .. } => fields.iter().any(|x| expr_mutates_local(x, target)),
        MirExprKind::MapLit(entries) => entries.iter().any(|(k, v)| expr_mutates_local(k, target) || expr_mutates_local(v, target)),
        _ => false,
    }
}

fn place_mutates_local(place: &MirPlace, target: usize) -> bool {
    match place {
        MirPlace::Local(id) => *id == target,
        MirPlace::Field(base, ..) => place_mutates_local(base, target),
        MirPlace::Index(base, idx, ..) => place_mutates_local(base, target) || expr_mutates_local(idx, target),
    }
}

fn stmt_mutates_local(stmt: &MirStmt, target: usize) -> bool {
    let block = |body: &[MirStmt]| body.iter().any(|s| stmt_mutates_local(s, target));
    match stmt {
        MirStmt::Assign { dst, expr, .. } => *dst == target || expr_mutates_local(expr, target),
        MirStmt::PlaceSet { place, val } => place_mutates_local(place, target) || expr_mutates_local(val, target),
        MirStmt::SliceSet { slice, idx, val, .. } => {
            expr_mutates_local(slice, target) || expr_mutates_local(idx, target) || expr_mutates_local(val, target)
        }
        MirStmt::Expr(expr) | MirStmt::Assert { cond: expr, .. } | MirStmt::Return { val: Some(expr), .. } => {
            expr_mutates_local(expr, target)
        }
        MirStmt::If { cond, then_body, else_body } => {
            expr_mutates_local(cond, target) || block(then_body) || block(else_body)
        }
        MirStmt::While { cond, step, body } => {
            expr_mutates_local(cond, target) || block(step) || block(body)
        }
        MirStmt::Match { scrutinee, arms } => {
            expr_mutates_local(scrutinee, target) || arms.iter().any(|arm| block(&arm.body))
        }
        MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } => block(body),
        MirStmt::LockScope { mutex, body, .. } => expr_mutates_local(mutex, target) || block(body),
        MirStmt::Spawn { .. } => true,
        MirStmt::Break { .. } | MirStmt::Continue { .. } | MirStmt::Return { val: None, .. } => false,
    }
}

fn expr_moves_local(e: &MirExpr, target: usize, reads: &HashMap<*const MirExpr, bool>) -> bool {
    match &e.kind {
        MirExprKind::Local(id) => *id == target && reads.contains_key(&(e as *const MirExpr)),
        MirExprKind::UnaryOp { expr, .. }
        | MirExprKind::Cast { expr, .. }
        | MirExprKind::FieldGet { base: expr, .. }
        | MirExprKind::SliceLen { slice: expr }
        | MirExprKind::PoolNew { cap: expr, .. }
        | MirExprKind::PoolLen { pool: expr }
        | MirExprKind::PoolCap { pool: expr }
        | MirExprKind::IdIndex { id: expr }
        | MirExprKind::IdGen { id: expr }
        | MirExprKind::Try { expr, .. }
        | MirExprKind::DeepClone(expr) => expr_moves_local(expr, target, reads),
        MirExprKind::ConstructWrapper { payload: Some(expr), .. } => expr_moves_local(expr, target, reads),
        MirExprKind::BinOp { lhs, rhs, .. }
        | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
        | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
        | MirExprKind::PoolInsert { pool: lhs, val: rhs }
        | MirExprKind::PoolGet { pool: lhs, id: rhs }
        | MirExprKind::PoolRemove { pool: lhs, id: rhs } => {
            expr_moves_local(lhs, target, reads) || expr_moves_local(rhs, target, reads)
        }
        MirExprKind::PoolSet { pool, id, val } => {
            expr_moves_local(pool, target, reads) || expr_moves_local(id, target, reads) || expr_moves_local(val, target, reads)
        }
        MirExprKind::If { cond, then_expr, else_expr } => {
            expr_moves_local(cond, target, reads) || expr_moves_local(then_expr, target, reads) || expr_moves_local(else_expr, target, reads)
        }
        MirExprKind::Construct { fields, .. }
        | MirExprKind::ConstructEnum { fields, .. }
        | MirExprKind::ListLit(fields)
        | MirExprKind::Interp(fields)
        | MirExprKind::Intrinsic { args: fields, .. } => fields.iter().any(|x| expr_moves_local(x, target, reads)),
        MirExprKind::Call { args, .. } => args.iter().any(|a| expr_moves_local(&a.expr, target, reads)),
        MirExprKind::MapLit(entries) => entries.iter().any(|(k, v)| expr_moves_local(k, target, reads) || expr_moves_local(v, target, reads)),
        _ => false,
    }
}

fn place_moves_local(place: &MirPlace, target: usize, reads: &HashMap<*const MirExpr, bool>) -> bool {
    match place {
        MirPlace::Local(_) => false,
        MirPlace::Field(base, ..) => place_moves_local(base, target, reads),
        MirPlace::Index(base, idx, ..) => {
            place_moves_local(base, target, reads) || expr_moves_local(idx, target, reads)
        }
    }
}

fn stmt_moves_local(stmt: &MirStmt, target: usize, reads: &HashMap<*const MirExpr, bool>) -> bool {
    let block = |body: &[MirStmt]| body.iter().any(|s| stmt_moves_local(s, target, reads));
    match stmt {
        MirStmt::Assign { expr, .. }
        | MirStmt::Expr(expr)
        | MirStmt::Assert { cond: expr, .. }
        | MirStmt::Return { val: Some(expr), .. } => expr_moves_local(expr, target, reads),
        MirStmt::PlaceSet { place, val } => {
            place_moves_local(place, target, reads) || expr_moves_local(val, target, reads)
        }
        MirStmt::SliceSet { slice, idx, val, .. } => {
            expr_moves_local(slice, target, reads) || expr_moves_local(idx, target, reads) || expr_moves_local(val, target, reads)
        }
        MirStmt::If { cond, then_body, else_body } => {
            expr_moves_local(cond, target, reads) || block(then_body) || block(else_body)
        }
        MirStmt::While { cond, step, body } => {
            expr_moves_local(cond, target, reads) || block(step) || block(body)
        }
        MirStmt::Match { scrutinee, arms } => {
            expr_moves_local(scrutinee, target, reads) || arms.iter().any(|arm| block(&arm.body))
        }
        MirStmt::ArenaScope { body } | MirStmt::TaskScope { body } => block(body),
        MirStmt::LockScope { mutex, body, .. } => expr_moves_local(mutex, target, reads) || block(body),
        MirStmt::Spawn { args, .. } => args.iter().any(|a| expr_moves_local(a, target, reads)),
        MirStmt::Break { .. } | MirStmt::Continue { .. } | MirStmt::Return { val: None, .. } => false,
    }
}

fn collect_borrow_aliases(stmts: &[MirStmt], f: &MirFunc, ctx: &CEmitCtx, out: &mut Moves) {
    for (i, stmt) in stmts.iter().enumerate() {
        let MirStmt::Assign { dst, is_decl: true, expr } = stmt else { continue };
        let MirExprKind::Local(src) = expr.kind else { continue };
        if src == *dst
            || f.locals[src].ty == Type::Str
            || !ctx.needs_rc(&CType::from_mir(&f.locals[*dst].ty))
            || ctx.is_mut_ptr_local(f, src)
            || out.reads.contains_key(&(expr as *const MirExpr))
            || out.no_cleanup.contains(dst)
            || out.no_cleanup.contains(&src)
        {
            continue;
        }
        let Some(rel_last) = stmts[i + 1..].iter().rposition(|s| stmt_uses_local(s, *dst)) else {
            continue;
        };
        let live = &stmts[i + 1..=i + 1 + rel_last];
        if live.iter().any(|s| {
            stmt_mutates_local(s, src)
                || stmt_mutates_local(s, *dst)
                || stmt_moves_local(s, src, &out.reads)
                || stmt_moves_local(s, *dst, &out.reads)
        }) {
            continue;
        }
        out.reads.insert(expr, false);
        out.no_cleanup.insert(*dst);
        if out.bounded_lists.contains(&src) {
            out.bounded_lists.insert(*dst);
        }
    }
}

fn reserve_owned_lists(stmts: &[MirStmt], ctx: &CEmitCtx, out: &mut Moves) {
    let mut producers = HashMap::new();
    for (pos, stmt) in stmts.iter().enumerate() {
        let MirStmt::Assign { dst, is_decl: true, expr } = stmt else { continue };
        match &expr.kind {
            MirExprKind::Call { .. } if out.no_cleanup.contains(dst) => {
                producers.insert(*dst, pos);
            }
            MirExprKind::Local(src) if out.reads.get(&(expr as *const MirExpr)) == Some(&false) => {
                if let Some(&start) = producers.get(src) {
                    producers.insert(*dst, start);
                }
            }
            MirExprKind::ListLit(items) => {
                let Type::List(ty) = &expr.ty else { continue };
                let elem = CType::from_mir(ty);
                if elem == CType::U8 || ctx.growing.contains(&elem) || !ctx.needs_rc(&elem) {
                    continue;
                }
                let mut first = pos;
                for item in items {
                    if let MirExprKind::Local(id) = item.kind
                        && out.reads.get(&(item as *const MirExpr)) == Some(&false)
                        && let Some(&start) = producers.get(&id)
                    {
                        first = first.min(start);
                    } else {
                        first = pos;
                        break;
                    }
                }
                if first < pos && stmts[first..pos].iter().all(|stmt| {
                    matches!(stmt, MirStmt::Assign { is_decl: true, expr, .. } if !expr_has_try(expr))
                }) {
                    out.reserve_before.entry(&stmts[first]).or_default().push(
                        SliceReservation { local: *dst, elem, len: items.len() },
                    );
                    out.reserved_lists.insert(expr, *dst);
                }
            }
            _ => {}
        }
    }
}

fn find_moves(expr: &MirExpr, transfer: &dyn Fn(usize) -> Option<bool>, out: &mut Moves) {
    match &expr.kind {
        MirExprKind::Local(id) => {
            if let Some(needs_reset) = transfer(*id) {
                out.reads.insert(expr, needs_reset);
                if !needs_reset {
                    out.no_cleanup.insert(*id);
                }
            }
        }
        MirExprKind::Construct { fields, .. } | MirExprKind::ListLit(fields)
            if !matches!(expr.ty, Type::Array(..)) =>
        {
            for (i, field) in fields.iter().enumerate() {
                find_moves(field, &|local| {
                    if fields[..i].iter().chain(&fields[i + 1..]).any(|other| expr_reads_local(other, local)) {
                        None
                    } else {
                        transfer(local)
                    }
                }, out);
            }
        }
        _ => {}
    }
}

pub(super) fn is_pure_place(e: &MirExpr) -> bool {
    match &e.kind {
        MirExprKind::Local(_) => true,
        MirExprKind::FieldGet { base, .. } => is_pure_place(base),
        _ => false,
    }
}

pub(super) fn is_str_concat_expr(e: &MirExpr) -> Option<(&MirExpr, &MirExpr)> {
    match &e.kind {
        MirExprKind::BinOp { op: BinOp::Add, lhs, rhs, .. } if e.ty == Type::Str => Some((lhs, rhs)),
        MirExprKind::Intrinsic { name, args } if name == "str_concat" && args.len() == 2 => {
            Some((&args[0], &args[1]))
        }
        _ => None,
    }
}

pub(super) fn collect_self_append<'a>(dst: usize, expr: &'a MirExpr) -> Option<Vec<&'a MirExpr>> {
    let mut parts = Vec::new();
    let mut cur = expr;
    while let Some((lhs, rhs)) = is_str_concat_expr(cur) {
        if crate::mir_opt::may_mutate_local(rhs) {
            return None;
        }
        parts.push(rhs);
        cur = lhs;
    }
    if !parts.is_empty() && matches!(cur.kind, MirExprKind::Local(id) if id == dst) {
        parts.reverse();
        Some(parts)
    } else {
        None
    }
}

pub(super) fn emit_pure_place_lval(e: &MirExpr, f: &MirFunc, ctx: &CEmitCtx) -> String {
    match &e.kind {
        MirExprKind::Local(id) => ctx.local_value(f, *id),
        MirExprKind::FieldGet { base, field_name, .. } => {
            if let MirExprKind::Local(id) = base.kind {
                if ctx.is_mut_ptr_local(f, id) || ctx.borrows_struct(f, id) {
                    return format!("mg_l_{id}->mg_f_{field_name}");
                }
            }
            let access = if matches!(base.ty, Type::ArenaRef(_)) { "->" } else { "." };
            format!("({}){access}mg_f_{field_name}", emit_pure_place_lval(base, f, ctx))
        }
        _ => unreachable!(),
    }
}

pub(super) fn emit_str_runtime(c: &mut String) {
    c.push_str(r#"typedef struct mg_str_hdr {
    uint64_t rc;
    int64_t cap;
    char data[];
} mg_str_hdr;

#define MG_SSO_BIT (UINT64_C(1) << 63)
#define MG_SSO_MAX 24

typedef struct mg_str {
    uint64_t meta;
    union {
        struct {
            const char *ptr;
            mg_str_hdr *owner;
        } h;
        char buf[MG_SSO_MAX];
    } u;
} mg_str;

typedef struct mg_strbuf {
    uint64_t rc;
    mg_str_hdr *hdr;
    int64_t len;
} mg_strbuf;

static inline int64_t mg_str_len(mg_str s) {
    return (int64_t)(s.meta & ~MG_SSO_BIT);
}

static inline const char *mg_str_ptr(const mg_str *s) {
    return (s->meta & MG_SSO_BIT) ? s->u.buf : s->u.h.ptr;
}

static inline mg_str mg_str_from_static(const char *p, int64_t n) {
    return (mg_str){ (uint64_t)n, .u.h = { p, NULL } };
}

static inline mg_str mg_str_from_cstr(const char *p) {
    return mg_str_from_static(p, (int64_t)strlen(p));
}

static inline mg_str mg_str_make_sso(const char *p, int64_t n) {
    mg_str s;
    s.meta = MG_SSO_BIT | (uint64_t)n;
    if (n > 0) memcpy(s.u.buf, p, (size_t)n);
    return s;
}

static inline mg_str_hdr *mg_str_hdr_alloc(int64_t cap) {
    if (__builtin_expect(cap < 0 || (uint64_t)cap > SIZE_MAX - sizeof(mg_str_hdr) - 1u, 0)) mg_panic("string allocation overflow");
    size_t total = sizeof(mg_str_hdr) + (size_t)cap + 1u;
    mg_str_hdr *h = (mg_str_hdr *)malloc(total);
    if (__builtin_expect(!h, 0)) mg_panic("out of memory");
#if defined(MG_TELEMETRY_ENABLED)
    mg_rt_record_alloc((uint64_t)total);
#endif
    h->rc = 1;
    h->cap = cap;
    return h;
}

static inline mg_str mg_str_from_bytes(const char *p, int64_t n) {
    if (n <= 0) return mg_str_from_static("", 0);
    if (n <= MG_SSO_MAX) return mg_str_make_sso(p, n);
    mg_str_hdr *h = mg_str_hdr_alloc(n);
    memcpy(h->data, p, (size_t)n);
    h->data[n] = '\0';
    return (mg_str){ (uint64_t)n, .u.h = { h->data, h } };
}

static __attribute__((noinline, cold)) void mg_str_hdr_free(mg_str_hdr *h) {
    free(h);
}

static inline mg_str mg_retain_str(mg_str s) {
    if (!(s.meta & MG_SSO_BIT) && s.u.h.owner) MG_RC_INC(s.u.h.owner);
    return s;
}

static inline void mg_release_str(mg_str s) {
    if (!(s.meta & MG_SSO_BIT) && s.u.h.owner && __builtin_expect(MG_RC_DEC_IS_ZERO(s.u.h.owner), 0)) mg_str_hdr_free(s.u.h.owner);
}

static inline void mg_drop_str(mg_str *p) {
    mg_release_str(*p);
}

static inline mg_strbuf *mg_retain_strbuf(mg_strbuf *sb) {
    if (sb) MG_RC_INC(sb);
    return sb;
}

static inline void mg_release_strbuf(mg_strbuf *sb) {
    if (sb && __builtin_expect(MG_RC_DEC_IS_ZERO(sb), 0)) {
        if (sb->hdr && MG_RC_DEC_IS_ZERO(sb->hdr)) free(sb->hdr);
        free(sb);
    }
}

static inline void mg_drop_strbuf(mg_strbuf **p) {
    mg_release_strbuf(*p);
}

static inline void mg_strbuf_drop_inline(mg_strbuf *sb) {
    if (sb->hdr && MG_RC_DEC_IS_ZERO(sb->hdr)) free(sb->hdr);
    sb->hdr = NULL;
    sb->len = 0;
}

static inline int mg_str_compare(mg_str a, mg_str b) {
    int64_t alen = mg_str_len(a), blen = mg_str_len(b);
    size_t n = (size_t)(alen < blen ? alen : blen);
    int cmp = n ? memcmp(mg_str_ptr(&a), mg_str_ptr(&b), n) : 0;
    return cmp ? cmp : (alen > blen) - (alen < blen);
}

static inline bool mg_str_eq(mg_str a, mg_str b) {
    int64_t alen = mg_str_len(a);
    if (alen != mg_str_len(b)) return false;
    if (alen == 0) return true;
    const char *ap = mg_str_ptr(&a), *bp = mg_str_ptr(&b);
    if (ap == bp) return true;
    if (alen >= 8 && alen <= 16) {
        uint64_t a0, b0, a1, b1;
        memcpy(&a0, ap, 8);
        memcpy(&b0, bp, 8);
        memcpy(&a1, ap + alen - 8, 8);
        memcpy(&b1, bp + alen - 8, 8);
        return ((a0 ^ b0) | (a1 ^ b1)) == 0;
    }
    return memcmp(ap, bp, (size_t)alen) == 0;
}

static inline bool mg_str_eq_span(mg_str a, const char *p, int64_t n) {
    if (mg_str_len(a) != n) return false;
    if (n <= 0) return true;
    const char *ap = mg_str_ptr(&a);
    if (ap == p) return true;
    if (n >= 8 && n <= 16) {
        uint64_t a0, b0, a1, b1;
        memcpy(&a0, ap, 8);
        memcpy(&b0, p, 8);
        memcpy(&a1, ap + n - 8, 8);
        memcpy(&b1, p + n - 8, 8);
        return ((a0 ^ b0) | (a1 ^ b1)) == 0;
    }
    return memcmp(ap, p, (size_t)n) == 0;
}

#if !defined(MG_MULTI_TU) || defined(MG_IN_RT_TU)
MG_API uint64_t mg_hash_seed = UINT64_C(0x9e3779b97f4a7c15);
#else
extern uint64_t mg_hash_seed;
#endif

static inline uint64_t mg_mix64(uint64_t x) {
    x ^= x >> 30; x *= UINT64_C(0xbf58476d1ce4e5b9);
    x ^= x >> 27; x *= UINT64_C(0x94d049bb133111eb);
    x ^= x >> 31;
    return x;
}

#if !defined(MG_MULTI_TU) || defined(MG_IN_RT_TU)
MG_API __attribute__((constructor)) void mg_init_hash_seed(void) {
    const char *env = getenv("MAGIC_HASH_SEED");
    if (env && *env) {
        char *end = NULL;
        errno = 0;
        unsigned long long v = strtoull(env, &end, 0);
        if (!errno && end != env && !*end) {
            mg_hash_seed = (uint64_t)v;
            return;
        }
    }
    uint64_t seed = UINT64_C(0);
    bool have = false;
#if defined(__linux__)
    if (getrandom(&seed, sizeof(seed), 0) == (ssize_t)sizeof(seed)) have = true;
#endif
    if (!have) {
        FILE *ur = fopen("/dev/urandom", "rb");
        if (ur) {
            if (fread(&seed, 1u, sizeof(seed), ur) == sizeof(seed)) have = true;
            fclose(ur);
        }
    }
    if (!have) {
        struct timespec ts;
        clock_gettime(CLOCK_MONOTONIC, &ts);
        seed = ((uint64_t)ts.tv_sec * UINT64_C(1000000000) ^ (uint64_t)ts.tv_nsec);
        seed ^= ((uint64_t)getpid() << 32) ^ (uint64_t)(uintptr_t)&mg_hash_seed;
    }
    uint64_t mixed = mg_mix64(seed ^ UINT64_C(0x9e3779b97f4a7c15));
    mg_hash_seed = mixed ? mixed : UINT64_C(0x9e3779b97f4a7c15);
}
#else
extern void mg_init_hash_seed(void);
#endif

static inline uint64_t mg_hash_span(const char *p, size_t n) {
    const uint8_t *b = (const uint8_t *)p;
    uint64_t h = mg_hash_seed ^ ((uint64_t)n * UINT64_C(0x9e3779b97f4a7c15));
    size_t i = 0u;
    while (i + 8u <= n) {
        uint64_t w;
        memcpy(&w, b + i, 8u);
        h = (h ^ w) * UINT64_C(0xbf58476d1ce4e5b9);
        h ^= h >> 31;
        i += 8u;
    }
    if (i < n) {
        uint64_t tail = 0;
        size_t rem = n - i;
        if (rem >= 4u) {
            uint32_t w4;
            memcpy(&w4, b + i, 4u);
            tail = w4;
            i += 4u;
            rem -= 4u;
        }
        for (size_t j = 0u; j < rem; ++j) tail = (tail << 8) | b[i + j];
        h = (h ^ tail) * UINT64_C(0x94d049bb133111eb);
    }
    return mg_mix64(h);
}

static inline uint64_t mg_hash_bytes(const void *p, size_t n) {
    return mg_hash_span((const char *)p, n);
}

static inline uint64_t mg_hash_str(mg_str s) {
    return mg_hash_span(mg_str_ptr(&s), (size_t)mg_str_len(s));
}

static inline uint64_t mg_hash_u64(uint64_t x) {
    return mg_mix64(x ^ mg_hash_seed);
}

static inline int64_t mg_str_byte_at(mg_str s, int64_t i) {
    int64_t len = mg_str_len(s);
    return (i >= 0 && i < len) ? (int64_t)(uint8_t)mg_str_ptr(&s)[i] : INT64_C(-1);
}

static inline int64_t mg_str_find_byte(mg_str s, int64_t byte_val, int64_t start) {
    int64_t len = mg_str_len(s);
    if (start < 0) start = 0;
    if (start >= len) return INT64_C(-1);
    const char *sp = mg_str_ptr(&s) + start;
    size_t n = (size_t)(len - start);
    uint8_t target = (uint8_t)byte_val;
    size_t i = 0u;
#if defined(MG_USE_SSE2)
    if (n >= 16u) {
        const __m128i needle = _mm_set1_epi8((char)target);
        while (i + 16u <= n) {
            __m128i chunk = _mm_loadu_si128((const __m128i *)(const void *)(sp + i));
            int m = _mm_movemask_epi8(_mm_cmpeq_epi8(chunk, needle));
            if (m != 0) return start + (int64_t)i + (int64_t)__builtin_ctz((unsigned)m);
            i += 16u;
        }
    }
#endif
    for (; i < n; ++i) {
        if ((uint8_t)sp[i] == target) return start + (int64_t)i;
    }
    return INT64_C(-1);
}

static inline bool mg_continuation(char c) {
    return ((uint8_t)c & 0xc0) == 0x80;
}

static __attribute__((noinline, cold)) mg_str mg_str_slice_repair(
    const char *sp,
    int64_t start,
    int64_t end,
    int64_t a,
    int64_t b
) {
    int64_t prefix = (a - start) * 3;
    int64_t suffix = b == end ? 0 : 3;
    int64_t len = mg_add_chk(mg_add_chk(b - a, prefix, "<runtime>", 0), suffix, "<runtime>", 0);
    if (len <= MG_SSO_MAX) {
        mg_str out;
        out.meta = MG_SSO_BIT | (uint64_t)len;
        for (int64_t i = 0; i < prefix; i += 3) memcpy(out.u.buf + i, "\357\277\275", 3);
        memcpy(out.u.buf + prefix, sp + a, (size_t)(b - a));
        if (suffix) memcpy(out.u.buf + len - 3, "\357\277\275", 3);
        return out;
    }
    mg_str_hdr *h = mg_str_hdr_alloc(len);
    for (int64_t i = 0; i < prefix; i += 3) memcpy(h->data + i, "\357\277\275", 3);
    memcpy(h->data + prefix, sp + a, (size_t)(b - a));
    if (suffix) memcpy(h->data + len - 3, "\357\277\275", 3);
    h->data[len] = '\0';
    return (mg_str){ (uint64_t)len, .u.h = { h->data, h } };
}

static __attribute__((noinline, cold)) mg_str mg_str_slice_utf8_slow(
    const char *sp,
    int64_t slen,
    int64_t start,
    int64_t end
) {
    int64_t a = start, b = end;
    while (a < b && mg_continuation(sp[a])) ++a;
    if (b < slen) while (b > a && mg_continuation(sp[b])) --b;
    return mg_str_slice_repair(sp, start, end, a, b);
}

static __attribute__((noinline, cold)) mg_str mg_str_make_sso_slow(const char *p, int64_t n) {
    return mg_str_make_sso(p, n);
}

static inline mg_str mg_str_slice(mg_str s, int64_t start, int64_t end) {
    int64_t slen = mg_str_len(s);
    if (start < 0) start = 0;
    if (end > slen) end = slen;
    if (start >= end) return mg_str_from_static("", 0);
    const char *sp = mg_str_ptr(&s);
    if (__builtin_expect(mg_continuation(sp[start]) || (end < slen && mg_continuation(sp[end])), 0)) {
        return mg_str_slice_utf8_slow(sp, slen, start, end);
    }
    int64_t n = end - start;
    if (__builtin_expect((s.meta & MG_SSO_BIT) != 0, 0)) return mg_str_make_sso_slow(sp + start, n);
    mg_str_hdr *owner = s.u.h.owner;
    if (owner) MG_RC_INC(owner);
    return (mg_str){ (uint64_t)n, .u.h = { sp + start, owner } };
}

static inline int64_t mg_parse_i64_span(const char *sp, int64_t len) {
    int64_t i = 0;
    bool neg = false;
    if (i < len && sp[i] == '-') { neg = true; i++; }
    uint64_t acc = 0;
    while (i < len) {
        uint8_t c = (uint8_t)(sp[i] - '0');
        if (c > 9u) break;
        acc = acc * 10 + c;
        i++;
    }
    return (int64_t)(neg ? -acc : acc);
}

static __attribute__((noinline, cold)) int64_t mg_str_slice_parse_i64_slow(
    mg_str s,
    int64_t start,
    int64_t end,
    const char *file,
    int64_t line
) {
    (void)file;
    (void)line;
    int64_t slen = mg_str_len(s);
    if (start < 0) start = 0;
    if (end > slen) end = slen;
    if (start >= end) return INT64_C(0);
    const char *sp = mg_str_ptr(&s);
    int64_t a = start, b = end;
    while (a < b && mg_continuation(sp[a])) ++a;
    if (b < slen) while (b > a && mg_continuation(sp[b])) --b;
    if (b - a <= 0) return INT64_C(0);
    if (a == start && b == end) return mg_parse_i64_span(sp + a, b - a);
    int64_t prefix = (a - start) * 3;
    int64_t suffix = b == end ? 0 : 3;
    int64_t n = prefix + (b - a) + suffix;
    char stack_buf[64];
    char *tmp = n < (int64_t)sizeof(stack_buf) - 1 ? stack_buf : (char *)malloc((size_t)n + 1u);
    if (__builtin_expect(!tmp, 0)) mg_panic("out of memory");
    for (int64_t i = 0; i < prefix; i += 3) memcpy(tmp + i, "\357\277\275", 3u);
    memcpy(tmp + prefix, sp + a, (size_t)(b - a));
    if (suffix) memcpy(tmp + n - 3, "\357\277\275", 3u);
    int64_t v = mg_parse_i64_span(tmp, n);
    if (tmp != stack_buf) free(tmp);
    return v;
}

static inline int64_t mg_str_slice_parse_i64(
    mg_str s,
    int64_t start,
    int64_t end,
    const char *file,
    int64_t line
) {
    (void)file;
    (void)line;
    int64_t slen = mg_str_len(s);
    if (start < 0) start = 0;
    if (end > slen) end = slen;
    if (start >= end) return INT64_C(0);
    const char *sp = mg_str_ptr(&s);
    if (__builtin_expect(mg_continuation(sp[start]) || (end < slen && mg_continuation(sp[end])), 0)) {
        return mg_str_slice_parse_i64_slow(s, start, end, file, line);
    }
    return mg_parse_i64_span(sp + start, end - start);
}

static inline bool mg_str_starts_with(mg_str s, mg_str p) {
    int64_t plen = mg_str_len(p);
    return plen <= mg_str_len(s) && (plen == 0 || memcmp(mg_str_ptr(&s), mg_str_ptr(&p), (size_t)plen) == 0);
}

static inline int64_t mg_str_find(mg_str s, mg_str needle) {
    int64_t nlen = mg_str_len(needle);
    int64_t slen = mg_str_len(s);
    if (nlen == 0) return INT64_C(0);
    if (nlen > slen) return INT64_C(-1);
    const char *sp = mg_str_ptr(&s);
    const char *np = mg_str_ptr(&needle);
    if (nlen == 1) return mg_str_find_byte(s, (int64_t)(uint8_t)np[0], 0);
    uint8_t first = (uint8_t)np[0];
    uint8_t last = (uint8_t)np[nlen - 1];
    int64_t lim = slen - nlen;
    int64_t i = 0;
#if defined(MG_USE_SSE2)
    if (lim >= 15) {
        const __m128i v0 = _mm_set1_epi8((char)first);
        const __m128i v1 = _mm_set1_epi8((char)last);
        for (; i + 15 <= lim; i += 16) {
            const char *base = sp + i;
            __m128i b0 = _mm_loadu_si128((const __m128i *)(const void *)base);
            __m128i b1 = _mm_loadu_si128((const __m128i *)(const void *)(base + nlen - 1));
            unsigned mask = (unsigned)_mm_movemask_epi8(_mm_and_si128(_mm_cmpeq_epi8(b0, v0), _mm_cmpeq_epi8(b1, v1)));
            while (mask != 0u) {
                unsigned k = (unsigned)__builtin_ctz(mask);
                int64_t pos = i + (int64_t)k;
                if (memcmp(sp + pos, np, (size_t)nlen) == 0) return pos;
                mask &= mask - 1u;
            }
        }
    }
#endif
    for (; i <= lim; ++i) {
        if ((uint8_t)sp[i] == first && (uint8_t)sp[i + nlen - 1] == last && memcmp(sp + i, np, (size_t)nlen) == 0) return i;
    }
    return INT64_C(-1);
}

static inline bool mg_whitespace(const char *s, int64_t n) {
    const uint8_t *p = (const uint8_t *)s;
    if (n == 1) return p[0] == 32 || (p[0] >= 9 && p[0] <= 13);
    if (n == 2) return p[0] == 0xc2 && (p[1] == 0x85 || p[1] == 0xa0);
    if (n != 3) return false;
    uint32_t v = ((uint32_t)p[0] << 16) | ((uint32_t)p[1] << 8) | p[2];
    return v == 0xe19a80 || (v >= 0xe28080 && v <= 0xe2808a) || v == 0xe280a8 ||
        v == 0xe280a9 || v == 0xe280af || v == 0xe2819f || v == 0xe38080;
}

static inline mg_str mg_str_trim(mg_str s) {
    int64_t a = 0, b = mg_str_len(s);
    const char *sp = mg_str_ptr(&s);
    while (a < b) {
        int64_t next = a + 1;
        while (next < b && mg_continuation(sp[next])) ++next;
        if (!mg_whitespace(sp + a, next - a)) break;
        a = next;
    }
    while (a < b) {
        int64_t prev = b - 1;
        while (prev > a && mg_continuation(sp[prev])) --prev;
        if (!mg_whitespace(sp + prev, b - prev)) break;
        b = prev;
    }
    int64_t n = b - a;
    if (n <= 0) return mg_str_from_static("", 0);
    if (s.meta & MG_SSO_BIT) return mg_str_make_sso(sp + a, n);
    mg_str_hdr *owner = s.u.h.owner;
    if (owner) MG_RC_INC(owner);
    return (mg_str){ (uint64_t)n, .u.h = { sp + a, owner } };
}

static inline mg_str mg_str_to_lower(mg_str s) {
    int64_t len = mg_str_len(s);
    if (len <= 0) return mg_str_from_static("", 0);
    const char *sp = mg_str_ptr(&s);
    if (len <= MG_SSO_MAX) {
        mg_str out = {0};
        out.meta = MG_SSO_BIT | (uint64_t)len;
        for (int64_t i = 0; i < len; ++i) {
            uint8_t b = (uint8_t)sp[i];
            out.u.buf[i] = (char)(b >= 'A' && b <= 'Z' ? b + 32 : b);
        }
        return out;
    }
    mg_str_hdr *h = mg_str_hdr_alloc(len);
    for (int64_t i = 0; i < len; ++i) {
        uint8_t b = (uint8_t)sp[i];
        h->data[i] = (char)(b >= 'A' && b <= 'Z' ? b + 32 : b);
    }
    h->data[len] = '\0';
    return (mg_str){ (uint64_t)len, .u.h = { h->data, h } };
}

static inline mg_str mg_str_to_upper(mg_str s) {
    int64_t len = mg_str_len(s);
    if (len <= 0) return mg_str_from_static("", 0);
    const char *sp = mg_str_ptr(&s);
    if (len <= MG_SSO_MAX) {
        mg_str out = {0};
        out.meta = MG_SSO_BIT | (uint64_t)len;
        for (int64_t i = 0; i < len; ++i) {
            uint8_t b = (uint8_t)sp[i];
            out.u.buf[i] = (char)(b >= 'a' && b <= 'z' ? b - 32 : b);
        }
        return out;
    }
    mg_str_hdr *h = mg_str_hdr_alloc(len);
    for (int64_t i = 0; i < len; ++i) {
        uint8_t b = (uint8_t)sp[i];
        h->data[i] = (char)(b >= 'a' && b <= 'z' ? b - 32 : b);
    }
    h->data[len] = '\0';
    return (mg_str){ (uint64_t)len, .u.h = { h->data, h } };
}

static inline mg_str mg_str_repeat(mg_str s, int64_t n) {
    int64_t slen = mg_str_len(s);
    if (n <= 0 || slen <= 0) return mg_str_from_static("", 0);
    int64_t total;
    if (__builtin_expect(__builtin_mul_overflow(slen, n, &total), 0)) mg_panic("string length overflow");
    const char *sp = mg_str_ptr(&s);
    if (total <= MG_SSO_MAX) {
        mg_str out = {0};
        out.meta = MG_SSO_BIT | (uint64_t)total;
        for (int64_t i = 0; i < n; ++i) memcpy(out.u.buf + i * slen, sp, (size_t)slen);
        return out;
    }
    mg_str_hdr *h = mg_str_hdr_alloc(total);
    for (int64_t i = 0; i < n; ++i) memcpy(h->data + i * slen, sp, (size_t)slen);
    h->data[total] = '\0';
    return (mg_str){ (uint64_t)total, .u.h = { h->data, h } };
}

static inline mg_str mg_str_replace(mg_str s, mg_str from, mg_str to) {
    int64_t flen = mg_str_len(from);
    int64_t slen = mg_str_len(s);
    if (flen <= 0 || flen > slen) return mg_retain_str(s);
    const char *sp = mg_str_ptr(&s);
    const char *fp = mg_str_ptr(&from);
    const char *tp = mg_str_ptr(&to);
    int64_t tlen = mg_str_len(to);
    int64_t count = 0;
    for (int64_t i = 0; i <= slen - flen; ) {
        if (sp[i] == fp[0] && memcmp(sp + i, fp, (size_t)flen) == 0) {
            count++;
            i += flen;
        } else {
            i++;
        }
    }
    if (count == 0) return mg_retain_str(s);
    int64_t diff = tlen - flen;
    int64_t delta;
    if (__builtin_expect(__builtin_mul_overflow(count, diff, &delta), 0)) mg_panic("string length overflow");
    int64_t total;
    if (__builtin_expect(__builtin_add_overflow(slen, delta, &total) || total < 0, 0)) mg_panic("string length overflow");
    if (total == 0) return mg_str_from_static("", 0);
    char *dst;
    mg_str out = {0};
    mg_str_hdr *h = NULL;
    if (total <= MG_SSO_MAX) {
        out.meta = MG_SSO_BIT | (uint64_t)total;
        dst = out.u.buf;
    } else {
        h = mg_str_hdr_alloc(total);
        dst = h->data;
    }
    int64_t pos = 0, w = 0;
    while (pos <= slen - flen) {
        if (sp[pos] == fp[0] && memcmp(sp + pos, fp, (size_t)flen) == 0) {
            if (tlen > 0) memcpy(dst + w, tp, (size_t)tlen);
            w += tlen;
            pos += flen;
        } else {
            dst[w++] = sp[pos++];
        }
    }
    if (pos < slen) {
        memcpy(dst + w, sp + pos, (size_t)(slen - pos));
        w += slen - pos;
    }
    if (h) {
        h->data[total] = '\0';
        return (mg_str){ (uint64_t)total, .u.h = { h->data, h } };
    }
    return out;
}

static inline void mg_str_append_inplace(mg_str *dst, mg_str rhs) {
    int64_t rlen = mg_str_len(rhs);
    if (rlen <= 0) return;
    int64_t dlen = mg_str_len(*dst);
    if (__builtin_expect(rlen > INT64_MAX - dlen, 0)) mg_panic("string length overflow");
    int64_t total = dlen + rlen;
    if (dlen == 0) {
        mg_str copy = mg_retain_str(rhs);
        mg_release_str(*dst);
        *dst = copy;
        return;
    }
    if (total <= MG_SSO_MAX) {
        char tmp[MG_SSO_MAX];
        memcpy(tmp, mg_str_ptr(dst), (size_t)dlen);
        memcpy(tmp + dlen, mg_str_ptr(&rhs), (size_t)rlen);
        mg_release_str(*dst);
        dst->meta = MG_SSO_BIT | (uint64_t)total;
        memcpy(dst->u.buf, tmp, (size_t)total);
        return;
    }
    bool dst_sso = (dst->meta & MG_SSO_BIT) != 0;
    mg_str_hdr *h = dst_sso ? NULL : dst->u.h.owner;
    bool rhs_aliases = !(rhs.meta & MG_SSO_BIT) && h != NULL && rhs.u.h.owner == h;
    if (h && total <= h->cap && MG_RC_LOAD(h) == UINT64_C(1) && dst->u.h.ptr == h->data && !rhs_aliases) {
        memcpy(h->data + dlen, mg_str_ptr(&rhs), (size_t)rlen);
        h->data[total] = '\0';
        dst->meta = (uint64_t)total;
        return;
    }
    int64_t new_cap = 64;
    if (total > 32) {
        new_cap = total <= INT64_MAX / 2 ? total * 2 : INT64_MAX;
    }
    if (new_cap < total) new_cap = total;
    mg_str_hdr *nh = mg_str_hdr_alloc(new_cap);
    memcpy(nh->data, mg_str_ptr(dst), (size_t)dlen);
    memcpy(nh->data + dlen, mg_str_ptr(&rhs), (size_t)rlen);
    nh->data[total] = '\0';
    mg_release_str(*dst);
    dst->meta = (uint64_t)total;
    dst->u.h.ptr = nh->data;
    dst->u.h.owner = nh;
}

static inline mg_str mg_str_concat(mg_str a, mg_str b) {
    int64_t alen = mg_str_len(a);
    int64_t blen = mg_str_len(b);
    if (blen <= 0) return mg_retain_str(a);
    if (alen <= 0) return mg_retain_str(b);
    if (__builtin_expect(blen > INT64_MAX - alen, 0)) mg_panic("string length overflow");
    int64_t total = alen + blen;
    if (total <= MG_SSO_MAX) {
        mg_str out;
        out.meta = MG_SSO_BIT | (uint64_t)total;
        memcpy(out.u.buf, mg_str_ptr(&a), (size_t)alen);
        memcpy(out.u.buf + alen, mg_str_ptr(&b), (size_t)blen);
        return out;
    }
    int64_t cap = total < 64 ? 64 : total;
    mg_str_hdr *h = mg_str_hdr_alloc(cap);
    memcpy(h->data, mg_str_ptr(&a), (size_t)alen);
    memcpy(h->data + alen, mg_str_ptr(&b), (size_t)blen);
    h->data[total] = '\0';
    return (mg_str){ (uint64_t)total, .u.h = { h->data, h } };
}

static inline mg_str mg_str_concat_take_lhs(mg_str a, mg_str b) {
    mg_str_append_inplace(&a, b);
    return a;
}

static inline int64_t mg_parse_i64(mg_str s) {
    return mg_parse_i64_span(mg_str_ptr(&s), mg_str_len(s));
}

static __attribute__((noinline, cold)) bool mg_str_slice_eq_utf8(
    const char *sp,
    int64_t slen,
    int64_t start,
    int64_t end,
    mg_str rhs
) {
    int64_t a = start, b = end;
    while (a < b && mg_continuation(sp[a])) ++a;
    if (b < slen) while (b > a && mg_continuation(sp[b])) --b;
    int64_t prefix = (a - start) * 3;
    int64_t suffix = b == end ? 0 : 3;
    int64_t n = prefix + (b - a) + suffix;
    if (n != mg_str_len(rhs)) return false;
    const char *rp = mg_str_ptr(&rhs);
    for (int64_t i = 0; i < prefix; i += 3) {
        if (memcmp(rp + i, "\357\277\275", 3u) != 0) return false;
    }
    if (b > a && memcmp(rp + prefix, sp + a, (size_t)(b - a)) != 0) return false;
    if (suffix && memcmp(rp + n - 3, "\357\277\275", 3u) != 0) return false;
    return true;
}

static inline bool mg_str_slice_eq(mg_str s, int64_t start, int64_t end, mg_str rhs) {
    int64_t slen = mg_str_len(s);
    int64_t rlen = mg_str_len(rhs);
    if (start < 0) start = 0;
    if (end > slen) end = slen;
    if (start > end) start = end;
    const char *sp = mg_str_ptr(&s);
    int64_t n = end - start;
    if (n <= 0) return rlen == 0;
    if (start == 0 && n == slen) return mg_str_eq(s, rhs);
    if (__builtin_expect(mg_continuation(sp[start]) || (end < slen && mg_continuation(sp[end])), 0)) {
        return mg_str_slice_eq_utf8(sp, slen, start, end, rhs);
    }
    if (n != rlen) return false;
    const char *rp = mg_str_ptr(&rhs);
    if (n >= 8 && n <= 16) {
        uint64_t a0, b0, a1, b1;
        memcpy(&a0, sp + start, 8u);
        memcpy(&b0, rp, 8u);
        memcpy(&a1, sp + end - 8, 8u);
        memcpy(&b1, rp + rlen - 8, 8u);
        return ((a0 ^ b0) | (a1 ^ b1)) == 0;
    }
    return memcmp(sp + start, rp, (size_t)n) == 0;
}

static __attribute__((noinline, cold)) void mg_slice_bounds_utf8(
    const char *sp,
    int64_t slen,
    int64_t start,
    int64_t end,
    int64_t *out_a,
    int64_t *out_b,
    int64_t *out_len
) {
    int64_t a = start, b = end;
    while (a < b && mg_continuation(sp[a])) ++a;
    if (b < slen) while (b > a && mg_continuation(sp[b])) --b;
    *out_a = a;
    *out_b = b;
    *out_len = (a - start) * 3 + (b - a) + (b == end ? 0 : 3);
}

static inline const char *mg_str_slice_ptr(mg_str s, int64_t start, int64_t end, int64_t *out_len) {
    int64_t slen = mg_str_len(s);
    if (start < 0) start = 0;
    if (end > slen) end = slen;
    if (start >= end) {
        *out_len = 0;
        return "";
    }
    const char *sp = mg_str_ptr(&s);
    if (__builtin_expect(mg_continuation(sp[start]) || (end < slen && mg_continuation(sp[end])), 0)) {
        int64_t a = 0, b = 0, n = 0;
        mg_slice_bounds_utf8(sp, slen, start, end, &a, &b, &n);
        *out_len = n;
        return NULL;
    }
    *out_len = end - start;
    return sp + start;
}

static inline int64_t mg_str_slice_key_len(mg_str s, int64_t start, int64_t end) {
    int64_t slen = mg_str_len(s);
    if (start < 0) start = 0;
    if (end > slen) end = slen;
    if (start >= end) return 0;
    const char *sp = mg_str_ptr(&s);
    if (__builtin_expect(mg_continuation(sp[start]) || (end < slen && mg_continuation(sp[end])), 0)) {
        int64_t a = 0, b = 0, n = 0;
        mg_slice_bounds_utf8(sp, slen, start, end, &a, &b, &n);
        return n;
    }
    return end - start;
}

static inline mg_str mg_str_slice_map_key(mg_str s, int64_t start, int64_t end) {
    int64_t slen = mg_str_len(s);
    if (start < 0) start = 0;
    if (end > slen) end = slen;
    if (start >= end) return mg_str_from_static("", 0);
    const char *sp = mg_str_ptr(&s);
    if (__builtin_expect(mg_continuation(sp[start]) || (end < slen && mg_continuation(sp[end])), 0)) {
        return mg_str_slice(s, start, end);
    }
    int64_t n = end - start;
    if (n <= MG_SSO_MAX) return mg_str_make_sso(sp + start, n);
    return mg_str_from_bytes(sp + start, n);
}

static inline int64_t mg_str_slice_eq_span(mg_str s, int64_t start, int64_t end, mg_str rhs) {
    int64_t n = 0;
    const char *p = mg_str_slice_ptr(s, start, end, &n);
    if (__builtin_expect(p == NULL, 0)) return (int64_t)mg_str_slice_eq(s, start, end, rhs);
    int64_t rlen = mg_str_len(rhs);
    if (n != rlen) return 0;
    if (n == 0) return 1;
    const char *rp = mg_str_ptr(&rhs);
    if (n >= 8 && n <= 16) {
        uint64_t a0, b0, a1, b1;
        memcpy(&a0, p, 8u);
        memcpy(&b0, rp, 8u);
        memcpy(&a1, p + n - 8, 8u);
        memcpy(&b1, rp + rlen - 8, 8u);
        return (int64_t)(((a0 ^ b0) | (a1 ^ b1)) == 0);
    }
    return (int64_t)(memcmp(p, rp, (size_t)n) == 0);
}

static inline int64_t mg_str_slice_parse_i64_span(
    mg_str s,
    int64_t start,
    int64_t end,
    const char *file,
    int64_t line
) {
    int64_t n = 0;
    const char *p = mg_str_slice_ptr(s, start, end, &n);
    if (__builtin_expect(p == NULL, 0)) return mg_str_slice_parse_i64_slow(s, start, end, file, line);
    return mg_parse_i64_span(p, n);
}

static inline bool mg_parse_f64_raw(mg_str s, double *out) {
    int64_t len = mg_str_len(s);
    if (len <= 0) return false;
    const char *sp = mg_str_ptr(&s);
    int64_t i = 0;
    if (sp[i] == '+' || sp[i] == '-') i++;
    int64_t sig_digits = 0;
    while (i < len && sp[i] >= '0' && sp[i] <= '9') { sig_digits++; i++; }
    if (i < len && sp[i] == '.') {
        i++;
        while (i < len && sp[i] >= '0' && sp[i] <= '9') { sig_digits++; i++; }
    }
    if (sig_digits == 0) return false;
    if (i < len && (sp[i] == 'e' || sp[i] == 'E')) {
        i++;
        if (i < len && (sp[i] == '+' || sp[i] == '-')) i++;
        int64_t exp_digits = 0;
        while (i < len && sp[i] >= '0' && sp[i] <= '9') { exp_digits++; i++; }
        if (exp_digits == 0) return false;
    }
    if (i != len) return false;
    char stack_buf[128];
    char *tmp = (size_t)len < sizeof(stack_buf) ? stack_buf : (char *)malloc((size_t)len + 1u);
    if (__builtin_expect(!tmp, 0)) mg_panic("out of memory");
    memcpy(tmp, sp, (size_t)len);
    tmp[len] = '\0';
    char *endp = NULL;
    double v = strtod(tmp, &endp);
    bool ok = endp == tmp + len && isfinite(v);
    if (tmp != stack_buf) free(tmp);
    if (!ok) return false;
    *out = v;
    return true;
}

static inline mg_str mg_u64_to_str(uint64_t u) {
    static const char pairs[] =
        "00010203040506070809101112131415161718192021222324"
        "25262728293031323334353637383940414243444546474849"
        "50515253545556575859606162636465666768697071727374"
        "75767778798081828384858687888990919293949596979899";
    char tmp[24];
    char *end = tmp + sizeof(tmp);
    char *p = end;
    while (u >= 100) {
        p -= 2;
        memcpy(p, pairs + 2 * (u % 100), 2);
        u /= 100;
    }
    if (u < 10) {
        *--p = (char)('0' + u);
    } else {
        p -= 2;
        memcpy(p, pairs + 2 * u, 2);
    }
    return mg_str_make_sso(p, end - p);
}

static inline mg_str mg_i64_to_str(int64_t n) {
    if (n >= 0) return mg_u64_to_str((uint64_t)n);
    static const char pairs[] =
        "00010203040506070809101112131415161718192021222324"
        "25262728293031323334353637383940414243444546474849"
        "50515253545556575859606162636465666768697071727374"
        "75767778798081828384858687888990919293949596979899";
    uint64_t u = UINT64_C(0) - (uint64_t)n;
    char tmp[24];
    char *end = tmp + sizeof(tmp);
    char *p = end;
    while (u >= 100) {
        p -= 2;
        memcpy(p, pairs + 2 * (u % 100), 2);
        u /= 100;
    }
    if (u < 10) {
        *--p = (char)('0' + u);
    } else {
        p -= 2;
        memcpy(p, pairs + 2 * u, 2);
    }
    *--p = '-';
    return mg_str_make_sso(p, end - p);
}

static inline mg_str mg_float_to_str(double x, bool single) {
    if (__builtin_isnan(x)) return mg_str_from_static("NaN", 3);
    if (__builtin_isinf(x)) return x < 0 ? mg_str_from_static("-inf", 4) : mg_str_from_static("inf", 3);
    bool neg = __builtin_signbit(x);
    x = __builtin_fabs(x);
    char exact[1100], repr[32];
    int size = snprintf(exact, sizeof(exact), "%.*e", single ? 149 : 1074, x);
    if (__builtin_expect(size < 0 || (size_t)size >= sizeof(exact), 0)) mg_panic("float formatting failed");
    int point = atoi(strchr(exact, 'e') + 1) + 1;
    uint64_t prefix = 0;
    int digits = 0;
    for (int n = 1; n <= (single ? 9 : 17) && !digits; ++n) {
        prefix = prefix * 10 + (uint64_t)(exact[n == 1 ? 0 : n] - '0');
        bool round_up = exact[n + 1] >= '5';
        for (int attempt = 0; attempt < 2; ++attempt) {
            uint64_t v = prefix + (round_up != attempt);
            size = snprintf(repr, sizeof(repr), "%llue%d", (unsigned long long)v, point - n);
            if (__builtin_expect(size < 0 || (size_t)size >= sizeof(repr), 0)) mg_panic("float formatting failed");
            if ((single ? strtof(repr, NULL) : strtod(repr, NULL)) == x) {
                digits = (int)(strchr(repr, 'e') - repr);
                point += digits - n;
                while (digits > 1 && repr[digits - 1] == '0') --digits;
                break;
            }
        }
    }
    if (__builtin_expect(!digits, 0)) mg_panic("float formatting failed");
    int width = point > digits ? point : digits;
    int len = neg + width + (point < digits) + (point <= 0 ? 1 - point : 0);
    mg_str out;
    char *buf;
    if (len <= MG_SSO_MAX) {
        out.meta = MG_SSO_BIT | (uint64_t)len;
        buf = out.u.buf;
    } else {
        mg_str_hdr *h = mg_str_hdr_alloc((int64_t)len);
        out.meta = (uint64_t)len;
        out.u.h.ptr = h->data;
        out.u.h.owner = h;
        buf = h->data;
    }
    int k = 0;
    if (neg) buf[k++] = '-';
    if (point <= 0) {
        buf[k++] = '0';
        buf[k++] = '.';
        for (int i = point; i < 0; ++i) buf[k++] = '0';
    }
    for (int i = 0; i < width; ++i) {
        if (i && i == point) buf[k++] = '.';
        buf[k++] = i < digits ? repr[i] : '0';
    }
    if (len > MG_SSO_MAX) buf[len] = '\0';
    return out;
}

static inline mg_str mg_fmt_f64(double x, int64_t prec) {
    if (__builtin_isnan(x)) return mg_str_from_static("NaN", 3);
    if (prec < 0) prec = 0;
    if (prec > 20) prec = 20;
    int len = snprintf(NULL, 0, "%.*f", (int)prec, x);
    if (__builtin_expect(len < 0, 0)) mg_panic("float formatting failed");
    if (len <= MG_SSO_MAX) {
        char tmp[MG_SSO_MAX + 1];
        if (__builtin_expect(snprintf(tmp, sizeof(tmp), "%.*f", (int)prec, x) != len, 0)) mg_panic("float formatting failed");
        return mg_str_make_sso(tmp, (int64_t)len);
    }
    mg_str_hdr *h = mg_str_hdr_alloc((int64_t)len);
    if (__builtin_expect(snprintf(h->data, (size_t)len + 1u, "%.*f", (int)prec, x) != len, 0)) mg_panic("float formatting failed");
    return (mg_str){ (uint64_t)len, .u.h = { h->data, h } };
}

static inline void mg_print_str(mg_str s) {
    int64_t len = mg_str_len(s);
    if (len > 0) fwrite(mg_str_ptr(&s), 1u, (size_t)len, stdout);
}

static inline bool mg_strbuf_eq(const mg_strbuf *a, const mg_strbuf *b) {
    return a == b;
}

static inline mg_strbuf *mg_strbuf_new(int64_t cap) {
    mg_strbuf *sb = (mg_strbuf *)malloc(sizeof(mg_strbuf));
    if (__builtin_expect(!sb, 0)) mg_panic("out of memory");
    int64_t c = cap > 64 ? cap : 64;
    sb->rc = 1;
    sb->hdr = mg_str_hdr_alloc(c);
    sb->len = 0;
    return sb;
}

static inline void mg_strbuf_reserve(mg_strbuf *sb, int64_t extra) {
    if (extra <= 0) return;
    if (__builtin_expect(extra > INT64_MAX - sb->len, 0)) mg_panic("string buffer overflow");
    int64_t need = sb->len + extra;
    if (sb->hdr && need <= sb->hdr->cap && MG_RC_LOAD(sb->hdr) == UINT64_C(1)) return;
    int64_t old_cap = sb->hdr ? sb->hdr->cap : 0;
    int64_t cap = old_cap <= INT64_MAX / 2 ? old_cap * 2 : INT64_MAX;
    if (cap < 64) cap = 64;
    if (cap < need) cap = need;
    if (!sb->hdr) {
        sb->hdr = mg_str_hdr_alloc(cap);
    } else {
        mg_str_hdr *nh = mg_str_hdr_alloc(cap);
        if (sb->len > 0) memcpy(nh->data, sb->hdr->data, (size_t)sb->len);
        if (MG_RC_DEC_IS_ZERO(sb->hdr)) free(sb->hdr);
        sb->hdr = nh;
    }
}

static inline void mg_strbuf_push(mg_strbuf *sb, mg_str s) {
    int64_t slen = mg_str_len(s);
    if (slen <= 0) return;
    mg_strbuf_reserve(sb, slen);
    memcpy(sb->hdr->data + sb->len, mg_str_ptr(&s), (size_t)slen);
    sb->len += slen;
}

static inline void mg_strbuf_push_strbuf(mg_strbuf *out, mg_strbuf *v) {
    if (!v || v->len <= 0 || !v->hdr) return;
    mg_strbuf_reserve(out, v->len);
    memcpy(out->hdr->data + out->len, v->hdr->data, (size_t)v->len);
    out->len += v->len;
}

static inline void mg_strbuf_push_byte(mg_strbuf *sb, uint8_t b) {
    mg_strbuf_reserve(sb, b < 128 ? 1 : 2);
    if (b >= 128) {
        sb->hdr->data[sb->len++] = (char)(0xc0 | (b >> 6));
        b = 0x80 | (b & 63);
    }
    sb->hdr->data[sb->len++] = (char)b;
}

static inline void mg_strbuf_decimal(mg_strbuf *sb, uint64_t u, bool negative) {
    static const char pairs[] =
        "00010203040506070809101112131415161718192021222324"
        "25262728293031323334353637383940414243444546474849"
        "50515253545556575859606162636465666768697071727374"
        "75767778798081828384858687888990919293949596979899";
    if (u < 10000) {
        mg_strbuf_reserve(sb, 5);
        char *p = sb->hdr->data + sb->len;
        if (negative) *p++ = '-';
        uint64_t first = u >= 100 ? u / 100 : u;
        if (first < 10) {
            *p++ = (char)('0' + first);
        } else {
            memcpy(p, pairs + 2 * first, 2);
            p += 2;
        }
        if (u >= 100) {
            memcpy(p, pairs + 2 * (u % 100), 2);
            p += 2;
        }
        sb->len = p - sb->hdr->data;
        return;
    }
    char digits[21];
    char *end = digits + sizeof(digits);
    char *p = end;
    while (u >= 100) {
        p -= 2;
        memcpy(p, pairs + 2 * (u % 100), 2);
        u /= 100;
    }
    if (u < 10) {
        *--p = (char)('0' + u);
    } else {
        p -= 2;
        memcpy(p, pairs + 2 * u, 2);
    }
    if (negative) *--p = '-';
    int64_t n = end - p;
    mg_strbuf_reserve(sb, n);
    memcpy(sb->hdr->data + sb->len, p, (size_t)n);
    sb->len += n;
}

static inline void mg_strbuf_push_i64(mg_strbuf *sb, int64_t n) {
    mg_strbuf_decimal(sb, n < 0 ? UINT64_C(0) - (uint64_t)n : (uint64_t)n, n < 0);
}

static inline void mg_strbuf_push_u64(mg_strbuf *sb, uint64_t u) {
    mg_strbuf_decimal(sb, u, false);
}

static inline mg_str mg_strbuf_to_str(mg_strbuf *sb) {
    if (!sb || sb->len <= 0 || !sb->hdr) return mg_str_from_static("", 0);
    if (sb->len <= MG_SSO_MAX) return mg_str_make_sso(sb->hdr->data, sb->len);
    MG_RC_INC(sb->hdr);
    return (mg_str){ (uint64_t)sb->len, .u.h = { sb->hdr->data, sb->hdr } };
}

static inline mg_str mg_strbuf_take_str(mg_strbuf *sb) {
    if (!sb || sb->len <= 0 || !sb->hdr) {
        if (sb) mg_strbuf_drop_inline(sb);
        return mg_str_from_static("", 0);
    }
    if (sb->len <= MG_SSO_MAX) {
        mg_str out = mg_str_make_sso(sb->hdr->data, sb->len);
        mg_strbuf_drop_inline(sb);
        return out;
    }
    mg_str_hdr *h = sb->hdr;
    int64_t n = sb->len;
    sb->hdr = NULL;
    sb->len = 0;
    h->data[n] = '\0';
    return (mg_str){ (uint64_t)n, .u.h = { h->data, h } };
}

static inline void mg_stdout_lock(void) {
#if defined(_WIN32)
    _lock_file(stdout);
#else
    flockfile(stdout);
#endif
}

static inline void mg_stdout_unlock(void) {
#if defined(_WIN32)
    _unlock_file(stdout);
#else
    funlockfile(stdout);
#endif
}

static inline void mg_flush_stdout_checked(void) {
    mg_stdout_lock();
    bool bad = (fflush(stdout) != 0) || (ferror(stdout) != 0);
    mg_stdout_unlock();
    if (__builtin_expect(bad, 0)) mg_panic("stdout write failed");
}

static inline void mg_println_strbuf(mg_strbuf *sb) {
    if (!sb) return;
    mg_strbuf_push_byte(sb, '\n');
    const char *p = (sb->hdr && sb->len > 0) ? sb->hdr->data : "\n";
    size_t rem = (sb->hdr && sb->len > 0) ? (size_t)sb->len : 1u;
    size_t off = 0u;
    bool bad = false;
    mg_stdout_lock();
    while (off < rem) {
        errno = 0;
        size_t n = fwrite(p + off, 1u, rem - off, stdout);
        off += n;
        if (off < rem) {
            if (ferror(stdout) && errno == EINTR) {
                clearerr(stdout);
                continue;
            }
            bad = true;
            break;
        }
    }
    if (!bad && (fflush(stdout) != 0 || ferror(stdout) != 0)) bad = true;
    mg_stdout_unlock();
    if (__builtin_expect(bad, 0)) mg_panic("stdout write failed");
}
"#);
}

pub(super) fn emit_rc_helpers(
    c: &mut String,
    native_structs: &[&MirStruct],
    native_enums: &[&MirEnum],
    compound_types: &[CType],
    ctx: &CEmitCtx,
) {
    let mut managed: Vec<CType> = Vec::new();
    for sd in native_structs {
        let ty = CType::Struct(sd.name.clone());
        if ctx.needs_rc(&ty) {
            managed.push(ty);
        }
    }
    for ed in native_enums {
        let ty = CType::Enum(ed.name.clone());
        if ctx.needs_rc(&ty) {
            managed.push(ty);
        }
    }
    for ty in compound_types {
        if ctx.needs_rc(ty) {
            managed.push(ty.clone());
        }
    }
    for ty in &managed {
        let m = ty.mangle();
        let decl = ty.c_decl();
        let _ = writeln!(c, "static inline {decl} mg_retain_{m}({decl} v);");
        let _ = writeln!(c, "static inline void mg_release_{m}({decl} v);");
        let _ = writeln!(c, "static inline void mg_drop_{m}({decl} *p);");
    }
    for ty in &managed {
        let m = ty.mangle();
        let decl = ty.c_decl();
        match ty {
            CType::Struct(sname) => {
                let sd = ctx.structs[sname.as_str()];
                let _ = writeln!(c, "static inline {decl} mg_retain_{m}({decl} v) {{");
                for (fname, ft) in &sd.fields {
                    let fcty = CType::from_mir(ft);
                    if ctx.needs_rc(&fcty) {
                        let _ = writeln!(c, "    (void)mg_retain_{}(v.mg_f_{fname});", fcty.mangle());
                    }
                }
                let _ = writeln!(c, "    return v;\n}}");
                let _ = writeln!(c, "static inline void mg_release_{m}({decl} v) {{");
                for (fname, ft) in &sd.fields {
                    let fcty = CType::from_mir(ft);
                    if ctx.needs_rc(&fcty) {
                        let _ = writeln!(c, "    mg_release_{}(v.mg_f_{fname});", fcty.mangle());
                    }
                }
                let _ = writeln!(c, "}}");
            }
            CType::Enum(ename) => {
                let ed = ctx.enums[ename.as_str()];
                let _ = writeln!(c, "static inline {decl} mg_retain_{m}({decl} v) {{");
                c.push_str("    switch (v.tag) {\n");
                for (vi, (_, fields)) in ed.variants.iter().enumerate() {
                    let rc_fields: Vec<_> = fields
                        .iter()
                        .enumerate()
                        .filter_map(|(fi, ft)| {
                            let fcty = CType::from_mir(ft);
                            ctx.needs_rc(&fcty).then_some((fi, fcty))
                        })
                        .collect();
                    if rc_fields.is_empty() {
                        continue;
                    }
                    let _ = writeln!(c, "        case UINT32_C({vi}):");
                    for (fi, fcty) in rc_fields {
                        let _ = writeln!(c, "            (void)mg_retain_{}(v.u.v{vi}.f{fi});", fcty.mangle());
                    }
                    c.push_str("            break;\n");
                }
                c.push_str("        default: break;\n    }\n    return v;\n}\n");
                let _ = writeln!(c, "static inline void mg_release_{m}({decl} v) {{");
                c.push_str("    switch (v.tag) {\n");
                for (vi, (_, fields)) in ed.variants.iter().enumerate() {
                    let rc_fields: Vec<_> = fields
                        .iter()
                        .enumerate()
                        .filter_map(|(fi, ft)| {
                            let fcty = CType::from_mir(ft);
                            ctx.needs_rc(&fcty).then_some((fi, fcty))
                        })
                        .collect();
                    if rc_fields.is_empty() {
                        continue;
                    }
                    let _ = writeln!(c, "        case UINT32_C({vi}):");
                    for (fi, fcty) in rc_fields {
                        let _ = writeln!(c, "            mg_release_{}(v.u.v{vi}.f{fi});", fcty.mangle());
                    }
                    c.push_str("            break;\n");
                }
                c.push_str("        default: break;\n    }\n}\n");
            }
            CType::Option(inner) => {
                let im = inner.mangle();
                let _ = writeln!(
                    c,
                    "static inline {decl} mg_retain_{m}({decl} v) {{ if (v.is_some) (void)mg_retain_{im}(v.val); return v; }}"
                );
                let _ = writeln!(
                    c,
                    "static inline void mg_release_{m}({decl} v) {{ if (v.is_some) mg_release_{im}(v.val); }}"
                );
            }
            CType::Result(ok, err) => {
                let ok_rc = ctx.needs_rc(ok);
                let err_rc = ctx.needs_rc(err);
                let _ = writeln!(c, "static inline {decl} mg_retain_{m}({decl} v) {{");
                if ok_rc {
                    let _ = writeln!(c, "    if (v.is_ok) (void)mg_retain_{}(v.val);", ok.mangle());
                }
                if err_rc {
                    let _ = writeln!(c, "    if (!v.is_ok) (void)mg_retain_{}(v.err);", err.mangle());
                }
                let _ = writeln!(c, "    return v;\n}}");
                let _ = writeln!(c, "static inline void mg_release_{m}({decl} v) {{");
                if ok_rc {
                    let _ = writeln!(c, "    if (v.is_ok) mg_release_{}(v.val);", ok.mangle());
                }
                if err_rc {
                    let _ = writeln!(c, "    if (!v.is_ok) mg_release_{}(v.err);", err.mangle());
                }
                let _ = writeln!(c, "}}");
            }
            CType::Slice(inner) if ctx.growing.contains(inner) => {
                let im = inner.mangle();
                let _ = writeln!(c, "static __attribute__((noinline, cold)) void mg_free_{m}(mg_list_{im} *s) {{");
                if ctx.needs_rc(inner) {
                    let _ = writeln!(c, "    for (int64_t i = 0; i < s->len; ++i) mg_release_{im}(s->data[i]);");
                }
                let _ = writeln!(c, "    free(s->data);");
                let _ = writeln!(c, "    free(s);");
                let _ = writeln!(c, "}}");
                if ctx.single_threaded_release {
                    let _ = writeln!(
                        c,
                        "static inline {decl} mg_retain_{m}({decl} v) {{ if (v.shared && v.shared->rc) ++v.shared->rc; return v; }}"
                    );
                    let _ = writeln!(
                        c,
                        "static inline void mg_release_{m}({decl} v) {{ if (v.shared && v.shared->rc) {{ if (__builtin_expect(v.shared->rc == 1, 0)) mg_free_{m}(v.shared); else --v.shared->rc; }} }}"
                    );
                } else {
                    let _ = writeln!(
                        c,
                        "static inline {decl} mg_retain_{m}({decl} v) {{ if (v.shared && MG_RC_LOAD(v.shared) != 0) MG_RC_INC(v.shared); return v; }}"
                    );
                    let _ = writeln!(
                        c,
                        "static inline void mg_release_{m}({decl} v) {{ if (v.shared && MG_RC_LOAD(v.shared) != 0 && __builtin_expect(MG_RC_DEC_IS_ZERO(v.shared), 0)) mg_free_{m}(v.shared); }}"
                    );
                }
            }
            CType::Slice(inner) => {
                let im = inner.mangle();
                let _ = writeln!(c, "static void mg_free_{m}(mg_slhdr_{im} *h) {{");
                if ctx.needs_rc(inner) {
                    let _ = writeln!(c, "    const int64_t len = h->len; for (int64_t i = 0; i < len; ++i) mg_release_{im}(h->data[i]);");
                }
                if **inner == CType::U8 {
                    c.push_str("    if (h->data != (uint8_t *)(h + 1)) free(h->data);\n");
                }
                let _ = writeln!(c, "    mg_slhdr_{im}_free(h);");
                let _ = writeln!(c, "}}");
                let _ = writeln!(
                    c,
                    "static inline {decl} mg_retain_{m}({decl} v) {{ if (v.owner) MG_RC_INC(v.owner); return v; }}"
                );
                if ctx.single_threaded_release {
                    let _ = writeln!(
                        c,
                        "static inline void mg_release_{m}({decl} v) {{ if (v.owner) {{ if (v.owner->rc == 1) mg_free_{m}(v.owner); else --v.owner->rc; }} }}"
                    );
                } else {
                    let _ = writeln!(
                        c,
                        "static inline void mg_release_{m}({decl} v) {{ if (v.owner && __builtin_expect(MG_RC_DEC_IS_ZERO(v.owner), 0)) mg_free_{m}(v.owner); }}"
                    );
                }
            }
            CType::Map(k, v) => {
                let km = k.mangle();
                let vm = v.mangle();
                let k_rc = ctx.needs_rc(k);
                let v_rc = ctx.needs_rc(v);
                let _ = writeln!(c, "static __attribute__((noinline, cold)) void mg_free_{m}({decl} v) {{");
                if k_rc || v_rc {
                    let _ = writeln!(c, "    for (uint32_t i = 0; i < v->cap; ++i) {{");
                    let _ = writeln!(c, "        if (v->ctrl[i] < 0x80u) {{");
                    if k_rc {
                        let _ = writeln!(c, "            mg_release_{km}(v->keys[i]);");
                    }
                    if v_rc {
                        let _ = writeln!(c, "            mg_release_{vm}(v->vals[i]);");
                    }
                    let _ = writeln!(c, "        }}");
                    let _ = writeln!(c, "    }}");
                }
                let _ = writeln!(c, "    free(v->keys); free(v->vals); free(v->ctrl); free(v);");
                let _ = writeln!(c, "}}");
                let _ = writeln!(
                    c,
                    "static inline {decl} mg_retain_{m}({decl} v) {{ if (v) MG_RC_INC(v); return v; }}"
                );
                let _ = writeln!(
                    c,
                    "static inline void mg_release_{m}({decl} v) {{ if (v && __builtin_expect(MG_RC_DEC_IS_ZERO(v), 0)) mg_free_{m}(v); }}"
                );
            }
            CType::Set(k) => {
                let km = k.mangle();
                let k_rc = ctx.needs_rc(k);
                let _ = writeln!(c, "static __attribute__((noinline, cold)) void mg_free_{m}({decl} v) {{");
                if k_rc {
                    let _ = writeln!(c, "    for (uint32_t i = 0; i < v->cap; ++i) {{");
                    let _ = writeln!(c, "        if (v->ctrl[i] < 0x80u) mg_release_{km}(v->keys[i]);");
                    let _ = writeln!(c, "    }}");
                }
                let _ = writeln!(c, "    free(v->keys); free(v->hashes); free(v->ctrl); free(v);");
                let _ = writeln!(c, "}}");
                let _ = writeln!(
                    c,
                    "static inline {decl} mg_retain_{m}({decl} v) {{ if (v) MG_RC_INC(v); return v; }}"
                );
                let _ = writeln!(
                    c,
                    "static inline void mg_release_{m}({decl} v) {{ if (v && __builtin_expect(MG_RC_DEC_IS_ZERO(v), 0)) mg_free_{m}(v); }}"
                );
            }
            CType::Pool(inner) => {
                let im = inner.mangle();
                let _ = writeln!(c, "static __attribute__((noinline, cold)) void mg_free_{m}({decl} v) {{");
                if ctx.needs_rc(inner) {
                    let _ = writeln!(c, "    for (uint32_t i = 0; i < v->bump; ++i) {{");
                    let _ = writeln!(c, "        if (v->occupied[i]) mg_release_{im}(v->slots[i]);");
                    let _ = writeln!(c, "    }}");
                }
                let _ = writeln!(c, "    free(v->slots); free(v->gens); free(v->occupied); free(v->free_list); free(v);");
                let _ = writeln!(c, "}}");
                let _ = writeln!(
                    c,
                    "static inline {decl} mg_retain_{m}({decl} v) {{ if (v) MG_RC_INC(v); return v; }}"
                );
                let _ = writeln!(
                    c,
                    "static inline void mg_release_{m}({decl} v) {{ if (v && __builtin_expect(MG_RC_DEC_IS_ZERO(v), 0)) mg_free_{m}(v); }}"
                );
            }
            CType::Table(inner) => {
                let im = inner.mangle();
                let _ = writeln!(c, "static __attribute__((noinline, cold)) void mg_free_{m}({decl} v) {{");
                if ctx.needs_rc(inner) {
                    let _ = writeln!(c, "    for (int64_t i = 0; i < v->len; ++i) mg_release_{im}(v->data[i]);");
                }
                let _ = writeln!(c, "    free(v->data); free(v);");
                let _ = writeln!(c, "}}");
                let _ = writeln!(
                    c,
                    "static inline {decl} mg_retain_{m}({decl} v) {{ if (v) MG_RC_INC(v); return v; }}"
                );
                let _ = writeln!(
                    c,
                    "static inline void mg_release_{m}({decl} v) {{ if (v && __builtin_expect(MG_RC_DEC_IS_ZERO(v), 0)) mg_free_{m}(v); }}"
                );
            }
            CType::Chan(inner) => {
                let im = inner.mangle();
                let _ = writeln!(c, "static __attribute__((noinline, cold)) void mg_free_{m}({decl} v) {{");
                if ctx.needs_rc(inner) {
                    let _ = writeln!(c, "    for (size_t i = 0; i < v->count; ++i) mg_release_{im}(v->buf[(v->head + i) % v->cap]);");
                    let _ = writeln!(c, "    if (v->has_sync) mg_release_{im}(v->sync_val);");
                }
                let _ = writeln!(c, "    free(v->buf);");
                let _ = writeln!(c, "    pthread_cond_destroy(&v->not_empty);");
                let _ = writeln!(c, "    pthread_cond_destroy(&v->not_full);");
                let _ = writeln!(c, "    pthread_cond_destroy(&v->sync_done);");
                let _ = writeln!(c, "    pthread_mutex_destroy(&v->mu);");
                let _ = writeln!(c, "    free(v);");
                let _ = writeln!(c, "}}");
                let _ = writeln!(
                    c,
                    "static inline {decl} mg_retain_{m}({decl} v) {{ if (v) MG_RC_INC(v); return v; }}"
                );
                let _ = writeln!(
                    c,
                    "static inline void mg_release_{m}({decl} v) {{ if (v && __builtin_expect(MG_RC_DEC_IS_ZERO(v), 0)) mg_free_{m}(v); }}"
                );
            }
            CType::Mutex(inner) => {
                let im = inner.mangle();
                let _ = writeln!(c, "static __attribute__((noinline, cold)) void mg_free_{m}({decl} v) {{");
                if ctx.needs_rc(inner) {
                    let _ = writeln!(c, "    mg_release_{im}(v->val);");
                }
                let _ = writeln!(c, "    pthread_mutex_destroy(&v->lock);");
                let _ = writeln!(c, "    free(v);");
                let _ = writeln!(c, "}}");
                let _ = writeln!(
                    c,
                    "static inline {decl} mg_retain_{m}({decl} v) {{ if (v) MG_RC_INC(v); return v; }}"
                );
                let _ = writeln!(
                    c,
                    "static inline void mg_release_{m}({decl} v) {{ if (v && __builtin_expect(MG_RC_DEC_IS_ZERO(v), 0)) mg_free_{m}(v); }}"
                );
            }
            _ => {}
        }
        let _ = writeln!(c, "static inline void mg_drop_{m}({decl} *p) {{ mg_release_{m}(*p); }}");
    }
}
