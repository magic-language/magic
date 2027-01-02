use std::collections::{BTreeSet, HashMap, HashSet};
#[cfg(not(target_arch = "wasm32"))]
use std::fs;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;

use crate::ast::{BinOp, Type, UnOp};
use crate::mir::*;
use crate::check::Command;
use crate::mir_opt::before_increment;

mod runtime;
mod display;
mod json_codec;
mod collections;
mod kernels;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod examples;

use runtime::{Helper, Runtime};

#[cfg(not(target_arch = "wasm32"))]
pub struct WasmBuildInfo {
    pub bytes: usize,
    pub exported_fns: Vec<String>,
    pub skipped_non_abi: Vec<String>,
    pub total_fns: usize,
    pub initial_pages: u32,
    pub hoisted_loops: usize,
    pub emit_ms: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ValType {
    I32,
    I64,
    F32,
    F64,
}

impl ValType {
    fn byte(self) -> u8 {
        match self {
            ValType::I32 => 0x7f,
            ValType::I64 => 0x7e,
            ValType::F32 => 0x7d,
            ValType::F64 => 0x7c,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct FuncSig {
    params: Vec<ValType>,
    results: Vec<ValType>,
}

const G_SP: u32 = 0;
const G_ARENA: u32 = 1;
const G_POOL: u32 = 2;
const G_OOM: u32 = 3;
const G_FUEL: u32 = 4;
const STACK_BOTTOM: u32 = 16;
const STACK_TOP: u32 = 8208;

fn write_u32(buf: &mut Vec<u8>, mut v: u32) {
    loop {
        let mut b = (v & 0x7f) as u8;
        v >>= 7;
        if v != 0 {
            b |= 0x80;
        }
        buf.push(b);
        if v == 0 {
            break;
        }
    }
}

fn write_i32(buf: &mut Vec<u8>, mut v: i32) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        let done = (v == 0 && (b & 0x40) == 0) || (v == -1 && (b & 0x40) != 0);
        if done {
            buf.push(b);
            break;
        } else {
            buf.push(b | 0x80);
        }
    }
}

fn write_i64(buf: &mut Vec<u8>, mut v: i64) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        let done = (v == 0 && (b & 0x40) == 0) || (v == -1 && (b & 0x40) != 0);
        if done {
            buf.push(b);
            break;
        } else {
            buf.push(b | 0x80);
        }
    }
}

fn write_str(buf: &mut Vec<u8>, s: &str) {
    write_u32(buf, s.len() as u32);
    buf.extend_from_slice(s.as_bytes());
}

fn write_section(out: &mut Vec<u8>, id: u8, payload: &[u8]) {
    out.push(id);
    write_u32(out, payload.len() as u32);
    out.extend_from_slice(payload);
}

fn align_up(v: u32, align: u32) -> u32 {
    let a = align.max(1);
    (v + (a - 1)) & !(a - 1)
}

fn is_payload_enum(name: &str, enums: &HashMap<&str, &MirEnum>) -> bool {
    enums.get(name).is_some_and(|e| e.has_payload())
}

fn is_mem_type(ty: &Type, enums: &HashMap<&str, &MirEnum>) -> bool {
    match ty {
        Type::Struct(_) | Type::Option(_) | Type::Result(..) | Type::Simd(_) => true,
        Type::Enum(name) => is_payload_enum(name, enums),
        _ => false,
    }
}

fn is_unsigned_int(ty: &Type) -> bool {
    matches!(ty, Type::U8 | Type::U16 | Type::U32 | Type::U64 | Type::Idx(_))
}

fn scalar_val_type(ty: &Type) -> ValType {
    match ty {
        Type::I8 | Type::I16 | Type::I32 | Type::U8 | Type::U16 | Type::U32 | Type::Bool | Type::Void
        | Type::Struct(_) | Type::Option(_) | Type::Result(..) | Type::Enum(_) | Type::Pool(_) | Type::Idx(_)
        | Type::ArenaRef(_) | Type::Simd(_) | Type::Mask(_) => ValType::I32,
        Type::F32 => ValType::F32,
        Type::F64 => ValType::F64,
        _ => ValType::I64,
    }
}

fn enum_layout(
    name: &str,
    structs: &HashMap<&str, &MirStruct>,
    enums: &HashMap<&str, &MirEnum>,
) -> (u32, u32, u32) {
    let Some(ed) = enums.get(name) else {
        return (4, 4, 4);
    };
    if !ed.has_payload() {
        return (4, 4, 4);
    }
    let mut max_payload_align = 1u32;
    for (_, fields) in &ed.variants {
        for ft in fields {
            let (_, al) = type_layout(ft, structs, enums);
            max_payload_align = max_payload_align.max(al);
        }
    }
    let enum_align = max_payload_align.max(4);
    let payload_start = align_up(4, max_payload_align);
    let mut max_end = 4u32;
    for (_, fields) in &ed.variants {
        if fields.is_empty() {
            continue;
        }
        let mut off = payload_start;
        for ft in fields {
            let (sz, al) = type_layout(ft, structs, enums);
            off = align_up(off, al) + sz;
        }
        max_end = max_end.max(off);
    }
    (align_up(max_end, enum_align), enum_align, payload_start)
}

fn enum_field_offset(
    name: &str,
    variant_idx: usize,
    field_idx: usize,
    structs: &HashMap<&str, &MirStruct>,
    enums: &HashMap<&str, &MirEnum>,
) -> u32 {
    let (_, _, payload_start) = enum_layout(name, structs, enums);
    let mut off = payload_start;
    for (i, ft) in enums[name].variants[variant_idx].1.iter().enumerate() {
        let (sz, al) = type_layout(ft, structs, enums);
        off = align_up(off, al);
        if i == field_idx {
            return off;
        }
        off += sz;
    }
    off
}

fn type_layout(
    ty: &Type,
    structs: &HashMap<&str, &MirStruct>,
    enums: &HashMap<&str, &MirEnum>,
) -> (u32, u32) {
    match ty {
        Type::I8 | Type::U8 | Type::Bool | Type::Void => (1, 1),
        Type::I16 | Type::U16 => (2, 2),
        Type::I32 | Type::U32 | Type::F32 | Type::Pool(_) | Type::Idx(_) | Type::ArenaRef(_) | Type::Mask(_) => (4, 4),
        Type::Simd(kind) => (kind.byte_size() as u32, kind.lane().elem_byte_size() as u32),
        Type::Enum(name) => {
            let (sz, al, _) = enum_layout(name, structs, enums);
            (sz, al)
        }
        Type::I64 | Type::U64 | Type::F64 | Type::Id(_) | Type::List(_) | Type::BytesView | Type::StrView => (8, 8),
        Type::Struct(name) => {
            let Some(sd) = structs.get(name.as_str()) else {
                return (8, 8);
            };
            let mut off = 0u32;
            let mut max_align = 1u32;
            for (_, ft) in &sd.fields {
                let (sz, al) = type_layout(ft, structs, enums);
                max_align = max_align.max(al);
                off = align_up(off, al) + sz;
            }
            (align_up(off.max(1), max_align), max_align)
        }
        Type::Option(inner) => tagged_layout(inner, structs, enums),
        Type::Result(ok, err) => {
            let (ok_size, ok_align) = tagged_layout(ok, structs, enums);
            let (err_size, err_align) = tagged_layout(err, structs, enums);
            let align = ok_align.max(err_align);
            (align_up(ok_size.max(err_size), align), align)
        }
        _ => (8, 8),
    }
}

fn struct_field_offset(
    sname: &str,
    fidx: usize,
    structs: &HashMap<&str, &MirStruct>,
    enums: &HashMap<&str, &MirEnum>,
) -> u32 {
    let sd = structs[sname];
    let mut off = 0u32;
    for (i, (_, ft)) in sd.fields.iter().enumerate() {
        let (sz, al) = type_layout(ft, structs, enums);
        off = align_up(off, al);
        if i == fidx {
            return off;
        }
        off += sz;
    }
    off
}

fn tagged_layout(
    inner: &Type,
    structs: &HashMap<&str, &MirStruct>,
    enums: &HashMap<&str, &MirEnum>,
) -> (u32, u32) {
    let (size, align) = type_layout(inner, structs, enums);
    (align_up(1, align) + size, align)
}

fn payload_offset(
    inner: &Type,
    structs: &HashMap<&str, &MirStruct>,
    enums: &HashMap<&str, &MirEnum>,
) -> u32 {
    let (_, ial) = type_layout(inner, structs, enums);
    align_up(1, ial)
}

fn compute_reassigned_mut_scalars(
    mir: &MirProgram,
    eligible: &HashSet<&str>,
    enums: &HashMap<&str, &MirEnum>,
) -> HashSet<(String, usize)> {
    let mut set: HashSet<(String, usize)> = HashSet::new();
    fn scan_stmts(
        stmts: &[MirStmt],
        f: &MirFunc,
        enums: &HashMap<&str, &MirEnum>,
        set: &mut HashSet<(String, usize)>,
    ) {
        for s in stmts {
            match s {
                MirStmt::Assign { dst, is_decl: false, .. } => {
                    if f.locals[*dst].is_mut_param && !is_mem_type(&f.locals[*dst].ty, enums) {
                        set.insert((f.name.clone(), *dst));
                    }
                }
                MirStmt::If { then_body, else_body, .. } => {
                    scan_stmts(then_body, f, enums, set);
                    scan_stmts(else_body, f, enums, set);
                }
                MirStmt::While { step, body, .. } => {
                    scan_stmts(step, f, enums, set);
                    scan_stmts(body, f, enums, set);
                }
                MirStmt::Match { arms, .. } => {
                    for a in arms {
                        scan_stmts(&a.body, f, enums, set);
                    }
                }
                MirStmt::ArenaScope { body } => scan_stmts(body, f, enums, set),
                _ => {}
            }
        }
    }
    for f in &mir.funcs {
        if eligible.contains(f.name.as_str()) {
            scan_stmts(&f.body, f, enums, &mut set);
        }
    }
    let func_map: HashMap<&str, &MirFunc> = mir.funcs.iter().map(|f| (f.name.as_str(), f)).collect();
    loop {
        let before = set.len();
        fn prop_expr(
            e: &MirExpr,
            caller: &MirFunc,
            func_map: &HashMap<&str, &MirFunc>,
            enums: &HashMap<&str, &MirEnum>,
            set: &mut HashSet<(String, usize)>,
        ) {
            match &e.kind {
                MirExprKind::Call { func, args } => {
                    if let Some(callee) = func_map.get(func.as_str()) {
                        for (p, a) in callee.params.iter().zip(args) {
                            if set.contains(&(callee.name.clone(), p.local)) {
                                if let Some(MirPlace::Local(lid)) = &a.mut_place {
                                    if caller.locals[*lid].is_mut_param && !is_mem_type(&caller.locals[*lid].ty, enums) {
                                        set.insert((caller.name.clone(), *lid));
                                    }
                                }
                            }
                            prop_expr(&a.expr, caller, func_map, enums, set);
                        }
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
                | MirExprKind::DeepClone(expr) => prop_expr(expr, caller, func_map, enums, set),
                MirExprKind::ConstructWrapper { payload: Some(expr), .. } => {
                    prop_expr(expr, caller, func_map, enums, set);
                }
                MirExprKind::BinOp { lhs, rhs, .. }
                | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
                | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
                | MirExprKind::PoolInsert { pool: lhs, val: rhs }
                | MirExprKind::PoolGet { pool: lhs, id: rhs }
                | MirExprKind::PoolRemove { pool: lhs, id: rhs } => {
                    prop_expr(lhs, caller, func_map, enums, set);
                    prop_expr(rhs, caller, func_map, enums, set);
                }
                MirExprKind::PoolSet { pool, id, val } => {
                    prop_expr(pool, caller, func_map, enums, set);
                    prop_expr(id, caller, func_map, enums, set);
                    prop_expr(val, caller, func_map, enums, set);
                }
                MirExprKind::If { cond, then_expr, else_expr } => {
                    prop_expr(cond, caller, func_map, enums, set);
                    prop_expr(then_expr, caller, func_map, enums, set);
                    prop_expr(else_expr, caller, func_map, enums, set);
                }
                MirExprKind::MapLit(entries) => {
                    for (k, v) in entries {
                        prop_expr(k, caller, func_map, enums, set);
                        prop_expr(v, caller, func_map, enums, set);
                    }
                }
                MirExprKind::ListLit(fields)
                | MirExprKind::Interp(fields)
                | MirExprKind::Construct { fields, .. }
                | MirExprKind::ConstructEnum { fields, .. }
                | MirExprKind::Intrinsic { args: fields, .. } => {
                    for x in fields {
                        prop_expr(x, caller, func_map, enums, set);
                    }
                }
                _ => {}
            }
        }
        fn prop_place(
            place: &MirPlace,
            caller: &MirFunc,
            func_map: &HashMap<&str, &MirFunc>,
            enums: &HashMap<&str, &MirEnum>,
            set: &mut HashSet<(String, usize)>,
        ) {
            match place {
                MirPlace::Local(_) => {}
                MirPlace::Field(base, ..) => prop_place(base, caller, func_map, enums, set),
                MirPlace::Index(base, idx, ..) => {
                    prop_place(base, caller, func_map, enums, set);
                    prop_expr(idx, caller, func_map, enums, set);
                }
            }
        }
        fn prop_stmts(
            stmts: &[MirStmt],
            caller: &MirFunc,
            func_map: &HashMap<&str, &MirFunc>,
            enums: &HashMap<&str, &MirEnum>,
            set: &mut HashSet<(String, usize)>,
        ) {
            for s in stmts {
                match s {
                    MirStmt::Assign { expr, .. }
                    | MirStmt::Expr(expr)
                    | MirStmt::Assert { cond: expr, .. } => prop_expr(expr, caller, func_map, enums, set),
                    MirStmt::PlaceSet { place, val, .. } => {
                        prop_place(place, caller, func_map, enums, set);
                        prop_expr(val, caller, func_map, enums, set);
                    }
                    MirStmt::SliceSet { slice, idx, val, .. } => {
                        prop_expr(slice, caller, func_map, enums, set);
                        prop_expr(idx, caller, func_map, enums, set);
                        prop_expr(val, caller, func_map, enums, set);
                    }
                    MirStmt::If { cond, then_body, else_body } => {
                        prop_expr(cond, caller, func_map, enums, set);
                        prop_stmts(then_body, caller, func_map, enums, set);
                        prop_stmts(else_body, caller, func_map, enums, set);
                    }
                    MirStmt::While { cond, step, body } => {
                        prop_expr(cond, caller, func_map, enums, set);
                        prop_stmts(step, caller, func_map, enums, set);
                        prop_stmts(body, caller, func_map, enums, set);
                    }
                    MirStmt::Match { scrutinee, arms } => {
                        prop_expr(scrutinee, caller, func_map, enums, set);
                        for a in arms {
                            prop_stmts(&a.body, caller, func_map, enums, set);
                        }
                    }
                    MirStmt::ArenaScope { body } => prop_stmts(body, caller, func_map, enums, set),
                    MirStmt::Return { val: Some(e), .. } => prop_expr(e, caller, func_map, enums, set),
                    _ => {}
                }
            }
        }
        for f in &mir.funcs {
            if eligible.contains(f.name.as_str()) {
                prop_stmts(&f.body, f, &func_map, enums, &mut set);
            }
        }
        if set.len() == before {
            break;
        }
    }
    set
}

#[derive(Default)]
struct Features {
    commands: BTreeSet<Command>,
    host_log: bool,
    print: bool,
    arena: bool,
    pool_heap: bool,
    bounded_elements: HashSet<Type>,
}

fn scan_features(
    mir: &MirProgram,
    eligible: &HashSet<&str>,
) -> (Features, Vec<Type>) {
    let mut features = Features::default();
    let mut pool_elem_keys: BTreeSet<String> = BTreeSet::new();
    let mut pool_elems: Vec<Type> = Vec::new();

    fn record_pool_ty(ty: &Type, keys: &mut BTreeSet<String>, out: &mut Vec<Type>) {
        if let Type::Pool(inner) = ty {
            let k = crate::mono::mangle_type(inner);
            if keys.insert(k) {
                out.push(inner.as_ref().clone());
            }
        }
    }

    fn walk_expr(
        e: &MirExpr,
        features: &mut Features,
        keys: &mut BTreeSet<String>,
        out: &mut Vec<Type>,
    ) {
        record_pool_ty(&e.ty, keys, out);
        if matches!(e.ty, Type::Str | Type::StrBuf | Type::Map(_, _) | Type::Set(_) | Type::Table(_)) || matches!(e.kind, MirExprKind::ListLit(_)) {
            features.pool_heap = true;
        }
        if matches!(e.kind, MirExprKind::Interp(_)) {
            features.arena = true;
        }
        match &e.kind {
            MirExprKind::SliceAlloc { len, init, .. } => {
                features.arena = true;
                walk_expr(len, features, keys, out);
                walk_expr(init, features, keys, out);
            }
            MirExprKind::PoolNew { cap, elem_ty } => {
                features.pool_heap = true;
                record_pool_ty(&Type::Pool(Box::new(elem_ty.clone())), keys, out);
                walk_expr(cap, features, keys, out);
            }
            MirExprKind::PoolInsert { pool, val } => {
                features.pool_heap = true;
                walk_expr(pool, features, keys, out);
                walk_expr(val, features, keys, out);
            }
            MirExprKind::PoolGet { pool, id } | MirExprKind::PoolRemove { pool, id } => {
                features.pool_heap = true;
                walk_expr(pool, features, keys, out);
                walk_expr(id, features, keys, out);
            }
            MirExprKind::PoolSet { pool, id, val } => {
                features.pool_heap = true;
                walk_expr(pool, features, keys, out);
                walk_expr(id, features, keys, out);
                walk_expr(val, features, keys, out);
            }
            MirExprKind::If { cond, then_expr, else_expr } => {
                walk_expr(cond, features, keys, out);
                walk_expr(then_expr, features, keys, out);
                walk_expr(else_expr, features, keys, out);
            }
            MirExprKind::PoolLen { pool } | MirExprKind::PoolCap { pool } => {
                features.pool_heap = true;
                walk_expr(pool, features, keys, out);
            }
            MirExprKind::Intrinsic { name, args } => {
                if let Some(op) = Command::lookup(name) {
                    features.commands.insert(op);
                    features.pool_heap |= matches!(op, Command::Args | Command::ReadStdin);
                }
                match name.as_str() {
                    "host_log" => features.host_log = true,
                    "arena_object" => features.arena = true,
                    "arena_list" => {
                        features.arena = true;
                        if let Type::List(elem) = &e.ty {
                            features.bounded_elements.insert(elem.as_ref().clone());
                        }
                    }
                    "view_to_owned" | "text_view_to_owned" => features.pool_heap = true,
                    "print" => {
                        features.print = true;
                        features.pool_heap = true;
                        features.arena = true;
                    }
                    "fmt_f64" | "to_str" => features.arena = true,
                    "json_encode" | "json_decode" => {
                        features.pool_heap = true;
                        features.arena = true;
                    }
                    "json_valid" | "json_get_str" | "json_get_i64" | "json_get_bool"
                    | "json_get_raw" | "json_array_items" | "json_escape" | "json_parse_str"
                    | "sha256_bytes" | "sha256_hex" | "hmac_sha256" | "hmac_sha256_hex" | "const_time_eq"
                    | "ed25519_public_key" | "ed25519_sign" | "ed25519_verify"
                    | "hex_encode" | "hex_decode" | "base64_encode" | "base64_decode"
                    | "base64url_encode" | "base64url_decode" | "url_encode" | "url_decode"
                    | "str_to_bytes" | "bytes_to_str" | "list_slice" | "list_copy" | "list_extend"
                    | "map_copy" | "set_new" | "set_insert" | "set_contains" | "set_remove"
                    | "set_items" | "set_copy" | "table_new" | "table_add" | "table_copy" | "to_le_bytes" => {
                        features.pool_heap = true;
                    }
                    _ => {}
                }
                for a in args {
                    walk_expr(a, features, keys, out);
                }
            }
            MirExprKind::UnaryOp { expr, .. }
            | MirExprKind::Cast { expr, .. }
            | MirExprKind::FieldGet { base: expr, .. }
            | MirExprKind::SliceLen { slice: expr }
            | MirExprKind::IdIndex { id: expr }
            | MirExprKind::IdGen { id: expr }
            | MirExprKind::Try { expr, .. }
            | MirExprKind::DeepClone(expr) => {
                walk_expr(expr, features, keys, out);
            }
            MirExprKind::ConstructWrapper { payload: Some(expr), .. } => {
                walk_expr(expr, features, keys, out);
            }
            MirExprKind::BinOp { lhs, rhs, .. } | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. } => {
                walk_expr(lhs, features, keys, out);
                walk_expr(rhs, features, keys, out);
            }
            MirExprKind::MapLit(entries) => {
                for (k, v) in entries {
                    walk_expr(k, features, keys, out);
                    walk_expr(v, features, keys, out);
                }
            }
            MirExprKind::ListLit(fields)
            | MirExprKind::Interp(fields)
            | MirExprKind::Construct { fields, .. }
            | MirExprKind::ConstructEnum { fields, .. } => {
                for x in fields {
                    walk_expr(x, features, keys, out);
                }
            }
            MirExprKind::Call { args, .. } => {
                for a in args {
                    walk_expr(&a.expr, features, keys, out);
                }
            }
            _ => {}
        }
    }

    fn walk_place(
        place: &MirPlace,
        features: &mut Features,
        keys: &mut BTreeSet<String>,
        out: &mut Vec<Type>,
    ) {
        match place {
            MirPlace::Local(_) => {}
            MirPlace::Field(base, ..) => walk_place(base, features, keys, out),
            MirPlace::Index(base, idx, ..) => {
                walk_place(base, features, keys, out);
                walk_expr(idx, features, keys, out);
            }
        }
    }

    fn walk_stmts(
        stmts: &[MirStmt],
        features: &mut Features,
        keys: &mut BTreeSet<String>,
        out: &mut Vec<Type>,
    ) {
        for s in stmts {
            match s {
                MirStmt::Assign { expr, .. }
                | MirStmt::Expr(expr)
                | MirStmt::Assert { cond: expr, .. } => {
                    walk_expr(expr, features, keys, out);
                }
                MirStmt::PlaceSet { place, val, .. } => {
                    walk_place(place, features, keys, out);
                    walk_expr(val, features, keys, out);
                }
                MirStmt::SliceSet { slice, idx, val, .. } => {
                    walk_expr(slice, features, keys, out);
                    walk_expr(idx, features, keys, out);
                    walk_expr(val, features, keys, out);
                }
                MirStmt::If { cond, then_body, else_body } => {
                    walk_expr(cond, features, keys, out);
                    walk_stmts(then_body, features, keys, out);
                    walk_stmts(else_body, features, keys, out);
                }
                MirStmt::While { cond, step, body } => {
                    walk_expr(cond, features, keys, out);
                    walk_stmts(step, features, keys, out);
                    walk_stmts(body, features, keys, out);
                }
                MirStmt::Match { scrutinee, arms } => {
                    walk_expr(scrutinee, features, keys, out);
                    for a in arms {
                        walk_stmts(&a.body, features, keys, out);
                    }
                }
                MirStmt::ArenaScope { body } => {
                    walk_stmts(body, features, keys, out);
                }
                MirStmt::Return { val: Some(e), .. } => {
                    walk_expr(e, features, keys, out);
                }
                _ => {}
            }
        }
    }

    for f in &mir.funcs {
        if eligible.contains(f.name.as_str()) {
            record_pool_ty(&f.ret, &mut pool_elem_keys, &mut pool_elems);
            for l in &f.locals {
                record_pool_ty(&l.ty, &mut pool_elem_keys, &mut pool_elems);
            }
            walk_stmts(
                &f.body,
                &mut features,
                &mut pool_elem_keys,
                &mut pool_elems,
            );
        }
    }
    (features, pool_elems)
}

struct TypeRegistry {
    sigs: Vec<FuncSig>,
    map: HashMap<FuncSig, u32>,
}

impl TypeRegistry {
    fn new() -> Self {
        Self { sigs: Vec::new(), map: HashMap::new() }
    }

    fn intern(&mut self, sig: FuncSig) -> u32 {
        if let Some(&idx) = self.map.get(&sig) {
            return idx;
        }
        let idx = self.sigs.len() as u32;
        self.sigs.push(sig.clone());
        self.map.insert(sig, idx);
        idx
    }
}

struct DefinedFunc {
    type_idx: u32,
    extra_locals: Vec<ValType>,
    body: Vec<u8>,
}

struct PoolHelperFns {
    new_fn: u32,
    insert_fn: u32,
    get_fn: u32,
    set_fn: u32,
    remove_fn: u32,
}

fn emit_local_get(c: &mut Vec<u8>, idx: u32) {
    c.push(0x20);
    write_u32(c, idx);
}

fn emit_local_set(c: &mut Vec<u8>, idx: u32) {
    c.push(0x21);
    write_u32(c, idx);
}

fn emit_local_tee(c: &mut Vec<u8>, idx: u32) {
    c.push(0x22);
    write_u32(c, idx);
}

fn emit_global_get(c: &mut Vec<u8>, idx: u32) {
    c.push(0x23);
    write_u32(c, idx);
}

fn emit_global_set(c: &mut Vec<u8>, idx: u32) {
    c.push(0x24);
    write_u32(c, idx);
}

fn emit_i32_const(c: &mut Vec<u8>, v: i32) {
    c.push(0x41);
    write_i32(c, v);
}

fn emit_i64_const(c: &mut Vec<u8>, v: i64) {
    c.push(0x42);
    write_i64(c, v);
}

fn emit_f32_const(c: &mut Vec<u8>, v: f32) {
    c.push(0x43);
    c.extend_from_slice(&v.to_le_bytes());
}

fn emit_f64_const(c: &mut Vec<u8>, v: f64) {
    c.push(0x44);
    c.extend_from_slice(&v.to_le_bytes());
}

fn emit_call(c: &mut Vec<u8>, idx: u32) {
    c.push(0x10);
    write_u32(c, idx);
}

fn emit_load_op(c: &mut Vec<u8>, opcode: u8, align_log2: u32, offset: u32) {
    c.push(opcode);
    write_u32(c, align_log2);
    write_u32(c, offset);
}

fn emit_store_op(c: &mut Vec<u8>, opcode: u8, align_log2: u32, offset: u32) {
    c.push(opcode);
    write_u32(c, align_log2);
    write_u32(c, offset);
}

fn emit_load_scalar_at(c: &mut Vec<u8>, ty: &Type, offset: u32) {
    match ty {
        Type::I8 => emit_load_op(c, 0x2c, 0, offset),
        Type::U8 | Type::Bool | Type::Void => emit_load_op(c, 0x2d, 0, offset),
        Type::I16 => emit_load_op(c, 0x2e, 1, offset),
        Type::U16 => emit_load_op(c, 0x2f, 1, offset),
        Type::I32 | Type::U32 | Type::Enum(_) | Type::Pool(_) | Type::Idx(_) | Type::ArenaRef(_) | Type::Mask(_) => emit_load_op(c, 0x28, 2, offset),
        Type::I64 | Type::U64 | Type::Id(_) | Type::List(_) => emit_load_op(c, 0x29, 3, offset),
        Type::F32 => emit_load_op(c, 0x2a, 2, offset),
        Type::F64 => emit_load_op(c, 0x2b, 3, offset),
        _ => emit_load_op(c, 0x29, 3, offset),
    }
}

fn emit_store_scalar_at(c: &mut Vec<u8>, ty: &Type, offset: u32) {
    match ty {
        Type::I8 | Type::U8 | Type::Bool | Type::Void => emit_store_op(c, 0x3a, 0, offset),
        Type::I16 | Type::U16 => emit_store_op(c, 0x3b, 1, offset),
        Type::I32 | Type::U32 | Type::Enum(_) | Type::Pool(_) | Type::Idx(_) | Type::ArenaRef(_) | Type::Mask(_) => emit_store_op(c, 0x36, 2, offset),
        Type::I64 | Type::U64 | Type::Id(_) | Type::List(_) => emit_store_op(c, 0x37, 3, offset),
        Type::F32 => emit_store_op(c, 0x38, 2, offset),
        Type::F64 => emit_store_op(c, 0x39, 3, offset),
        _ => emit_store_op(c, 0x37, 3, offset),
    }
}

fn emit_memcpy_const(c: &mut Vec<u8>, dst_local: u32, src_local: u32, size: u32) {
    let mut off = 0u32;
    while off + 8 <= size {
        emit_local_get(c, dst_local);
        emit_local_get(c, src_local);
        emit_load_op(c, 0x29, 0, off);
        emit_store_op(c, 0x37, 0, off);
        off += 8;
    }
    while off + 4 <= size {
        emit_local_get(c, dst_local);
        emit_local_get(c, src_local);
        emit_load_op(c, 0x28, 0, off);
        emit_store_op(c, 0x36, 0, off);
        off += 4;
    }
    while off < size {
        emit_local_get(c, dst_local);
        emit_local_get(c, src_local);
        emit_load_op(c, 0x2d, 0, off);
        emit_store_op(c, 0x3a, 0, off);
        off += 1;
    }
}

fn emit_zero_const(c: &mut Vec<u8>, dst_local: u32, size: u32) {
    let mut off = 0u32;
    while off + 8 <= size {
        emit_local_get(c, dst_local);
        emit_i64_const(c, 0);
        emit_store_op(c, 0x37, 0, off);
        off += 8;
    }
    while off + 4 <= size {
        emit_local_get(c, dst_local);
        emit_i32_const(c, 0);
        emit_store_op(c, 0x36, 0, off);
        off += 4;
    }
    while off < size {
        emit_local_get(c, dst_local);
        emit_i32_const(c, 0);
        emit_store_op(c, 0x3a, 0, off);
        off += 1;
    }
}

fn emit_narrow_int(c: &mut Vec<u8>, ty: &Type) {
    match ty {
        Type::I8 => {
            emit_i32_const(c, 24);
            c.push(0x74);
            emit_i32_const(c, 24);
            c.push(0x75);
        }
        Type::U8 => {
            emit_i32_const(c, 0xff);
            c.push(0x71);
        }
        Type::I16 => {
            emit_i32_const(c, 16);
            c.push(0x74);
            emit_i32_const(c, 16);
            c.push(0x75);
        }
        Type::U16 => {
            emit_i32_const(c, 0xffff);
            c.push(0x71);
        }
        _ => {}
    }
}

fn emit_trap_if(code: &mut Vec<u8>) {
    code.extend_from_slice(&[0x04, 0x40, 0x00, 0x0b]);
}

fn emit_oom_if(code: &mut Vec<u8>) {
    code.extend_from_slice(&[0x04, 0x40]);
    emit_i32_const(code, 1);
    emit_global_set(code, G_OOM);
    code.extend_from_slice(&[0x00, 0x0b]);
}

fn arithmetic_opcode(op: BinOp, wide: bool) -> u8 {
    match op {
        BinOp::Add => if wide { 0x7c } else { 0x6a },
        BinOp::Sub => if wide { 0x7d } else { 0x6b },
        BinOp::Mul => if wide { 0x7e } else { 0x6c },
        _ => unreachable!(),
    }
}

fn build_checked_integer_fn(ty: &Type, op: BinOp, types: &mut TypeRegistry) -> DefinedFunc {
    let vt = scalar_val_type(ty);
    let signed = ty.is_signed_int();
    let (lo, hi) = ty.int_bounds().unwrap();
    let type_idx = types.intern(FuncSig { params: vec![vt, vt], results: vec![vt] });
    let mut body = Vec::new();
    let c = &mut body;
    if matches!(op, BinOp::Shl | BinOp::Shr) {
        let width = ty.int_bit_width().unwrap();
        emit_local_get(c, 1);
        if vt == ValType::I64 {
            emit_i64_const(c, width as i64);
            c.push(0x5a);
        } else {
            emit_i32_const(c, width as i32);
            c.push(0x4f);
        }
        emit_trap_if(c);
        emit_local_get(c, 0);
        emit_local_get(c, 1);
        if op == BinOp::Shl {
            c.push(if vt == ValType::I64 { 0x86 } else { 0x74 });
            match ty {
                Type::U8 => {
                    emit_i32_const(c, 0xff);
                    c.push(0x71);
                }
                Type::U16 => {
                    emit_i32_const(c, 0xffff);
                    c.push(0x71);
                }
                Type::I8 => {
                    emit_i32_const(c, 24);
                    c.push(0x74);
                    emit_i32_const(c, 24);
                    c.push(0x75);
                }
                Type::I16 => {
                    emit_i32_const(c, 16);
                    c.push(0x74);
                    emit_i32_const(c, 16);
                    c.push(0x75);
                }
                _ => {}
            }
        } else {
            c.push(match (vt, signed) {
                (ValType::I64, true) => 0x87,
                (ValType::I64, false) => 0x88,
                (_, true) => 0x75,
                (_, false) => 0x76,
            });
        }
        return DefinedFunc { type_idx, extra_locals: Vec::new(), body };
    }
    if op == BinOp::Mod {
        emit_local_get(c, 0);
        if vt == ValType::I32 {
            emit_i32_const(c, lo as i32);
            c.push(0x46);
            emit_local_get(c, 1);
            emit_i32_const(c, -1);
            c.push(0x46);
        } else {
            emit_i64_const(c, lo as i64);
            c.push(0x51);
            emit_local_get(c, 1);
            emit_i64_const(c, -1);
            c.push(0x51);
        }
        c.push(0x71);
        emit_trap_if(c);
        emit_local_get(c, 0);
        emit_local_get(c, 1);
        c.push(if vt == ValType::I32 { 0x6f } else { 0x81 });
        return DefinedFunc { type_idx, extra_locals: Vec::new(), body };
    }

    for i in 0..2 {
        emit_local_get(c, i);
        if vt == ValType::I32 {
            c.push(if signed { 0xac } else { 0xad });
        }
    }
    c.push(if op == BinOp::Div { 0x7f } else { arithmetic_opcode(op, true) });
    emit_local_set(c, 2);

    if vt == ValType::I32 {
        emit_local_get(c, 2);
        if lo != 0 {
            emit_i64_const(c, lo as i64);
            c.push(0x7d);
        }
        emit_i64_const(c, (hi - lo) as i64);
        c.push(0x56);
        emit_trap_if(c);
        emit_local_get(c, 2);
        c.push(0xa7);
    } else {
        match op {
            BinOp::Add | BinOp::Sub if signed => {
                emit_local_get(c, 0);
                emit_local_get(c, if op == BinOp::Add { 2 } else { 1 });
                c.push(0x85);
                emit_local_get(c, if op == BinOp::Add { 1 } else { 0 });
                emit_local_get(c, 2);
                c.push(0x85);
                c.push(0x83);
                emit_i64_const(c, 0);
                c.push(0x53);
                emit_trap_if(c);
            }
            BinOp::Add | BinOp::Sub => {
                emit_local_get(c, if op == BinOp::Add { 2 } else { 0 });
                emit_local_get(c, if op == BinOp::Add { 0 } else { 1 });
                c.push(0x54);
                emit_trap_if(c);
            }
            BinOp::Mul => {
                emit_local_get(c, 1);
                c.push(0x50);
                c.push(0x45);
                c.extend_from_slice(&[0x04, 0x40]);
                if signed {
                    emit_local_get(c, 2);
                    emit_i64_const(c, i64::MIN);
                    c.push(0x51);
                    emit_local_get(c, 1);
                    emit_i64_const(c, -1);
                    c.extend_from_slice(&[0x51, 0x71]);
                    emit_trap_if(c);
                }
                emit_local_get(c, 2);
                emit_local_get(c, 1);
                c.push(if signed { 0x7f } else { 0x80 });
                emit_local_get(c, 0);
                c.push(0x52);
                emit_trap_if(c);
                c.push(0x0b);
            }
            _ => unreachable!(),
        }
        emit_local_get(c, 2);
    }
    DefinedFunc { type_idx, extra_locals: vec![ValType::I64], body }
}

fn emit_fuel_tick(c: &mut Vec<u8>) {
    emit_global_get(c, G_FUEL);
    c.push(0x50);
    emit_trap_if(c);
    emit_global_get(c, G_FUEL);
    emit_i64_const(c, 1);
    c.push(0x7d);
    emit_global_set(c, G_FUEL);
}

fn emit_fuel_charge(c: &mut Vec<u8>, count: u32) {
    emit_global_get(c, G_FUEL);
    emit_local_get(c, count);
    c.extend_from_slice(&[0x54, 0x04, 0x40]);
    emit_i64_const(c, 0);
    emit_global_set(c, G_FUEL);
    c.extend_from_slice(&[0x00, 0x0b]);
    emit_global_get(c, G_FUEL);
    emit_local_get(c, count);
    c.push(0x7d);
    emit_global_set(c, G_FUEL);
}

fn build_arena_alloc_fn(types: &mut TypeRegistry) -> DefinedFunc {
    let type_idx = types.intern(FuncSig {
        params: vec![ValType::I32, ValType::I32],
        results: vec![ValType::I32],
    });
    let extra_locals = vec![ValType::I32, ValType::I32, ValType::I32];
    let bytes_l = 0u32;
    let align_l = 1u32;
    let aligned_l = 2u32;
    let end_l = 3u32;
    let cur_l = 4u32;

    let mut c = Vec::new();
    emit_local_get(&mut c, bytes_l);
    c.extend_from_slice(&[0x45, 0x04, 0x40]);
    emit_i32_const(&mut c, 0);
    c.extend_from_slice(&[0x0f, 0x0b]);
    emit_local_get(&mut c, bytes_l);
    emit_i32_const(&mut c, 0);
    c.push(0x48);
    emit_oom_if(&mut c);

    emit_global_get(&mut c, G_ARENA);
    emit_local_get(&mut c, align_l);
    emit_i32_const(&mut c, 1);
    c.push(0x6b);
    c.push(0x6a);
    emit_local_get(&mut c, align_l);
    emit_i32_const(&mut c, 1);
    c.push(0x6b);
    emit_i32_const(&mut c, -1);
    c.push(0x73);
    c.push(0x71);
    emit_local_tee(&mut c, aligned_l);

    emit_local_get(&mut c, bytes_l);
    c.push(0x6a);
    emit_local_tee(&mut c, end_l);

    emit_local_get(&mut c, aligned_l);
    c.push(0x49);
    emit_local_get(&mut c, end_l);
    emit_global_get(&mut c, G_POOL);
    c.push(0x4b);
    c.push(0x72);
    emit_oom_if(&mut c);

    c.push(0x3f);
    c.push(0x00);
    emit_i32_const(&mut c, 16);
    c.push(0x74);
    emit_local_tee(&mut c, cur_l);
    emit_local_get(&mut c, end_l);
    c.push(0x49);
    c.push(0x04);
    c.push(0x40);
    emit_local_get(&mut c, end_l);
    emit_local_get(&mut c, cur_l);
    c.push(0x6b);
    emit_i32_const(&mut c, 65535);
    c.push(0x6a);
    emit_i32_const(&mut c, 16);
    c.push(0x76);
    c.push(0x40);
    c.push(0x00);
    emit_i32_const(&mut c, -1);
    c.push(0x46);
    emit_oom_if(&mut c);
    c.push(0x0b);

    emit_local_get(&mut c, end_l);
    emit_global_set(&mut c, G_ARENA);
    emit_local_get(&mut c, aligned_l);

    DefinedFunc { type_idx, extra_locals, body: c }
}

fn build_pool_alloc_fn(types: &mut TypeRegistry, max_pages: u32) -> DefinedFunc {
    let type_idx = types.intern(FuncSig {
        params: vec![ValType::I32, ValType::I32],
        results: vec![ValType::I32],
    });
    let extra_locals = vec![ValType::I32, ValType::I32, ValType::I32];
    let bytes_l = 0u32;
    let align_l = 1u32;
    let aligned_l = 2u32;
    let cur_p_l = 3u32;
    let ptr_l = 4u32;

    let mut c = Vec::new();
    c.push(0x3f);
    c.push(0x00);
    emit_local_tee(&mut c, cur_p_l);
    emit_i32_const(&mut c, max_pages as i32);
    c.push(0x49);
    c.push(0x04);
    c.push(0x40);
    emit_i32_const(&mut c, max_pages as i32);
    emit_local_get(&mut c, cur_p_l);
    c.push(0x6b);
    c.push(0x40);
    c.push(0x00);
    emit_i32_const(&mut c, -1);
    c.push(0x46);
    emit_oom_if(&mut c);
    c.push(0x0b);

    emit_local_get(&mut c, bytes_l);
    emit_i32_const(&mut c, 0);
    c.push(0x48);
    emit_local_get(&mut c, bytes_l);
    emit_global_get(&mut c, G_POOL);
    emit_global_get(&mut c, G_ARENA);
    c.push(0x6b);
    c.push(0x4b);
    c.push(0x72);
    emit_oom_if(&mut c);

    emit_global_get(&mut c, G_POOL);
    emit_local_get(&mut c, bytes_l);
    c.push(0x6b);
    emit_local_get(&mut c, align_l);
    emit_i32_const(&mut c, 1);
    c.push(0x6b);
    emit_i32_const(&mut c, -1);
    c.push(0x73);
    c.push(0x71);
    emit_local_tee(&mut c, aligned_l);
    emit_global_get(&mut c, G_ARENA);
    c.push(0x49);
    emit_oom_if(&mut c);

    emit_local_get(&mut c, aligned_l);
    emit_local_set(&mut c, ptr_l);
    c.push(0x02);
    c.push(0x40);
    c.push(0x03);
    c.push(0x40);
    emit_local_get(&mut c, ptr_l);
    emit_global_get(&mut c, G_POOL);
    c.push(0x4f);
    c.push(0x0d);
    write_u32(&mut c, 1);
    emit_local_get(&mut c, ptr_l);
    emit_i32_const(&mut c, 0);
    emit_store_op(&mut c, 0x3a, 0, 0);
    emit_local_get(&mut c, ptr_l);
    emit_i32_const(&mut c, 1);
    c.push(0x6a);
    emit_local_set(&mut c, ptr_l);
    c.push(0x0c);
    write_u32(&mut c, 0);
    c.push(0x0b);
    c.push(0x0b);

    emit_local_get(&mut c, aligned_l);
    emit_global_set(&mut c, G_POOL);
    emit_local_get(&mut c, aligned_l);

    DefinedFunc { type_idx, extra_locals, body: c }
}

fn build_pool_helpers_for(
    elem_ty: &Type,
    structs: &HashMap<&str, &MirStruct>,
    enums: &HashMap<&str, &MirEnum>,
    pool_alloc_fn: u32,
    fuel: bool,
    max_pages: u32,
    types: &mut TypeRegistry,
    defined: &mut Vec<DefinedFunc>,
    base_func_idx: u32,
) -> PoolHelperFns {
    let (elem_sz, elem_al) = type_layout(elem_ty, structs, enums);
    let elem_is_mem = is_mem_type(elem_ty, enums);
    let elem_vt = scalar_val_type(elem_ty);
    let max_bytes = (max_pages as u64) * 65536;
    let per_slot = (elem_sz as u64) + 9;
    let max_cap = (max_bytes / per_slot.max(1)) as i64;

    let new_fn = base_func_idx + defined.len() as u32;
    {
        let type_idx = types.intern(FuncSig {
            params: vec![ValType::I64],
            results: vec![ValType::I32],
        });
        let cap64_l = 0u32;
        let cap_l = 1u32;
        let hdr_l = 2u32;
        let gens_l = 3u32;
        let i_l = 4u32;
        let extra_locals = vec![ValType::I32, ValType::I32, ValType::I32, ValType::I32];
        let mut c = Vec::new();
        emit_local_get(&mut c, cap64_l);
        emit_i64_const(&mut c, 0);
        c.push(0x53);
        emit_local_get(&mut c, cap64_l);
        emit_i64_const(&mut c, max_cap);
        c.push(0x55);
        c.push(0x72);
        emit_oom_if(&mut c);

        if fuel {
            emit_fuel_charge(&mut c, cap64_l);
        }
        emit_local_get(&mut c, cap64_l);
        c.push(0xa7);
        emit_local_set(&mut c, cap_l);

        emit_i32_const(&mut c, 32);
        emit_i32_const(&mut c, 4);
        emit_call(&mut c, pool_alloc_fn);
        emit_local_set(&mut c, hdr_l);

        emit_local_get(&mut c, hdr_l);
        emit_local_get(&mut c, cap_l);
        emit_store_op(&mut c, 0x36, 2, 28);

        emit_local_get(&mut c, cap_l);
        emit_i32_const(&mut c, 0);
        c.push(0x4a);
        c.push(0x04);
        c.push(0x40);

        emit_local_get(&mut c, hdr_l);
        emit_local_get(&mut c, cap_l);
        emit_i32_const(&mut c, elem_sz as i32);
        c.push(0x6c);
        emit_i32_const(&mut c, elem_al as i32);
        emit_call(&mut c, pool_alloc_fn);
        emit_store_op(&mut c, 0x36, 2, 0);

        emit_local_get(&mut c, cap_l);
        emit_i32_const(&mut c, 4);
        c.push(0x6c);
        emit_i32_const(&mut c, 4);
        emit_call(&mut c, pool_alloc_fn);
        emit_local_set(&mut c, gens_l);
        emit_local_get(&mut c, hdr_l);
        emit_local_get(&mut c, gens_l);
        emit_store_op(&mut c, 0x36, 2, 4);

        emit_local_get(&mut c, hdr_l);
        emit_local_get(&mut c, cap_l);
        emit_i32_const(&mut c, 1);
        emit_call(&mut c, pool_alloc_fn);
        emit_store_op(&mut c, 0x36, 2, 8);

        emit_local_get(&mut c, hdr_l);
        emit_local_get(&mut c, cap_l);
        emit_i32_const(&mut c, 4);
        c.push(0x6c);
        emit_i32_const(&mut c, 4);
        emit_call(&mut c, pool_alloc_fn);
        emit_store_op(&mut c, 0x36, 2, 12);

        emit_i32_const(&mut c, 0);
        emit_local_set(&mut c, i_l);
        c.push(0x02);
        c.push(0x40);
        c.push(0x03);
        c.push(0x40);
        emit_local_get(&mut c, i_l);
        emit_local_get(&mut c, cap_l);
        c.push(0x4f);
        c.push(0x0d);
        write_u32(&mut c, 1);
        emit_local_get(&mut c, gens_l);
        emit_local_get(&mut c, i_l);
        emit_i32_const(&mut c, 2);
        c.push(0x74);
        c.push(0x6a);
        emit_i32_const(&mut c, 1);
        emit_store_op(&mut c, 0x36, 2, 0);
        emit_local_get(&mut c, i_l);
        emit_i32_const(&mut c, 1);
        c.push(0x6a);
        emit_local_set(&mut c, i_l);
        c.push(0x0c);
        write_u32(&mut c, 0);
        c.push(0x0b);
        c.push(0x0b);

        c.push(0x0b);

        emit_local_get(&mut c, hdr_l);
        defined.push(DefinedFunc { type_idx, extra_locals, body: c });
    }

    let insert_fn = base_func_idx + defined.len() as u32;
    {
        let type_idx = types.intern(FuncSig {
            params: vec![ValType::I32, elem_vt, ValType::I32],
            results: vec![],
        });
        let pool_l = 0u32;
        let val_l = 1u32;
        let sret_l = 2u32;
        let idx_l = 3u32;
        let ftop_l = 4u32;
        let slot_ptr_l = 5u32;
        let gen_l = 6u32;
        let extra_locals = vec![ValType::I32, ValType::I32, ValType::I32, ValType::I32];
        let mut c = Vec::new();

        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 24);
        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 28);
        c.push(0x4f);
        c.push(0x04);
        c.push(0x40);
        emit_local_get(&mut c, sret_l);
        emit_i32_const(&mut c, 0);
        emit_store_op(&mut c, 0x3a, 0, 0);
        c.push(0x0f);
        c.push(0x0b);

        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 16);
        emit_local_tee(&mut c, ftop_l);
        emit_i32_const(&mut c, 0);
        c.push(0x4b);
        c.push(0x04);
        c.push(0x40);
        emit_local_get(&mut c, ftop_l);
        emit_i32_const(&mut c, 1);
        c.push(0x6b);
        emit_local_set(&mut c, ftop_l);
        emit_local_get(&mut c, pool_l);
        emit_local_get(&mut c, ftop_l);
        emit_store_op(&mut c, 0x36, 2, 16);
        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 12);
        emit_local_get(&mut c, ftop_l);
        emit_i32_const(&mut c, 2);
        c.push(0x74);
        c.push(0x6a);
        emit_load_op(&mut c, 0x28, 2, 0);
        emit_local_set(&mut c, idx_l);
        c.push(0x05);
        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 20);
        emit_local_set(&mut c, idx_l);
        emit_local_get(&mut c, pool_l);
        emit_local_get(&mut c, idx_l);
        emit_i32_const(&mut c, 1);
        c.push(0x6a);
        emit_store_op(&mut c, 0x36, 2, 20);
        c.push(0x0b);

        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 0);
        emit_local_get(&mut c, idx_l);
        emit_i32_const(&mut c, elem_sz as i32);
        c.push(0x6c);
        c.push(0x6a);
        emit_local_set(&mut c, slot_ptr_l);

        if elem_is_mem {
            emit_memcpy_const(&mut c, slot_ptr_l, val_l, elem_sz);
        } else {
            emit_local_get(&mut c, slot_ptr_l);
            emit_local_get(&mut c, val_l);
            emit_store_scalar_at(&mut c, elem_ty, 0);
        }

        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 8);
        emit_local_get(&mut c, idx_l);
        c.push(0x6a);
        emit_i32_const(&mut c, 1);
        emit_store_op(&mut c, 0x3a, 0, 0);

        emit_local_get(&mut c, pool_l);
        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 24);
        emit_i32_const(&mut c, 1);
        c.push(0x6a);
        emit_store_op(&mut c, 0x36, 2, 24);

        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 4);
        emit_local_get(&mut c, idx_l);
        emit_i32_const(&mut c, 2);
        c.push(0x74);
        c.push(0x6a);
        emit_load_op(&mut c, 0x28, 2, 0);
        emit_local_set(&mut c, gen_l);

        emit_local_get(&mut c, sret_l);
        emit_i32_const(&mut c, 1);
        emit_store_op(&mut c, 0x3a, 0, 0);

        emit_local_get(&mut c, sret_l);
        emit_local_get(&mut c, gen_l);
        c.push(0xad);
        emit_i64_const(&mut c, 32);
        c.push(0x86);
        emit_local_get(&mut c, idx_l);
        c.push(0xad);
        c.push(0x84);
        emit_store_op(&mut c, 0x37, 3, 8);

        defined.push(DefinedFunc { type_idx, extra_locals, body: c });
    }

    let pay_off = payload_offset(elem_ty, structs, enums);
    let get_fn = base_func_idx + defined.len() as u32;
    {
        let type_idx = types.intern(FuncSig {
            params: vec![ValType::I32, ValType::I64, ValType::I32],
            results: vec![],
        });
        let pool_l = 0u32;
        let id_l = 1u32;
        let sret_l = 2u32;
        let idx_l = 3u32;
        let gen_l = 4u32;
        let src_l = 5u32;
        let dst_l = 6u32;
        let extra_locals = vec![ValType::I32, ValType::I32, ValType::I32, ValType::I32];
        let mut c = Vec::new();

        emit_local_get(&mut c, id_l);
        c.push(0xa7);
        emit_local_set(&mut c, idx_l);
        emit_local_get(&mut c, id_l);
        emit_i64_const(&mut c, 32);
        c.push(0x88);
        c.push(0xa7);
        emit_local_set(&mut c, gen_l);

        emit_local_get(&mut c, idx_l);
        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 28);
        c.push(0x49);
        c.push(0x04);
        c.push(0x40);
        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 8);
        emit_local_get(&mut c, idx_l);
        c.push(0x6a);
        emit_load_op(&mut c, 0x2d, 0, 0);
        c.push(0x04);
        c.push(0x40);
        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 4);
        emit_local_get(&mut c, idx_l);
        emit_i32_const(&mut c, 2);
        c.push(0x74);
        c.push(0x6a);
        emit_load_op(&mut c, 0x28, 2, 0);
        emit_local_get(&mut c, gen_l);
        c.push(0x46);
        c.push(0x04);
        c.push(0x40);

        emit_local_get(&mut c, sret_l);
        emit_i32_const(&mut c, 1);
        emit_store_op(&mut c, 0x3a, 0, 0);

        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 0);
        emit_local_get(&mut c, idx_l);
        emit_i32_const(&mut c, elem_sz as i32);
        c.push(0x6c);
        c.push(0x6a);
        emit_local_set(&mut c, src_l);

        emit_local_get(&mut c, sret_l);
        emit_i32_const(&mut c, pay_off as i32);
        c.push(0x6a);
        emit_local_set(&mut c, dst_l);

        if elem_is_mem {
            emit_memcpy_const(&mut c, dst_l, src_l, elem_sz);
        } else {
            emit_local_get(&mut c, dst_l);
            emit_local_get(&mut c, src_l);
            emit_load_scalar_at(&mut c, elem_ty, 0);
            emit_store_scalar_at(&mut c, elem_ty, 0);
        }
        c.push(0x0f);
        c.push(0x0b);
        c.push(0x0b);
        c.push(0x0b);

        emit_local_get(&mut c, sret_l);
        emit_i32_const(&mut c, 0);
        emit_store_op(&mut c, 0x3a, 0, 0);

        defined.push(DefinedFunc { type_idx, extra_locals, body: c });
    }

    let set_fn = base_func_idx + defined.len() as u32;
    {
        let type_idx = types.intern(FuncSig {
            params: vec![ValType::I32, ValType::I64, elem_vt],
            results: vec![ValType::I32],
        });
        let pool_l = 0u32;
        let id_l = 1u32;
        let val_l = 2u32;
        let idx_l = 3u32;
        let gen_l = 4u32;
        let dst_l = 5u32;
        let extra_locals = vec![ValType::I32, ValType::I32, ValType::I32];
        let mut c = Vec::new();

        emit_local_get(&mut c, id_l);
        c.push(0xa7);
        emit_local_set(&mut c, idx_l);
        emit_local_get(&mut c, id_l);
        emit_i64_const(&mut c, 32);
        c.push(0x88);
        c.push(0xa7);
        emit_local_set(&mut c, gen_l);

        emit_local_get(&mut c, idx_l);
        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 28);
        c.push(0x49);
        c.push(0x04);
        c.push(0x40);
        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 8);
        emit_local_get(&mut c, idx_l);
        c.push(0x6a);
        emit_load_op(&mut c, 0x2d, 0, 0);
        c.push(0x04);
        c.push(0x40);
        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 4);
        emit_local_get(&mut c, idx_l);
        emit_i32_const(&mut c, 2);
        c.push(0x74);
        c.push(0x6a);
        emit_load_op(&mut c, 0x28, 2, 0);
        emit_local_get(&mut c, gen_l);
        c.push(0x46);
        c.push(0x04);
        c.push(0x40);

        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 0);
        emit_local_get(&mut c, idx_l);
        emit_i32_const(&mut c, elem_sz as i32);
        c.push(0x6c);
        c.push(0x6a);
        emit_local_set(&mut c, dst_l);

        if elem_is_mem {
            emit_memcpy_const(&mut c, dst_l, val_l, elem_sz);
        } else {
            emit_local_get(&mut c, dst_l);
            emit_local_get(&mut c, val_l);
            emit_store_scalar_at(&mut c, elem_ty, 0);
        }
        emit_i32_const(&mut c, 1);
        c.push(0x0f);
        c.push(0x0b);
        c.push(0x0b);
        c.push(0x0b);

        emit_i32_const(&mut c, 0);

        defined.push(DefinedFunc { type_idx, extra_locals, body: c });
    }

    let remove_fn = base_func_idx + defined.len() as u32;
    {
        let type_idx = types.intern(FuncSig {
            params: vec![ValType::I32, ValType::I64, ValType::I32],
            results: vec![],
        });
        let pool_l = 0u32;
        let id_l = 1u32;
        let sret_l = 2u32;
        let idx_l = 3u32;
        let gen_l = 4u32;
        let src_l = 5u32;
        let dst_l = 6u32;
        let ng_l = 7u32;
        let ftop_l = 8u32;
        let extra_locals = vec![
            ValType::I32,
            ValType::I32,
            ValType::I32,
            ValType::I32,
            ValType::I32,
            ValType::I32,
        ];
        let mut c = Vec::new();

        emit_local_get(&mut c, id_l);
        c.push(0xa7);
        emit_local_set(&mut c, idx_l);
        emit_local_get(&mut c, id_l);
        emit_i64_const(&mut c, 32);
        c.push(0x88);
        c.push(0xa7);
        emit_local_set(&mut c, gen_l);

        emit_local_get(&mut c, idx_l);
        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 28);
        c.push(0x49);
        c.push(0x04);
        c.push(0x40);
        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 8);
        emit_local_get(&mut c, idx_l);
        c.push(0x6a);
        emit_load_op(&mut c, 0x2d, 0, 0);
        c.push(0x04);
        c.push(0x40);
        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 4);
        emit_local_get(&mut c, idx_l);
        emit_i32_const(&mut c, 2);
        c.push(0x74);
        c.push(0x6a);
        emit_load_op(&mut c, 0x28, 2, 0);
        emit_local_get(&mut c, gen_l);
        c.push(0x46);
        c.push(0x04);
        c.push(0x40);

        emit_local_get(&mut c, sret_l);
        emit_i32_const(&mut c, 1);
        emit_store_op(&mut c, 0x3a, 0, 0);

        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 0);
        emit_local_get(&mut c, idx_l);
        emit_i32_const(&mut c, elem_sz as i32);
        c.push(0x6c);
        c.push(0x6a);
        emit_local_set(&mut c, src_l);

        emit_local_get(&mut c, sret_l);
        emit_i32_const(&mut c, pay_off as i32);
        c.push(0x6a);
        emit_local_set(&mut c, dst_l);

        if elem_is_mem {
            emit_memcpy_const(&mut c, dst_l, src_l, elem_sz);
        } else {
            emit_local_get(&mut c, dst_l);
            emit_local_get(&mut c, src_l);
            emit_load_scalar_at(&mut c, elem_ty, 0);
            emit_store_scalar_at(&mut c, elem_ty, 0);
        }

        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 8);
        emit_local_get(&mut c, idx_l);
        c.push(0x6a);
        emit_i32_const(&mut c, 0);
        emit_store_op(&mut c, 0x3a, 0, 0);

        emit_local_get(&mut c, gen_l);
        emit_i32_const(&mut c, 1);
        c.push(0x6a);
        emit_local_tee(&mut c, ng_l);
        c.push(0x45);
        c.push(0x04);
        c.push(0x40);
        emit_i32_const(&mut c, 1);
        emit_local_set(&mut c, ng_l);
        c.push(0x0b);

        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 4);
        emit_local_get(&mut c, idx_l);
        emit_i32_const(&mut c, 2);
        c.push(0x74);
        c.push(0x6a);
        emit_local_get(&mut c, ng_l);
        emit_store_op(&mut c, 0x36, 2, 0);

        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 16);
        emit_local_set(&mut c, ftop_l);
        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 12);
        emit_local_get(&mut c, ftop_l);
        emit_i32_const(&mut c, 2);
        c.push(0x74);
        c.push(0x6a);
        emit_local_get(&mut c, idx_l);
        emit_store_op(&mut c, 0x36, 2, 0);

        emit_local_get(&mut c, pool_l);
        emit_local_get(&mut c, ftop_l);
        emit_i32_const(&mut c, 1);
        c.push(0x6a);
        emit_store_op(&mut c, 0x36, 2, 16);

        emit_local_get(&mut c, pool_l);
        emit_local_get(&mut c, pool_l);
        emit_load_op(&mut c, 0x28, 2, 24);
        emit_i32_const(&mut c, 1);
        c.push(0x6b);
        emit_store_op(&mut c, 0x36, 2, 24);

        c.push(0x0f);
        c.push(0x0b);
        c.push(0x0b);
        c.push(0x0b);

        emit_local_get(&mut c, sret_l);
        emit_i32_const(&mut c, 0);
        emit_store_op(&mut c, 0x3a, 0, 0);

        defined.push(DefinedFunc { type_idx, extra_locals, body: c });
    }

    PoolHelperFns { new_fn, insert_fn, get_fn, set_fn, remove_fn }
}

fn loop_body_is_hoistable(
    stmts: &[MirStmt],
    loop_var: usize,
    bound_var: Option<usize>,
) -> bool {
    fn can_interrupt_loop(e: &MirExpr) -> bool {
        match &e.kind {
            MirExprKind::Try { expr, check: Check::Proven, .. } => can_interrupt_loop(expr),
            MirExprKind::Call { .. } | MirExprKind::Try { .. } => true,
            MirExprKind::Intrinsic { name, .. } if matches!(name.as_str(), "host_log" | "print") || Command::lookup(name).is_some() => true,
            MirExprKind::UnaryOp { expr, .. }
            | MirExprKind::Cast { expr, .. }
            | MirExprKind::FieldGet { base: expr, .. }
            | MirExprKind::SliceLen { slice: expr }
            | MirExprKind::PoolNew { cap: expr, .. }
            | MirExprKind::PoolLen { pool: expr }
            | MirExprKind::PoolCap { pool: expr }
            | MirExprKind::IdIndex { id: expr }
            | MirExprKind::IdGen { id: expr } => can_interrupt_loop(expr),
            MirExprKind::ConstructWrapper { payload: Some(expr), .. } => can_interrupt_loop(expr),
            MirExprKind::BinOp { lhs, rhs, .. }
            | MirExprKind::SliceGet { slice: lhs, idx: rhs, .. }
            | MirExprKind::SliceAlloc { len: lhs, init: rhs, .. }
            | MirExprKind::PoolInsert { pool: lhs, val: rhs }
            | MirExprKind::PoolGet { pool: lhs, id: rhs }
            | MirExprKind::PoolRemove { pool: lhs, id: rhs } => can_interrupt_loop(lhs) || can_interrupt_loop(rhs),
            MirExprKind::PoolSet { pool, id, val } => {
                can_interrupt_loop(pool) || can_interrupt_loop(id) || can_interrupt_loop(val)
            }
            MirExprKind::If { cond, then_expr, else_expr } => {
                can_interrupt_loop(cond) || can_interrupt_loop(then_expr) || can_interrupt_loop(else_expr)
            }
            MirExprKind::MapLit(entries) => entries.iter().any(|(k, v)| can_interrupt_loop(k) || can_interrupt_loop(v)),
            MirExprKind::ListLit(fields)
            | MirExprKind::Interp(fields)
            | MirExprKind::Construct { fields, .. }
            | MirExprKind::ConstructEnum { fields, .. }
            | MirExprKind::Intrinsic { args: fields, .. } => {
                fields.iter().any(can_interrupt_loop)
            }
            _ => false,
        }
    }

    for s in stmts {
        match s {
            MirStmt::Assign { dst, expr, .. } => {
                if *dst == loop_var || bound_var == Some(*dst) || can_interrupt_loop(expr) {
                    return false;
                }
            }
            MirStmt::PlaceSet { place, val, .. } => {
                fn place_interrupts(p: &MirPlace) -> bool {
                    match p {
                        MirPlace::Local(_) => false,
                        MirPlace::Field(b, ..) => place_interrupts(b),
                        MirPlace::Index(b, idx, ..) => place_interrupts(b) || can_interrupt_loop(idx),
                    }
                }
                if place_interrupts(place) || can_interrupt_loop(val) {
                    return false;
                }
            }
            MirStmt::Expr(val) | MirStmt::Assert { cond: val, .. } => {
                if can_interrupt_loop(val) {
                    return false;
                }
            }
            MirStmt::SliceSet { slice, idx, val, .. } => {
                if can_interrupt_loop(slice) || can_interrupt_loop(idx) || can_interrupt_loop(val) {
                    return false;
                }
            }
            MirStmt::If { cond, then_body, else_body } => {
                if can_interrupt_loop(cond)
                    || !loop_body_is_hoistable(then_body, loop_var, bound_var)
                    || !loop_body_is_hoistable(else_body, loop_var, bound_var)
                {
                    return false;
                }
            }
            MirStmt::ArenaScope { body } => {
                if !loop_body_is_hoistable(body, loop_var, bound_var) {
                    return false;
                }
            }
            MirStmt::While { .. } | MirStmt::Break { .. } | MirStmt::Continue { .. } | MirStmt::Return { .. } | MirStmt::Match { .. } => {
                return false;
            }
            _ => return false,
        }
    }
    true
}

fn hoistable_range<'a>(
    cond: &'a MirExpr,
    step: &[MirStmt],
    body: &[MirStmt],
    slots: &[LocalLoc],
) -> Option<(&'a MirExpr, &'a MirExpr)> {
    let MirExprKind::BinOp { op: BinOp::Lt, lhs, rhs, .. } = &cond.kind else {
        return None;
    };
    let MirExprKind::Local(var) = lhs.kind else {
        return None;
    };
    if !lhs.ty.is_int() || lhs.ty != rhs.ty || !matches!(slots[var], LocalLoc::WasmLocal(_)) {
        return None;
    }
    let bound_var = match rhs.kind {
        MirExprKind::ConstInt(_) => None,
        MirExprKind::Local(b) if matches!(slots[b], LocalLoc::WasmLocal(_)) => Some(b),
        _ => return None,
    };
    let preceding = before_increment(body, step, var)?;
    loop_body_is_hoistable(preceding, var, bound_var).then_some((lhs, rhs))
}

struct LoopTarget {
    break_depth: u32,
    cont_depth: u32,
}

struct FuncEmitter<'a> {
    func: &'a MirFunc,
    structs: &'a HashMap<&'a str, &'a MirStruct>,
    enums: &'a HashMap<&'a str, &'a MirEnum>,
    func_map: &'a HashMap<&'a str, &'a MirFunc>,
    func_indices: &'a HashMap<String, u32>,
    runtime: &'a mut Runtime,
    internal: bool,
    #[cfg(test)]
    providers: bool,
    pool_alloc_fn: Option<u32>,
    wide_result: Option<u32>,
    reassigned_mut_scalars: &'a HashSet<(String, usize)>,
    arena_alloc_fn: Option<u32>,
    command_fns: &'a HashMap<Command, u32>,
    host_log_fn: Option<u32>,
    print_fn: Option<u32>,
    pool_helpers: &'a HashMap<String, PoolHelperFns>,
    fuel_enabled: bool,
    max_pages: u32,
    sret_local: Option<u32>,
    local_slots: Vec<LocalLoc>,
    extra_locals: Vec<ValType>,
    param_count: u32,
    fp_local: Option<u32>,
    saved_sp_local: Option<u32>,
    frame_bytes: u32,
    arena_marks: Vec<u32>,
    ctrl_depth: u32,
    loop_stack: Vec<LoopTarget>,
    hoisted_loops: usize,
    code: Vec<u8>,
}

#[derive(Clone, Copy)]
enum LocalLoc {
    WasmLocal(u32),
    WasmPtrParam(u32),
    FrameSlot(u32),
}

impl<'a> FuncEmitter<'a> {
    fn alloc_wasm_local(&mut self, vt: ValType) -> u32 {
        let idx = self.param_count + self.extra_locals.len() as u32;
        self.extra_locals.push(vt);
        idx
    }

    fn ensure_fp(&mut self) -> u32 {
        if let Some(fp) = self.fp_local {
            return fp;
        }
        let saved = self.alloc_wasm_local(ValType::I32);
        let fp = self.alloc_wasm_local(ValType::I32);
        self.saved_sp_local = Some(saved);
        self.fp_local = Some(fp);
        fp
    }

    fn alloc_frame_slot(&mut self, size: u32, align: u32) -> u32 {
        self.ensure_fp();
        let off = align_up(self.frame_bytes, align);
        self.frame_bytes = off + size.max(1);
        off
    }

    fn emit_frame_addr(&mut self, off: u32) {
        let fp = self.ensure_fp();
        emit_local_get(&mut self.code, fp);
        if off > 0 {
            emit_i32_const(&mut self.code, off as i32);
            self.code.push(0x6a);
        }
    }

    fn emit_local_addr(&mut self, id: usize) {
        match self.local_slots[id] {
            LocalLoc::FrameSlot(off) => self.emit_frame_addr(off),
            LocalLoc::WasmPtrParam(wl) => emit_local_get(&mut self.code, wl),
            LocalLoc::WasmLocal(_) => panic!("cannot take address of scalar WasmLocal"),
        }
    }

    fn place_to_expr(&self, place: &MirPlace) -> MirExpr {
        match place {
            MirPlace::Local(id) => MirExpr {
                line: 0,
                kind: MirExprKind::Local(*id),
                ty: self.func.locals[*id].ty.clone(),
            },
            MirPlace::Field(base, fidx, fname) => {
                let be = self.place_to_expr(base);
                let line = be.line;
                let Type::Struct(ref sname) = be.ty else { panic!("field place on non-struct") };
                let fty = self.structs[sname.as_str()].fields[*fidx].1.clone();
                MirExpr {
                    line,
                    kind: MirExprKind::FieldGet {
                        base: Box::new(be),
                        field_idx: *fidx,
                        field_name: fname.clone(),
                    },
                    ty: fty,
                }
            }
            MirPlace::Index(base, idx, elem_ty, check) => {
                let be = self.place_to_expr(base);
                let line = idx.line;
                MirExpr {
                    line,
                    kind: MirExprKind::SliceGet {
                        slice: Box::new(be),
                        idx: idx.clone(),
                        check: *check,
                    },
                    ty: elem_ty.clone(),
                }
            }
        }
    }

    fn emit_place_addr(&mut self, place: &MirPlace) -> Type {
        match place {
            MirPlace::Local(id) => {
                self.emit_local_addr(*id);
                self.func.locals[*id].ty.clone()
            }
            MirPlace::Field(base, fidx, _) => {
                let bty = self.emit_place_addr(base);
                let Type::Struct(sname) = bty else { panic!("field place on non-struct") };
                let foff = struct_field_offset(&sname, *fidx, self.structs, self.enums);
                if foff > 0 {
                    emit_i32_const(&mut self.code, foff as i32);
                    self.code.push(0x6a);
                }
                self.structs[sname.as_str()].fields[*fidx].1.clone()
            }
            MirPlace::Index(base, idx, elem_ty, check) => {
                let slice_expr = self.place_to_expr(base);
                self.emit_slice_addr(&slice_expr, idx, elem_ty, *check);
                elem_ty.clone()
            }
        }
    }

    fn field_ptr(&mut self, base: u32, offset: u32) -> u32 {
        if offset == 0 {
            return base;
        }
        let ptr = self.alloc_wasm_local(ValType::I32);
        emit_local_get(&mut self.code, base);
        emit_i32_const(&mut self.code, offset as i32);
        self.code.push(0x6a);
        emit_local_set(&mut self.code, ptr);
        ptr
    }

    fn emit_field_eq(&mut self, ty: &Type, a: u32, b: u32, offset: u32) {
        if is_mem_type(ty, self.enums) {
            let first = self.field_ptr(a, offset);
            let second = self.field_ptr(b, offset);
            self.emit_mem_eq(ty, first, second);
        } else {
            emit_local_get(&mut self.code, a);
            emit_load_scalar_at(&mut self.code, ty, offset);
            emit_local_get(&mut self.code, b);
            emit_load_scalar_at(&mut self.code, ty, offset);
            self.emit_scalar_eq(ty, false);
        }
    }

    fn emit_mem_eq(&mut self, ty: &Type, a: u32, b: u32) {
        match ty {
            Type::Struct(name) => {
                let fields = &self.structs[name.as_str()].fields;
                if fields.is_empty() {
                    emit_i32_const(&mut self.code, 1);
                }
                for (i, (_, field)) in fields.iter().enumerate() {
                    self.emit_field_eq(field, a, b, struct_field_offset(name, i, self.structs, self.enums));
                    if i > 0 {
                        self.code.push(0x71);
                    }
                }
            }
            Type::Enum(name) => {
                let ed = self.enums[name.as_str()];
                let tag = self.alloc_wasm_local(ValType::I32);
                emit_local_get(&mut self.code, a);
                emit_load_op(&mut self.code, 0x28, 2, 0);
                emit_local_tee(&mut self.code, tag);
                emit_local_get(&mut self.code, b);
                emit_load_op(&mut self.code, 0x28, 2, 0);
                self.code.extend_from_slice(&[0x46, 0x04, ValType::I32.byte()]);
                self.code.extend_from_slice(&[0x02, ValType::I32.byte()]);
                for (vi, (_, fields)) in ed.variants.iter().enumerate() {
                    emit_local_get(&mut self.code, tag);
                    emit_i32_const(&mut self.code, vi as i32);
                    self.code.extend_from_slice(&[0x46, 0x04, 0x40]);
                    if fields.is_empty() {
                        emit_i32_const(&mut self.code, 1);
                    } else {
                        for (fi, fty) in fields.iter().enumerate() {
                            let foff = enum_field_offset(name, vi, fi, self.structs, self.enums);
                            self.emit_field_eq(fty, a, b, foff);
                            if fi > 0 {
                                self.code.push(0x71);
                            }
                        }
                    }
                    self.code.extend_from_slice(&[0x0c, 1, 0x0b]);
                }
                emit_i32_const(&mut self.code, 0);
                self.code.extend_from_slice(&[0x0b, 0x05]);
                emit_i32_const(&mut self.code, 0);
                self.code.push(0x0b);
            }
            Type::Option(ok) | Type::Result(ok, _) => {
                let tag = self.alloc_wasm_local(ValType::I32);
                emit_local_get(&mut self.code, a);
                emit_load_op(&mut self.code, 0x2d, 0, 0);
                emit_local_tee(&mut self.code, tag);
                emit_local_get(&mut self.code, b);
                emit_load_op(&mut self.code, 0x2d, 0, 0);
                self.code.extend_from_slice(&[0x46, 0x04, ValType::I32.byte()]);
                emit_local_get(&mut self.code, tag);
                self.code.extend_from_slice(&[0x04, ValType::I32.byte()]);
                self.emit_field_eq(ok, a, b, payload_offset(ok, self.structs, self.enums));
                self.code.push(0x05);
                if let Type::Result(_, err) = ty {
                    self.emit_field_eq(err, a, b, payload_offset(err, self.structs, self.enums));
                } else {
                    emit_i32_const(&mut self.code, 1);
                }
                self.code.extend_from_slice(&[0x0b, 0x05]);
                emit_i32_const(&mut self.code, 0);
                self.code.push(0x0b);
            }
            Type::Simd(kind) => {
                let lane = kind.lane();
                let lane_size = lane.elem_byte_size() as u32;
                for i in 0..kind.lanes() as u32 {
                    self.emit_field_eq(&lane, a, b, i * lane_size);
                    if i > 0 {
                        self.code.push(0x71);
                    }
                }
            }
            _ => unreachable!(),
        }
    }

    fn emit_list_eq(&mut self, ty: &Type, elem: &Type) {
        let esz = type_layout(elem, self.structs, self.enums).0;
        let shared = self.runtime.shared_list(ty);
        let la = self.alloc_wasm_local(ValType::I64);
        let lb = self.alloc_wasm_local(ValType::I64);
        let len_a = self.alloc_wasm_local(ValType::I32);
        let len_b = self.alloc_wasm_local(ValType::I32);
        let pa = self.alloc_wasm_local(ValType::I32);
        let pb = self.alloc_wasm_local(ValType::I32);
        let idx = self.alloc_wasm_local(ValType::I32);
        let ea = self.alloc_wasm_local(ValType::I32);
        let eb = self.alloc_wasm_local(ValType::I32);
        emit_local_set(&mut self.code, lb);
        emit_local_set(&mut self.code, la);
        self.code.extend_from_slice(&[0x02, ValType::I32.byte()]);
        emit_local_get(&mut self.code, la);
        emit_local_get(&mut self.code, lb);
        self.code.push(0x51);
        self.code.extend_from_slice(&[0x04, 0x40]);
        emit_i32_const(&mut self.code, 1);
        self.code.extend_from_slice(&[0x0c, 1, 0x0b]);
        for (val, len, ptr) in [(la, len_a, pa), (lb, len_b, pb)] {
            if shared {
                emit_local_get(&mut self.code, val);
                self.code.push(0xa7);
                emit_local_tee(&mut self.code, ptr);
                self.code.push(0x45);
                self.code.extend_from_slice(&[0x04, 0x40]);
                emit_i32_const(&mut self.code, 0);
                emit_local_set(&mut self.code, len);
                emit_i32_const(&mut self.code, 0);
                emit_local_set(&mut self.code, ptr);
                self.code.push(0x05);
                emit_local_get(&mut self.code, ptr);
                emit_load_op(&mut self.code, 0x28, 2, 0);
                if esz > 1 {
                    emit_i32_const(&mut self.code, esz as i32);
                    self.code.push(0x6e);
                }
                emit_local_set(&mut self.code, len);
                emit_local_get(&mut self.code, ptr);
                emit_load_op(&mut self.code, 0x28, 2, 8);
                emit_local_set(&mut self.code, ptr);
                self.code.push(0x0b);
            } else {
                emit_local_get(&mut self.code, val);
                self.code.push(0xa7);
                emit_local_set(&mut self.code, ptr);
                emit_local_get(&mut self.code, val);
                emit_i64_const(&mut self.code, 32);
                self.code.push(0x88);
                self.code.push(0xa7);
                emit_local_set(&mut self.code, len);
            }
        }
        emit_local_get(&mut self.code, len_a);
        emit_local_get(&mut self.code, len_b);
        self.code.push(0x47);
        self.code.extend_from_slice(&[0x04, 0x40]);
        emit_i32_const(&mut self.code, 0);
        self.code.extend_from_slice(&[0x0c, 1, 0x0b]);
        emit_i32_const(&mut self.code, 0);
        emit_local_set(&mut self.code, idx);
        self.code.extend_from_slice(&[0x02, 0x40, 0x03, 0x40]);
        emit_local_get(&mut self.code, idx);
        emit_local_get(&mut self.code, len_a);
        self.code.push(0x4e);
        self.code.extend_from_slice(&[0x0d, 1]);
        emit_local_get(&mut self.code, pa);
        emit_local_get(&mut self.code, idx);
        emit_scale_by(&mut self.code, esz);
        self.code.push(0x6a);
        emit_local_set(&mut self.code, ea);
        emit_local_get(&mut self.code, pb);
        emit_local_get(&mut self.code, idx);
        emit_scale_by(&mut self.code, esz);
        self.code.push(0x6a);
        emit_local_set(&mut self.code, eb);
        if is_mem_type(elem, self.enums) {
            self.emit_mem_eq(elem, ea, eb);
        } else {
            emit_local_get(&mut self.code, ea);
            emit_load_scalar_at(&mut self.code, elem, 0);
            emit_local_get(&mut self.code, eb);
            emit_load_scalar_at(&mut self.code, elem, 0);
            self.emit_scalar_eq(elem, false);
        }
        self.code.push(0x45);
        self.code.extend_from_slice(&[0x04, 0x40]);
        emit_i32_const(&mut self.code, 0);
        self.code.extend_from_slice(&[0x0c, 3, 0x0b]);
        emit_local_get(&mut self.code, idx);
        emit_i32_const(&mut self.code, 1);
        self.code.push(0x6a);
        emit_local_set(&mut self.code, idx);
        self.code.extend_from_slice(&[0x0c, 0, 0x0b, 0x0b]);
        emit_i32_const(&mut self.code, 1);
        self.code.push(0x0b);
    }

    fn emit_scalar_eq(&mut self, ty: &Type, negate: bool) {
        if let Type::List(elem) = ty {
            self.emit_list_eq(ty, elem);
            if negate {
                self.code.push(0x45);
            }
            return;
        }
        if let Type::Set(k) = ty {
            emit_i64_const(&mut self.code, collections::key_kind(k));
            self.library_call("set_equal");
            if negate {
                self.code.push(0x45);
            }
            return;
        }
        if let Type::Table(elem) = ty {
            emit_call(&mut self.code, self.runtime.request(Helper::TableEq((**elem).clone())));
            if negate {
                self.code.push(0x45);
            }
            return;
        }
        if *ty == Type::Str || ty.is_view() {
            self.library_call("text_equal");
            if negate {
                self.code.push(0x45);
            }
            return;
        }
        let op = match scalar_val_type(ty) {
            ValType::I32 => if negate { 0x47 } else { 0x46 },
            ValType::I64 => if negate { 0x52 } else { 0x51 },
            ValType::F32 => if negate { 0x5c } else { 0x5b },
            ValType::F64 => if negate { 0x62 } else { 0x61 },
        };
        self.code.push(op);
    }

    fn emit_field_init(&mut self, value: &MirExpr, base: u32, offset: u32) {
        if is_mem_type(&value.ty, self.enums) {
            let dst = self.field_ptr(base, offset);
            self.emit_expr_into_mem(value, dst);
        } else {
            emit_local_get(&mut self.code, base);
            self.emit_expr(value);
            emit_store_scalar_at(&mut self.code, &value.ty, offset);
        }
    }

    fn emit_expr_into_mem(&mut self, expr: &MirExpr, dst_ptr: u32) {
        match &expr.kind {
            MirExprKind::Construct { struct_name, fields } => {
                for (i, field) in fields.iter().enumerate() {
                    self.emit_field_init(field, dst_ptr, struct_field_offset(struct_name, i, self.structs, self.enums));
                }
            }
            MirExprKind::ConstructEnum { variant_idx, fields, .. } => {
                let Type::Enum(ename) = &expr.ty else { panic!("expected enum type") };
                emit_local_get(&mut self.code, dst_ptr);
                emit_i32_const(&mut self.code, *variant_idx as i32);
                emit_store_op(&mut self.code, 0x36, 2, 0);
                for (i, field) in fields.iter().enumerate() {
                    let foff = enum_field_offset(ename, *variant_idx, i, self.structs, self.enums);
                    self.emit_field_init(field, dst_ptr, foff);
                }
            }
            MirExprKind::ConstructWrapper { kind, payload } => {
                if let Some(value) = payload {
                    emit_local_get(&mut self.code, dst_ptr);
                    emit_i32_const(&mut self.code, i32::from(*kind != WrapperKind::Err));
                    emit_store_op(&mut self.code, 0x3a, 0, 0);
                    self.emit_field_init(value, dst_ptr, payload_offset(&value.ty, self.structs, self.enums));
                } else if *kind == WrapperKind::Ok {
                    emit_zero_const(&mut self.code, dst_ptr, type_layout(&expr.ty, self.structs, self.enums).0);
                    emit_local_get(&mut self.code, dst_ptr);
                    emit_i32_const(&mut self.code, 1);
                    emit_store_op(&mut self.code, 0x3a, 0, 0);
                } else {
                    emit_zero_const(&mut self.code, dst_ptr, type_layout(&expr.ty, self.structs, self.enums).0);
                }
            }
            MirExprKind::Zero => {
                emit_zero_const(&mut self.code, dst_ptr, type_layout(&expr.ty, self.structs, self.enums).0);
            }
            MirExprKind::If { cond, then_expr, else_expr } => {
                self.emit_expr(cond);
                self.code.extend_from_slice(&[0x04, 0x40]);
                self.ctrl_depth += 1;
                self.emit_field_init(then_expr, dst_ptr, 0);
                self.code.push(0x05);
                self.emit_field_init(else_expr, dst_ptr, 0);
                self.code.push(0x0b);
                self.ctrl_depth -= 1;
            }
            MirExprKind::Call { func, args } => {
                self.emit_call_expr(func, args, Some(dst_ptr));
            }
            MirExprKind::PoolInsert { pool, val } => {
                let Type::Pool(elem) = &pool.ty else { panic!("expected pool") };
                let helper = &self.pool_helpers[&crate::mono::mangle_type(elem)];
                self.emit_expr(pool);
                self.emit_expr(val);
                emit_local_get(&mut self.code, dst_ptr);
                emit_call(&mut self.code, helper.insert_fn);
            }
            MirExprKind::PoolGet { pool, id } => {
                let Type::Pool(elem) = &pool.ty else { panic!("expected pool") };
                let helper = &self.pool_helpers[&crate::mono::mangle_type(elem)];
                self.emit_expr(pool);
                self.emit_expr(id);
                emit_local_get(&mut self.code, dst_ptr);
                emit_call(&mut self.code, helper.get_fn);
            }
            MirExprKind::PoolRemove { pool, id } => {
                let Type::Pool(elem) = &pool.ty else { panic!("expected pool") };
                let helper = &self.pool_helpers[&crate::mono::mangle_type(elem)];
                self.emit_expr(pool);
                self.emit_expr(id);
                emit_local_get(&mut self.code, dst_ptr);
                emit_call(&mut self.code, helper.remove_fn);
            }
            _ => self.emit_mem_assignment(expr, dst_ptr),
        }
    }

    fn frame_pointer(&mut self, ty: &Type) -> u32 {
        let (sz, al) = type_layout(ty, self.structs, self.enums);
        let off = self.alloc_frame_slot(sz, al);
        let ptr = self.alloc_wasm_local(ValType::I32);
        self.emit_frame_addr(off);
        emit_local_set(&mut self.code, ptr);
        ptr
    }

    fn emit_mem_assignment(&mut self, expr: &MirExpr, dst: u32) {
        let src = self.alloc_wasm_local(ValType::I32);
        self.emit_expr(expr);
        emit_local_set(&mut self.code, src);
        emit_memcpy_const(&mut self.code, dst, src, type_layout(&expr.ty, self.structs, self.enums).0);
    }

    fn emit_value_arg(&mut self, expr: &MirExpr) {
        if is_mem_type(&expr.ty, self.enums) && matches!(expr.kind,
            MirExprKind::Local(_) | MirExprKind::SliceGet { .. } | MirExprKind::FieldGet { .. } | MirExprKind::Try { .. }
        ) {
            let ptr = self.frame_pointer(&expr.ty);
            self.emit_mem_assignment(expr, ptr);
            emit_local_get(&mut self.code, ptr);
        } else {
            self.emit_expr(expr);
        }
    }

    fn emit_call_expr(&mut self, func: &str, args: &[MirCallArg], sret_dst: Option<u32>) {
        if self.internal {
            for a in args {
                self.emit_expr(&a.expr);
            }
            self.library_call(func);
            return;
        }
        let callee = self.func_map[func];
        let mut copybacks = Vec::new();
        let mut saved = Vec::new();
        if crate::mir_opt::stage_call_values(args) {
            for arg in args.iter().filter(|a| a.mut_place.is_none()) {
                let slot = self.alloc_wasm_local(scalar_val_type(&arg.expr.ty));
                self.emit_value_arg(&arg.expr);
                emit_local_set(&mut self.code, slot);
                saved.push(slot);
            }
        }
        let mut saved = saved.into_iter();
        for (p, a) in callee.params.iter().zip(args) {
            if let Some(place) = &a.mut_place {
                if is_mem_type(&p.ty, self.enums) || self.reassigned_mut_scalars.contains(&(callee.name.clone(), p.local)) {
                    if let MirPlace::Local(lid) = place {
                        if let LocalLoc::WasmLocal(wl) = self.local_slots[*lid] {
                            let ptr = self.frame_pointer(&p.ty);
                            emit_local_get(&mut self.code, ptr);
                            emit_local_get(&mut self.code, wl);
                            emit_store_scalar_at(&mut self.code, &p.ty, 0);
                            emit_local_get(&mut self.code, ptr);
                            copybacks.push((ptr, wl, &p.ty));
                            continue;
                        }
                    }
                    self.emit_place_addr(place);
                } else {
                    self.emit_expr(&a.expr);
                }
            } else if let Some(slot) = saved.next() {
                emit_local_get(&mut self.code, slot);
            } else {
                self.emit_value_arg(&a.expr);
            }
        }
        let mut result_ptr = None;
        if is_mem_type(&callee.ret, self.enums) {
            let ptr = sret_dst.unwrap_or_else(|| self.frame_pointer(&callee.ret));
            emit_local_get(&mut self.code, ptr);
            result_ptr = Some(ptr);
        }
        emit_call(&mut self.code, self.func_indices[func]);
        for (ptr, wl, ty) in copybacks {
            emit_local_get(&mut self.code, ptr);
            emit_load_scalar_at(&mut self.code, ty, 0);
            emit_local_set(&mut self.code, wl);
        }
        if let (None, Some(ptr)) = (sret_dst, result_ptr) {
            emit_local_get(&mut self.code, ptr);
        }
    }

    fn emit_float_to_int(&mut self, src: ValType, to: &Type) {
        let value = self.alloc_wasm_local(ValType::F64);
        let dest = scalar_val_type(to);
        let (lo, hi) = to.int_bounds().unwrap();
        let c = &mut self.code;
        if src == ValType::F32 {
            c.push(0xbb);
        }
        emit_local_set(c, value);
        emit_local_get(c, value);
        emit_local_get(c, value);
        c.extend_from_slice(&[0x62, 0x04, dest.byte()]);
        let constant = |c: &mut Vec<u8>, n: i128| {
            if dest == ValType::I64 {
                emit_i64_const(c, n as i64);
            } else {
                emit_i32_const(c, n as i32);
            }
        };
        constant(c, 0);
        c.push(0x05);
        for (limit, op) in [(lo, 0x65), (hi, 0x66)] {
            emit_local_get(c, value);
            emit_f64_const(c, limit as f64);
            c.extend_from_slice(&[op, 0x04, dest.byte()]);
            constant(c, limit);
            c.push(0x05);
        }
        emit_local_get(c, value);
        let trunc = if dest == ValType::I64 { 0xb0 } else { 0xaa };
        c.push(trunc + u8::from(is_unsigned_int(to)));
        c.extend_from_slice(&[0x0b, 0x0b, 0x0b]);
    }

    fn emit_widened_i32(&mut self, op: BinOp, lhs: &MirExpr, rhs: &MirExpr) {
        let extend = if lhs.ty == Type::U32 { 0xad } else { 0xac };
        self.emit_expr(lhs);
        self.code.push(extend);
        self.emit_expr(rhs);
        self.code.push(extend);
        self.code.push(arithmetic_opcode(op, true));
        let result = self.wide_result.unwrap_or_else(|| {
            let slot = self.alloc_wasm_local(ValType::I64);
            self.wide_result = Some(slot);
            slot
        });
        let c = &mut self.code;
        emit_local_tee(c, result);
        c.extend_from_slice(&[0xa7, extend]);
        emit_local_get(c, result);
        c.push(0x52);
        emit_trap_if(c);
        emit_local_get(c, result);
        c.push(0xa7);
    }

    fn emit_integer_op(&mut self, ty: &Type, op: BinOp, check: Check) {
        let wide = matches!(ty, Type::I64 | Type::U64);
        match op {
            BinOp::BitAnd => self.code.push(if wide { 0x83 } else { 0x71 }),
            BinOp::BitOr => self.code.push(if wide { 0x84 } else { 0x72 }),
            BinOp::BitXor => self.code.push(if wide { 0x85 } else { 0x73 }),
            BinOp::Shl | BinOp::Shr => {
                let index = self.runtime.request(Helper::Integer(ty.clone(), op));
                emit_call(&mut self.code, index);
            }
            BinOp::Div if is_unsigned_int(ty) => self.code.push(if wide { 0x80 } else { 0x6e }),
            BinOp::Div if check == Check::Proven || matches!(ty, Type::I32 | Type::I64) => {
                self.code.push(if wide { 0x7f } else { 0x6d });
            }
            BinOp::Mod if is_unsigned_int(ty) => self.code.push(if wide { 0x82 } else { 0x70 }),
            BinOp::Mod if check == Check::Proven => self.code.push(if wide { 0x81 } else { 0x6f }),
            _ if check == Check::Proven => self.code.push(arithmetic_opcode(op, wide)),
            _ => {
                let index = self.runtime.request(Helper::Integer(ty.clone(), op));
                emit_call(&mut self.code, index);
            }
        }
    }

    fn emit_arena_restore(&mut self, pos: u32) {
        emit_local_get(&mut self.code, pos);
        emit_global_set(&mut self.code, G_ARENA);
    }

    fn emit_integer_as_i64(&mut self, expr: &MirExpr) {
        self.emit_expr(expr);
        if scalar_val_type(&expr.ty) == ValType::I32 {
            self.code.push(if is_unsigned_int(&expr.ty) { 0xad } else { 0xac });
        }
    }

    fn emit_slice_addr(&mut self, slice: &MirExpr, idx: &MirExpr, elem_ty: &Type, check: Check) {
        self.emit_expr(slice);
        if self.runtime.shared_list(&slice.ty) || matches!(slice.ty, Type::Table(_)) {
            self.emit_integer_as_i64(idx);
            emit_i64_const(&mut self.code, type_layout(elem_ty, self.structs, self.enums).0 as i64);
            self.library_call("list_at");
            self.code.push(0xa7);
            return;
        }
        if check == Check::Proven && !slice.ty.is_view() {
            self.code.push(0xa7);
            self.emit_expr(idx);
            if scalar_val_type(&idx.ty) == ValType::I64 {
                self.code.push(0xa7);
            }
        } else {
            let packed = self.alloc_wasm_local(ValType::I64);
            let index = self.alloc_wasm_local(ValType::I64);
            emit_local_set(&mut self.code, packed);
            self.emit_integer_as_i64(idx);
            emit_local_tee(&mut self.code, index);
            emit_local_get(&mut self.code, packed);
            emit_i64_const(&mut self.code, 32);
            self.code.push(0x88);
            self.code.push(0x5a);
            emit_trap_if(&mut self.code);
            emit_local_get(&mut self.code, packed);
            self.code.push(0xa7);
            emit_local_get(&mut self.code, index);
            self.code.push(0xa7);
        }
        emit_scale_by(&mut self.code, type_layout(elem_ty, self.structs, self.enums).0);
        self.code.push(0x6a);
    }

    fn emit_expr(&mut self, expr: &MirExpr) {
        self.emit_raw_expr(expr);
        if expr.is_void_call() {
            emit_i32_const(&mut self.code, 0);
        }
    }

    fn emit_discarded(&mut self, expr: &MirExpr) {
        self.emit_raw_expr(expr);
        if !expr.is_void_call() {
            self.code.push(0x1a);
        }
    }

    fn emit_raw_expr(&mut self, expr: &MirExpr) {
        match &expr.kind {
            MirExprKind::ConstInt(n) => {
                match scalar_val_type(&expr.ty) {
                    ValType::I32 => emit_i32_const(&mut self.code, *n as i32),
                    ValType::I64 => emit_i64_const(&mut self.code, *n as i64),
                    _ => emit_i64_const(&mut self.code, *n as i64),
                }
            }
            MirExprKind::ConstFloat(x) => {
                if expr.ty == Type::F32 {
                    emit_f32_const(&mut self.code, *x as f32);
                } else {
                    emit_f64_const(&mut self.code, *x);
                }
            }
            MirExprKind::ConstBool(b) => emit_i32_const(&mut self.code, i32::from(*b)),
            MirExprKind::Zero => {
                if is_mem_type(&expr.ty, self.enums) {
                    let dst = self.frame_pointer(&expr.ty);
                    emit_zero_const(&mut self.code, dst, type_layout(&expr.ty, self.structs, self.enums).0);
                    emit_local_get(&mut self.code, dst);
                } else {
                    match scalar_val_type(&expr.ty) {
                        ValType::I32 => emit_i32_const(&mut self.code, 0),
                        ValType::I64 => emit_i64_const(&mut self.code, 0),
                        ValType::F32 => emit_f32_const(&mut self.code, 0.0),
                        ValType::F64 => emit_f64_const(&mut self.code, 0.0),
                    }
                }
            }
            MirExprKind::ConstructEnum { variant_idx, .. } => {
                if is_mem_type(&expr.ty, self.enums) {
                    let dst = self.frame_pointer(&expr.ty);
                    self.emit_expr_into_mem(expr, dst);
                    emit_local_get(&mut self.code, dst);
                } else {
                    emit_i32_const(&mut self.code, *variant_idx as i32);
                }
            }
            MirExprKind::ConstStr(s) => self.runtime.literal(&mut self.code, s),
            MirExprKind::Interp(parts) => self.emit_text(parts, false),
            MirExprKind::MapLit(entries) => self.emit_map_literal(entries),
            MirExprKind::ListLit(items) => self.emit_list_literal(&expr.ty, items),
            MirExprKind::Local(id) => match self.local_slots[*id] {
                LocalLoc::WasmLocal(wl) => emit_local_get(&mut self.code, wl),
                LocalLoc::WasmPtrParam(wl) => {
                    if is_mem_type(&self.func.locals[*id].ty, self.enums) {
                        emit_local_get(&mut self.code, wl);
                    } else {
                        emit_local_get(&mut self.code, wl);
                        emit_load_scalar_at(&mut self.code, &self.func.locals[*id].ty, 0);
                    }
                }
                LocalLoc::FrameSlot(off) => self.emit_frame_addr(off),
            },
            MirExprKind::FieldGet { base, field_idx, .. } => {
                let base_ty = match &base.ty {
                    Type::ArenaRef(inner) => inner.as_ref(),
                    ty => ty,
                };
                let Type::Struct(sname) = base_ty else { panic!("field get on non-struct") };
                let foff = struct_field_offset(sname, *field_idx, self.structs, self.enums);
                self.emit_expr(base);
                if is_mem_type(&expr.ty, self.enums) {
                    if foff > 0 {
                        emit_i32_const(&mut self.code, foff as i32);
                        self.code.push(0x6a);
                    }
                } else {
                    emit_load_scalar_at(&mut self.code, &expr.ty, foff);
                }
            }
            MirExprKind::SliceAlloc { len, init, elem_ty } => {
                let (esz, eal) = type_layout(elem_ty, self.structs, self.enums);
                let len64_l = self.alloc_wasm_local(ValType::I64);
                let n_l = self.alloc_wasm_local(ValType::I32);
                let bytes_l = self.alloc_wasm_local(ValType::I32);
                let ptr_l = self.alloc_wasm_local(ValType::I32);
                let cur_l = self.alloc_wasm_local(ValType::I32);
                let end_l = self.alloc_wasm_local(ValType::I32);
                let elem_vt = scalar_val_type(elem_ty);
                let init_l = self.alloc_wasm_local(elem_vt);

                self.emit_expr(len);
                if scalar_val_type(&len.ty) == ValType::I32 {
                    if is_unsigned_int(&len.ty) {
                        self.code.push(0xad);
                    } else {
                        self.code.push(0xac);
                    }
                }
                emit_local_set(&mut self.code, len64_l);
                self.emit_expr(init);
                emit_local_set(&mut self.code, init_l);

                let max_elems = ((self.max_pages as u64) * 65536 / (esz.max(1) as u64)) as i64;
                emit_local_get(&mut self.code, len64_l);
                emit_i64_const(&mut self.code, 0);
                c_push(&mut self.code, 0x53);
                emit_local_get(&mut self.code, len64_l);
                emit_i64_const(&mut self.code, max_elems);
                c_push(&mut self.code, 0x55);
                c_push(&mut self.code, 0x72);
                emit_oom_if(&mut self.code);

                if self.fuel_enabled {
                    emit_fuel_charge(&mut self.code, len64_l);
                }
                emit_local_get(&mut self.code, len64_l);
                self.code.push(0xa7);
                emit_local_tee(&mut self.code, n_l);
                emit_scale_by(&mut self.code, esz);
                emit_local_tee(&mut self.code, bytes_l);
                emit_i32_const(&mut self.code, eal as i32);
                emit_call(&mut self.code, self.arena_alloc_fn.unwrap());
                emit_local_tee(&mut self.code, ptr_l);
                emit_local_tee(&mut self.code, cur_l);
                emit_local_get(&mut self.code, bytes_l);
                self.code.push(0x6a);
                emit_local_set(&mut self.code, end_l);

                self.code.push(0x02);
                self.code.push(0x40);
                self.code.push(0x03);
                self.code.push(0x40);
                emit_local_get(&mut self.code, cur_l);
                emit_local_get(&mut self.code, end_l);
                self.code.push(0x4f);
                self.code.push(0x0d);
                write_u32(&mut self.code, 1);
                if is_mem_type(elem_ty, self.enums) {
                    emit_memcpy_const(&mut self.code, cur_l, init_l, esz);
                } else {
                    emit_local_get(&mut self.code, cur_l);
                    emit_local_get(&mut self.code, init_l);
                    emit_store_scalar_at(&mut self.code, elem_ty, 0);
                }
                emit_local_get(&mut self.code, cur_l);
                emit_i32_const(&mut self.code, esz as i32);
                self.code.push(0x6a);
                emit_local_set(&mut self.code, cur_l);
                self.code.push(0x0c);
                write_u32(&mut self.code, 0);
                self.code.push(0x0b);
                self.code.push(0x0b);

                emit_local_get(&mut self.code, n_l);
                self.code.push(0xad);
                emit_i64_const(&mut self.code, 32);
                self.code.push(0x86);
                emit_local_get(&mut self.code, ptr_l);
                self.code.push(0xad);
                self.code.push(0x84);
                self.wrap_list(elem_ty, true);
            }
            MirExprKind::SliceLen { slice } => {
                self.emit_expr(slice);
                if matches!(slice.ty, Type::StrBuf | Type::Map(_, _) | Type::Set(_) | Type::Table(_)) || self.runtime.shared_list(&slice.ty) {
                    self.code.push(0xa7);
                    emit_load_op(&mut self.code, 0x29, 3, 0);
                    if let Type::List(elem) | Type::Table(elem) = &slice.ty {
                        emit_i64_const(&mut self.code, type_layout(elem, self.structs, self.enums).0 as i64);
                        self.code.push(0x80);
                    }
                } else {
                    emit_i64_const(&mut self.code, 32);
                    self.code.push(0x88);
                }
            }
            MirExprKind::SliceGet { slice, idx, check } => {
                self.emit_slice_addr(slice, idx, &expr.ty, *check);
                if !is_mem_type(&expr.ty, self.enums) {
                    emit_load_scalar_at(&mut self.code, &expr.ty, 0);
                }
            }
            MirExprKind::PoolNew { cap, elem_ty } => {
                let helper = &self.pool_helpers[&crate::mono::mangle_type(elem_ty)];
                self.emit_expr(cap);
                if scalar_val_type(&cap.ty) == ValType::I32 {
                    if is_unsigned_int(&cap.ty) {
                        self.code.push(0xad);
                    } else {
                        self.code.push(0xac);
                    }
                }
                emit_call(&mut self.code, helper.new_fn);
            }
            MirExprKind::PoolInsert { .. }
            | MirExprKind::PoolGet { .. }
            | MirExprKind::PoolRemove { .. }
            | MirExprKind::Construct { .. }
            | MirExprKind::ConstructWrapper { .. } => {
                let dst = self.frame_pointer(&expr.ty);
                self.emit_expr_into_mem(expr, dst);
                emit_local_get(&mut self.code, dst);
            }
            MirExprKind::PoolSet { pool, id, val } => {
                let Type::Pool(elem) = &pool.ty else { panic!("expected pool") };
                let helper = &self.pool_helpers[&crate::mono::mangle_type(elem)];
                self.emit_expr(pool);
                self.emit_expr(id);
                self.emit_expr(val);
                emit_call(&mut self.code, helper.set_fn);
            }
            MirExprKind::PoolLen { pool } => {
                self.emit_expr(pool);
                emit_load_op(&mut self.code, 0x28, 2, 24);
                self.code.push(0xad);
            }
            MirExprKind::PoolCap { pool } => {
                self.emit_expr(pool);
                emit_load_op(&mut self.code, 0x28, 2, 28);
                self.code.push(0xad);
            }
            MirExprKind::IdIndex { id } => {
                self.emit_expr(id);
                emit_i64_const(&mut self.code, 0xffffffff);
                self.code.push(0x83);
            }
            MirExprKind::IdGen { id } => {
                self.emit_expr(id);
                emit_i64_const(&mut self.code, 32);
                self.code.push(0x88);
            }
            MirExprKind::Try { expr: inner, check, .. } => {
                self.emit_expr(inner);
                if *check != Check::Proven {
                    let opt_ptr = self.alloc_wasm_local(ValType::I32);
                    emit_local_tee(&mut self.code, opt_ptr);
                    emit_load_op(&mut self.code, 0x2d, 0, 0);
                    self.code.push(0x45);
                    self.code.push(0x04);
                    self.code.push(0x40);
                    self.ctrl_depth += 1;
                    let dst = self.sret_local.unwrap();
                    if let Type::Result(_, err) = &inner.ty {
                        emit_memcpy_const(&mut self.code, dst, opt_ptr, tagged_layout(err, self.structs, self.enums).0);
                    } else {
                        emit_zero_const(&mut self.code, dst, type_layout(&self.func.ret, self.structs, self.enums).0);
                    }
                    if let Some(outer_mark) = self.arena_marks.first().copied() {
                        self.emit_arena_restore(outer_mark);
                    }
                    if let Some(saved_sp) = self.saved_sp_local {
                        emit_local_get(&mut self.code, saved_sp);
                        emit_global_set(&mut self.code, G_SP);
                    }
                    self.code.push(0x0f);
                    self.code.push(0x0b);
                    self.ctrl_depth -= 1;
                    emit_local_get(&mut self.code, opt_ptr);
                }
                let inner_ty = &expr.ty;
                let pay_off = payload_offset(inner_ty, self.structs, self.enums);
                if is_mem_type(inner_ty, self.enums) {
                    emit_i32_const(&mut self.code, pay_off as i32);
                    self.code.push(0x6a);
                } else {
                    emit_load_scalar_at(&mut self.code, inner_ty, pay_off);
                }
            }
            MirExprKind::UnaryOp { op, expr: inner } => match op {
                UnOp::Not => {
                    self.emit_expr(inner);
                    self.code.push(0x45);
                }
                UnOp::Neg => match scalar_val_type(&expr.ty) {
                    ValType::I32 => {
                        emit_i32_const(&mut self.code, 0);
                        self.emit_expr(inner);
                        self.emit_integer_op(&expr.ty, BinOp::Sub, Check::Runtime);
                    }
                    ValType::I64 => {
                        emit_i64_const(&mut self.code, 0);
                        self.emit_expr(inner);
                        self.emit_integer_op(&expr.ty, BinOp::Sub, Check::Runtime);
                    }
                    ValType::F32 => {
                        self.emit_expr(inner);
                        self.code.push(0x8c);
                    }
                    ValType::F64 => {
                        self.emit_expr(inner);
                        self.code.push(0x9a);
                    }
                },
            },
            MirExprKind::Cast { expr: inner, to } => {
                self.emit_expr(inner);
                let src_vt = scalar_val_type(&inner.ty);
                let dst_vt = scalar_val_type(to);
                let src_u = is_unsigned_int(&inner.ty);
                match (src_vt, dst_vt) {
                    (ValType::I32, ValType::I32) => emit_narrow_int(&mut self.code, to),
                    (ValType::I32, ValType::I64) => self.code.push(if src_u { 0xad } else { 0xac }),
                    (ValType::I64, ValType::I32) => {
                        self.code.push(0xa7);
                        emit_narrow_int(&mut self.code, to);
                    }
                    (ValType::I64, ValType::I64) => {}
                    (ValType::I32, ValType::F32) => self.code.push(if src_u { 0xb3 } else { 0xb2 }),
                    (ValType::I64, ValType::F32) => self.code.push(if src_u { 0xb5 } else { 0xb4 }),
                    (ValType::I32, ValType::F64) => self.code.push(if src_u { 0xb8 } else { 0xb7 }),
                    (ValType::I64, ValType::F64) => self.code.push(if src_u { 0xba } else { 0xb9 }),
                    (ValType::F32, ValType::F64) => self.code.push(0xbb),
                    (ValType::F64, ValType::F32) => self.code.push(0xb6),
                    (ValType::F32 | ValType::F64, ValType::I32 | ValType::I64) => self.emit_float_to_int(src_vt, to),
                    (ValType::F32, ValType::F32) | (ValType::F64, ValType::F64) => {}
                }
            }
            MirExprKind::BinOp { op: BinOp::And, lhs, rhs, .. } => {
                self.emit_expr(lhs);
                self.code.push(0x04);
                self.code.push(ValType::I32.byte());
                self.ctrl_depth += 1;
                self.emit_expr(rhs);
                self.code.push(0x05);
                emit_i32_const(&mut self.code, 0);
                self.code.push(0x0b);
                self.ctrl_depth -= 1;
            }
            MirExprKind::BinOp { op: BinOp::Or, lhs, rhs, .. } => {
                self.emit_expr(lhs);
                self.code.push(0x04);
                self.code.push(ValType::I32.byte());
                self.ctrl_depth += 1;
                emit_i32_const(&mut self.code, 1);
                self.code.push(0x05);
                self.emit_expr(rhs);
                self.code.push(0x0b);
                self.ctrl_depth -= 1;
            }
            MirExprKind::BinOp { op: BinOp::Implies, lhs, rhs, .. } => {
                self.emit_expr(lhs);
                self.code.push(0x04);
                self.code.push(ValType::I32.byte());
                self.ctrl_depth += 1;
                self.emit_expr(rhs);
                self.code.push(0x05);
                emit_i32_const(&mut self.code, 1);
                self.code.push(0x0b);
                self.ctrl_depth -= 1;
            }
            MirExprKind::BinOp { op, lhs, rhs, .. } if lhs.ty == Type::Str || matches!(lhs.ty, Type::Set(_) | Type::Table(_)) || self.runtime.shared_list(&lhs.ty) => {
                self.emit_expr(lhs);
                self.emit_expr(rhs);
                if *op == BinOp::Add {
                    self.library_call("text_join");
                } else {
                    self.emit_scalar_eq(&lhs.ty, *op == BinOp::Ne);
                }
            }
            MirExprKind::BinOp { op, lhs, rhs, check } => {
                if matches!(op, BinOp::Eq | BinOp::Ne) && (matches!(lhs.ty, Type::List(_)) || lhs.ty.is_view()) {
                    self.emit_expr(lhs);
                    self.emit_expr(rhs);
                    self.emit_scalar_eq(&lhs.ty, *op == BinOp::Ne);
                    return;
                }
                if matches!(op, BinOp::Eq | BinOp::Ne) && is_mem_type(&lhs.ty, self.enums) {
                    let pa = self.alloc_wasm_local(ValType::I32);
                    let pb = self.alloc_wasm_local(ValType::I32);
                    if crate::mir_opt::may_mutate_local(rhs) {
                        self.emit_value_arg(lhs);
                    } else {
                        self.emit_expr(lhs);
                    }
                    emit_local_set(&mut self.code, pa);
                    self.emit_expr(rhs);
                    emit_local_set(&mut self.code, pb);
                    self.emit_mem_eq(&lhs.ty, pa, pb);
                    if *op == BinOp::Ne {
                        self.code.push(0x45);
                    }
                    return;
                }
                if *check == Check::Runtime && matches!(lhs.ty, Type::I32 | Type::U32)
                    && matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul)
                {
                    self.emit_widened_i32(*op, lhs, rhs);
                    return;
                }
                self.emit_expr(lhs);
                self.emit_expr(rhs);
                if lhs.ty.is_int()
                    && matches!(
                        op,
                        BinOp::Add
                            | BinOp::Sub
                            | BinOp::Mul
                            | BinOp::Div
                            | BinOp::Mod
                            | BinOp::BitAnd
                            | BinOp::BitOr
                            | BinOp::BitXor
                            | BinOp::Shl
                            | BinOp::Shr
                    )
                {
                    self.emit_integer_op(&lhs.ty, *op, *check);
                    return;
                }
                let vt = scalar_val_type(&lhs.ty);
                let u = is_unsigned_int(&lhs.ty);
                match (vt, op) {
                    (ValType::I32, BinOp::Eq) => self.code.push(0x46),
                    (ValType::I32, BinOp::Ne) => self.code.push(0x47),
                    (ValType::I32, BinOp::Lt) => self.code.push(if u { 0x49 } else { 0x48 }),
                    (ValType::I32, BinOp::Gt) => self.code.push(if u { 0x4b } else { 0x4a }),
                    (ValType::I32, BinOp::Le) => self.code.push(if u { 0x4d } else { 0x4c }),
                    (ValType::I32, BinOp::Ge) => self.code.push(if u { 0x4f } else { 0x4e }),

                    (ValType::I64, BinOp::Eq) => self.code.push(0x51),
                    (ValType::I64, BinOp::Ne) => self.code.push(0x52),
                    (ValType::I64, BinOp::Lt) => self.code.push(if u { 0x54 } else { 0x53 }),
                    (ValType::I64, BinOp::Gt) => self.code.push(if u { 0x56 } else { 0x55 }),
                    (ValType::I64, BinOp::Le) => self.code.push(if u { 0x58 } else { 0x57 }),
                    (ValType::I64, BinOp::Ge) => self.code.push(if u { 0x5a } else { 0x59 }),

                    (ValType::F32, BinOp::Add) => self.code.push(0x92),
                    (ValType::F32, BinOp::Sub) => self.code.push(0x93),
                    (ValType::F32, BinOp::Mul) => self.code.push(0x94),
                    (ValType::F32, BinOp::Div) => self.code.push(0x95),
                    (ValType::F32, BinOp::Eq) => self.code.push(0x5b),
                    (ValType::F32, BinOp::Ne) => self.code.push(0x5c),
                    (ValType::F32, BinOp::Lt) => self.code.push(0x5d),
                    (ValType::F32, BinOp::Gt) => self.code.push(0x5e),
                    (ValType::F32, BinOp::Le) => self.code.push(0x5f),
                    (ValType::F32, BinOp::Ge) => self.code.push(0x60),

                    (ValType::F64, BinOp::Add) => self.code.push(0xa0),
                    (ValType::F64, BinOp::Sub) => self.code.push(0xa1),
                    (ValType::F64, BinOp::Mul) => self.code.push(0xa2),
                    (ValType::F64, BinOp::Div) => self.code.push(0xa3),
                    (ValType::F64, BinOp::Eq) => self.code.push(0x61),
                    (ValType::F64, BinOp::Ne) => self.code.push(0x62),
                    (ValType::F64, BinOp::Lt) => self.code.push(0x63),
                    (ValType::F64, BinOp::Gt) => self.code.push(0x64),
                    (ValType::F64, BinOp::Le) => self.code.push(0x65),
                    (ValType::F64, BinOp::Ge) => self.code.push(0x66),
                    _ => {}
                }
            }
            MirExprKind::If { cond, then_expr, else_expr } => {
                if is_mem_type(&expr.ty, self.enums) {
                    let dst = self.frame_pointer(&expr.ty);
                    self.emit_expr(cond);
                    self.code.extend_from_slice(&[0x04, 0x40]);
                    self.ctrl_depth += 1;
                    self.emit_field_init(then_expr, dst, 0);
                    self.code.push(0x05);
                    self.emit_field_init(else_expr, dst, 0);
                    self.code.push(0x0b);
                    self.ctrl_depth -= 1;
                    emit_local_get(&mut self.code, dst);
                } else {
                    let vt = scalar_val_type(&expr.ty);
                    self.emit_expr(cond);
                    self.code.extend_from_slice(&[0x04, vt.byte()]);
                    self.ctrl_depth += 1;
                    self.emit_expr(then_expr);
                    self.code.push(0x05);
                    self.emit_expr(else_expr);
                    self.code.push(0x0b);
                    self.ctrl_depth -= 1;
                }
            }
            MirExprKind::Call { func, args } => {
                self.emit_call_expr(func, args, None);
            }
            MirExprKind::Intrinsic { name, args } => match name.as_str() {
                "min" | "max" => {
                    let is_min = name == "min";
                    let vt = scalar_val_type(&expr.ty);
                    let u = is_unsigned_int(&expr.ty);
                    let la = self.alloc_wasm_local(vt);
                    let lb = self.alloc_wasm_local(vt);
                    self.emit_expr(&args[0]);
                    emit_local_set(&mut self.code, la);
                    self.emit_expr(&args[1]);
                    emit_local_set(&mut self.code, lb);
                    let c = &mut self.code;
                    emit_local_get(c, la);
                    emit_local_get(c, lb);
                    if matches!(vt, ValType::F32 | ValType::F64) {
                        let eq = if vt == ValType::F32 { 0x5b } else { 0x61 };
                        let min = if vt == ValType::F32 { 0x96 } else { 0xa4 };
                        c.push(min + u8::from(!is_min));
                        for (test, alt) in [(la, lb), (lb, la)] {
                            emit_local_get(c, alt);
                            emit_local_get(c, test);
                            emit_local_get(c, test);
                            c.extend_from_slice(&[eq, 0x1b]);
                        }
                    } else {
                        emit_local_get(c, la);
                        emit_local_get(c, lb);
                        let cmp = match (vt, is_min, u) {
                            (ValType::I32, true, false) => 0x48,
                            (ValType::I32, true, true) => 0x49,
                            (ValType::I32, false, false) => 0x4a,
                            (ValType::I32, false, true) => 0x4b,
                            (ValType::I64, true, false) => 0x53,
                            (ValType::I64, true, true) => 0x54,
                            (ValType::I64, false, false) => 0x55,
                            _ => 0x56,
                        };
                        c.extend_from_slice(&[cmp, 0x1b]);
                    }
                }
                "clamp" => {
                    let vt = scalar_val_type(&expr.ty);
                    let u = is_unsigned_int(&expr.ty);
                    let la = self.alloc_wasm_local(vt);
                    let lb = self.alloc_wasm_local(vt);
                    let lc = self.alloc_wasm_local(vt);
                    self.emit_expr(&args[0]);
                    emit_local_set(&mut self.code, la);
                    self.emit_expr(&args[1]);
                    emit_local_set(&mut self.code, lb);
                    self.emit_expr(&args[2]);
                    emit_local_set(&mut self.code, lc);
                    let c = &mut self.code;
                    let emit_mm = |c: &mut Vec<u8>, a: u32, b: u32, is_min: bool| {
                        emit_local_get(c, a);
                        emit_local_get(c, b);
                        if matches!(vt, ValType::F32 | ValType::F64) {
                            let eq = if vt == ValType::F32 { 0x5b } else { 0x61 };
                            let min = if vt == ValType::F32 { 0x96 } else { 0xa4 };
                            c.push(min + u8::from(!is_min));
                            for (test, alt) in [(a, b), (b, a)] {
                                emit_local_get(c, alt);
                                emit_local_get(c, test);
                                emit_local_get(c, test);
                                c.extend_from_slice(&[eq, 0x1b]);
                            }
                        } else {
                            emit_local_get(c, a);
                            emit_local_get(c, b);
                            let cmp = match (vt, is_min, u) {
                                (ValType::I32, true, false) => 0x48,
                                (ValType::I32, true, true) => 0x49,
                                (ValType::I32, false, false) => 0x4a,
                                (ValType::I32, false, true) => 0x4b,
                                (ValType::I64, true, false) => 0x53,
                                (ValType::I64, true, true) => 0x54,
                                (ValType::I64, false, false) => 0x55,
                                _ => 0x56,
                            };
                            c.extend_from_slice(&[cmp, 0x1b]);
                        }
                    };
                    emit_mm(c, la, lb, false);
                    emit_local_set(c, la);
                    emit_mm(c, la, lc, true);
                }
                "wrapping_add" | "wrapping_sub" | "wrapping_mul" => {
                    self.emit_expr(&args[0]);
                    self.emit_expr(&args[1]);
                    let wide = scalar_val_type(&expr.ty) == ValType::I64;
                    let op = match (name.as_str(), wide) {
                        ("wrapping_add", false) => 0x6a,
                        ("wrapping_sub", false) => 0x6b,
                        ("wrapping_mul", false) => 0x6c,
                        ("wrapping_add", true) => 0x7c,
                        ("wrapping_sub", true) => 0x7d,
                        _ => 0x7e,
                    };
                    self.code.push(op);
                    if expr.ty == Type::U8 {
                        emit_narrow_int(&mut self.code, &expr.ty);
                    }
                }
                "sin" => {
                    self.emit_expr(&args[0]);
                    self.library_call("math_sin");
                }
                "cos" => {
                    self.emit_expr(&args[0]);
                    self.library_call("math_cos");
                }
                "sqrt" => {
                    self.emit_expr(&args[0]);
                    if expr.ty == Type::F32 {
                        self.code.push(0x91);
                    } else {
                        self.code.push(0x9f);
                    }
                }
                "abs" => {
                    let vt = scalar_val_type(&expr.ty);
                    match vt {
                        ValType::F32 => {
                            self.emit_expr(&args[0]);
                            self.code.push(0x8b);
                        }
                        ValType::F64 => {
                            self.emit_expr(&args[0]);
                            self.code.push(0x99);
                        }
                        ValType::I32 | ValType::I64 => {
                            let x = self.alloc_wasm_local(vt);
                            self.emit_expr(&args[0]);
                            emit_local_tee(&mut self.code, x);
                            if vt == ValType::I32 {
                                emit_i32_const(&mut self.code, 0);
                                self.code.push(0x48);
                            } else {
                                emit_i64_const(&mut self.code, 0);
                                self.code.push(0x53);
                            }
                            self.code.extend_from_slice(&[0x04, vt.byte()]);
                            if vt == ValType::I32 {
                                emit_i32_const(&mut self.code, 0);
                            } else {
                                emit_i64_const(&mut self.code, 0);
                            }
                            emit_local_get(&mut self.code, x);
                            self.emit_integer_op(&expr.ty, BinOp::Sub, Check::Runtime);
                            self.code.push(0x05);
                            emit_local_get(&mut self.code, x);
                            self.code.push(0x0b);
                        }
                    }
                }
                "black_box" => {
                    emit_i32_const(&mut self.code, 0);
                    self.emit_expr(&args[0]);
                    emit_store_scalar_at(&mut self.code, &expr.ty, 0);
                    emit_i32_const(&mut self.code, 0);
                    emit_load_scalar_at(&mut self.code, &expr.ty, 0);
                }
                "consume" => {
                    for a in args {
                        self.emit_discarded(a);
                    }
                }
                "is_some" | "is_ok" => {
                    self.emit_expr(&args[0]);
                    emit_load_op(&mut self.code, 0x2d, 0, 0);
                }
                "is_none" | "is_err" => {
                    self.emit_expr(&args[0]);
                    emit_load_op(&mut self.code, 0x2d, 0, 0);
                    self.code.push(0x45);
                }
                #[cfg(test)]
                "now_ms" | "advance_clock" | "print" | "captured_output" | "host_log" if self.providers => {
                    self.emit_test_op(name, args);
                }
                "host_log" => {
                    self.emit_expr(&args[0]);
                    emit_call(&mut self.code, self.host_log_fn.unwrap());
                }
                "print" => {
                    self.emit_text(args, true);
                    emit_i64_const(&mut self.code, 0);
                    emit_call(&mut self.code, self.print_fn.unwrap());
                    emit_trap_if(&mut self.code);
                }
                _ if self.internal => self.emit_primitive(name, args),
                "arena_object" => self.emit_arena_object(&args[0]),
                "arena_list" => self.emit_arena_list(&expr.ty, &args[0]),
                _ if name.starts_with("simd_") => self.emit_simd(name, args, &expr.ty),
                "bytes_view" | "str_view" | "str_as_bytes" => self.emit_span(&args[0], 1),
                _ if name != "view_check" && (name.starts_with("view_") || name.starts_with("text_view_")) => {
                    self.emit_byte_view(name, args, &expr.ty);
                }
                "list_push" => self.emit_list_write(&args[0], None, &args[1]),
                "list_pop" => self.emit_list_pop(&args[0], &expr.ty),
                "list_copy" => {
                    let Type::List(elem) = &expr.ty else { unreachable!() };
                    let size = type_layout(elem, self.structs, self.enums).0 as i64;
                    self.emit_expr(&args[0]);
                    emit_i64_const(&mut self.code, size);
                    emit_i32_const(&mut self.code, i32::from(self.runtime.growing.contains(elem)));
                    self.library_call("rt_list_copy");
                }
                "list_extend" => {
                    self.emit_expr(&args[0]);
                    self.emit_expr(&args[1]);
                    self.library_call("list_extend");
                }
                "fma" => {
                    if expr.ty == Type::F32 {
                        for a in args {
                            self.emit_expr(a);
                            self.code.push(0xbb);
                        }
                        self.library_call("math_fma32");
                        self.code.push(0xb6);
                    } else {
                        for a in args {
                            self.emit_expr(a);
                        }
                        self.library_call("math_fma64");
                    }
                }
                "f32_to_bits" => {
                    self.emit_expr(&args[0]);
                    self.code.push(0xbc);
                }
                "f64_to_bits" => {
                    self.emit_expr(&args[0]);
                    self.code.push(0xbd);
                }
                "f32_from_bits" => {
                    self.emit_expr(&args[0]);
                    self.code.push(0xbe);
                }
                "f64_from_bits" => {
                    self.emit_expr(&args[0]);
                    self.code.push(0xbf);
                }
                "to_le_bytes" => {
                    self.emit_expr(&args[0]);
                    let n = match args[0].ty {
                        Type::U32 | Type::I32 => {
                            self.code.push(0xad);
                            4i64
                        }
                        Type::F32 => {
                            self.code.extend_from_slice(&[0xbc, 0xad]);
                            4i64
                        }
                        Type::F64 => {
                            self.code.push(0xbd);
                            8i64
                        }
                        _ => 8i64,
                    };
                    emit_i64_const(&mut self.code, n);
                    emit_i32_const(&mut self.code, i32::from(self.runtime.growing.contains(&Type::U8)));
                    self.library_call("rt_to_le_bytes");
                }
                "str_parse_f64" => {
                    let dst = self.frame_pointer(&expr.ty);
                    self.emit_expr(&args[0]);
                    emit_local_get(&mut self.code, dst);
                    self.library_call("rt_str_parse_f64");
                    emit_local_get(&mut self.code, dst);
                }
                "list_slice" => {
                    let Type::List(elem) = &expr.ty else { unreachable!() };
                    let size = type_layout(elem, self.structs, self.enums).0 as i64;
                    self.emit_expr(&args[0]);
                    self.emit_expr(&args[1]);
                    self.emit_expr(&args[2]);
                    emit_i64_const(&mut self.code, size);
                    emit_i32_const(&mut self.code, i32::from(self.runtime.growing.contains(elem)));
                    self.library_call("rt_list_slice");
                }
                "str_to_bytes" => {
                    self.emit_expr(&args[0]);
                    emit_i32_const(&mut self.code, i32::from(self.runtime.growing.contains(&Type::U8)));
                    self.library_call("rt_str_to_bytes");
                }
                "bytes_to_str" => {
                    let dst = self.frame_pointer(&expr.ty);
                    self.emit_expr(&args[0]);
                    emit_i32_const(&mut self.code, i32::from(self.runtime.growing.contains(&Type::U8)));
                    emit_local_get(&mut self.code, dst);
                    self.library_call("rt_bytes_to_str");
                    emit_local_get(&mut self.code, dst);
                }
                "idx_raw" => self.emit_expr(&args[0]),
                "view_check" => self.emit_view_check(args),
                _ if name.starts_with("map_") => self.emit_map_op(name, args, &expr.ty),
                _ if name.starts_with("set_") => self.emit_set_op(name, args, &expr.ty),
                _ if name.starts_with("table_") => self.emit_table_op(name, args, &expr.ty),
                _ if name.starts_with("json_") => self.emit_json_op(name, args, &expr.ty),
                "sha256_bytes" | "sha256_hex" | "hmac_sha256" | "hmac_sha256_hex" | "const_time_eq"
                | "ed25519_public_key" | "ed25519_sign" | "ed25519_verify"
                | "hex_encode" | "hex_decode" | "base64_encode" | "base64_decode"
                | "base64url_encode" | "base64url_decode" | "url_encode" | "url_decode" => {
                    self.emit_crypto_op(name, args, &expr.ty)
                }
                _ => match Command::lookup(name) {
                    Some(op) => self.emit_command(op, args),
                    None => self.emit_text_op(name, args),
                },
            },
            _ => unreachable!(),
        }
    }

    fn emit_stmts(&mut self, stmts: &[MirStmt]) {
        for s in stmts {
            match s {
                MirStmt::Assign { dst, expr, is_decl } => {
                    let lty = self.func.locals[*dst].ty.clone();
                    if is_mem_type(&lty, self.enums) {
                        let dst_ptr = self.alloc_wasm_local(ValType::I32);
                        self.emit_local_addr(*dst);
                        emit_local_set(&mut self.code, dst_ptr);
                        if *is_decl {
                            self.emit_expr_into_mem(expr, dst_ptr);
                        } else {
                            self.emit_mem_assignment(expr, dst_ptr);
                        }
                    } else {
                        match self.local_slots[*dst] {
                            LocalLoc::WasmLocal(wl) => {
                                self.emit_expr(expr);
                                emit_local_set(&mut self.code, wl);
                            }
                            LocalLoc::WasmPtrParam(wl) => {
                                emit_local_get(&mut self.code, wl);
                                self.emit_expr(expr);
                                emit_store_scalar_at(&mut self.code, &lty, 0);
                            }
                            LocalLoc::FrameSlot(off) => {
                                self.emit_frame_addr(off);
                                self.emit_expr(expr);
                                emit_store_scalar_at(&mut self.code, &lty, 0);
                            }
                        }
                    }
                }
                MirStmt::PlaceSet { place, val } => {
                    let saved = self.alloc_wasm_local(scalar_val_type(&val.ty));
                    self.emit_expr(val);
                    emit_local_set(&mut self.code, saved);
                    let fty = self.emit_place_addr(place);
                    if is_mem_type(&fty, self.enums) {
                        let dst_ptr = self.alloc_wasm_local(ValType::I32);
                        emit_local_set(&mut self.code, dst_ptr);
                        emit_memcpy_const(&mut self.code, dst_ptr, saved, type_layout(&fty, self.structs, self.enums).0);
                    } else {
                        emit_local_get(&mut self.code, saved);
                        emit_store_scalar_at(&mut self.code, &fty, 0);
                    }
                }
                MirStmt::SliceSet { slice, idx, val, check } => {
                    if self.runtime.shared_list(&slice.ty) || matches!(slice.ty, Type::Table(_)) {
                        self.emit_list_write(slice, Some(idx), val);
                        continue;
                    }
                    self.emit_slice_addr(slice, idx, &val.ty, *check);
                    if is_mem_type(&val.ty, self.enums) {
                        let dst_ptr = self.alloc_wasm_local(ValType::I32);
                        emit_local_set(&mut self.code, dst_ptr);
                        self.emit_mem_assignment(val, dst_ptr);
                    } else {
                        self.emit_expr(val);
                        emit_store_scalar_at(&mut self.code, &val.ty, 0);
                    }
                }
                MirStmt::If { cond, then_body, else_body } => {
                    self.emit_expr(cond);
                    self.code.push(0x04);
                    self.code.push(0x40);
                    self.ctrl_depth += 1;
                    self.emit_stmts(then_body);
                    if !else_body.is_empty() {
                        self.code.push(0x05);
                        self.emit_stmts(else_body);
                    }
                    self.code.push(0x0b);
                    self.ctrl_depth -= 1;
                }
                MirStmt::While { cond, step, body } => {
                    let mut hoisted = false;
                    if self.fuel_enabled {
                        if let Some((start, stop)) = hoistable_range(cond, step, body, &self.local_slots) {
                            hoisted = true;
                            self.hoisted_loops += 1;
                            let count = self.alloc_wasm_local(ValType::I64);
                            self.emit_expr(cond);
                            self.code.extend_from_slice(&[0x04, 0x40]);
                            self.emit_integer_as_i64(stop);
                            self.emit_integer_as_i64(start);
                            self.code.push(0x7d);
                            emit_local_set(&mut self.code, count);
                            emit_fuel_charge(&mut self.code, count);
                            self.code.push(0x0b);
                        }
                    }

                    self.code.push(0x02);
                    self.code.push(0x40);
                    self.ctrl_depth += 1;
                    let break_depth = self.ctrl_depth;

                    self.code.push(0x03);
                    self.code.push(0x40);
                    self.ctrl_depth += 1;

                    if !matches!(cond.kind, MirExprKind::ConstBool(true)) {
                        self.emit_expr(cond);
                        self.code.push(0x45);
                        self.code.push(0x0d);
                        write_u32(&mut self.code, self.ctrl_depth - break_depth);
                    }

                    self.code.push(0x02);
                    self.code.push(0x40);
                    self.ctrl_depth += 1;
                    let cont_depth = self.ctrl_depth;

                    if self.fuel_enabled && !hoisted {
                        emit_fuel_tick(&mut self.code);
                    }
                    self.loop_stack.push(LoopTarget { break_depth, cont_depth });
                    self.emit_stmts(body);
                    self.loop_stack.pop();

                    self.code.push(0x0b);
                    self.ctrl_depth -= 1;

                    self.emit_stmts(step);
                    self.code.push(0x0c);
                    write_u32(&mut self.code, 0);

                    self.code.push(0x0b);
                    self.ctrl_depth -= 1;
                    self.code.push(0x0b);
                    self.ctrl_depth -= 1;
                }
                MirStmt::Break { unwind_arenas, .. } => {
                    if *unwind_arenas > 0 && self.arena_marks.len() >= *unwind_arenas {
                        let mark = self.arena_marks[self.arena_marks.len() - *unwind_arenas];
                        self.emit_arena_restore(mark);
                    }
                    let target = self.loop_stack.last().unwrap().break_depth;
                    self.code.push(0x0c);
                    write_u32(&mut self.code, self.ctrl_depth - target);
                }
                MirStmt::Continue { unwind_arenas, .. } => {
                    if *unwind_arenas > 0 && self.arena_marks.len() >= *unwind_arenas {
                        let mark = self.arena_marks[self.arena_marks.len() - *unwind_arenas];
                        self.emit_arena_restore(mark);
                    }
                    let target = self.loop_stack.last().unwrap().cont_depth;
                    self.code.push(0x0c);
                    write_u32(&mut self.code, self.ctrl_depth - target);
                }
                MirStmt::Match { scrutinee, arms } => {
                    let sty = scrutinee.ty.clone();
                    let svt = scalar_val_type(&sty);
                    let scrut_l = self.alloc_wasm_local(svt);
                    self.emit_expr(scrutinee);
                    emit_local_set(&mut self.code, scrut_l);

                    self.code.push(0x02);
                    self.code.push(0x40);
                    self.ctrl_depth += 1;
                    let match_end = self.ctrl_depth;

                    for arm in arms {
                        if matches!(arm.pattern, MirPattern::Wildcard) {
                            self.emit_stmts(&arm.body);
                            break;
                        }
                        emit_local_get(&mut self.code, scrut_l);
                        match &arm.pattern {
                            MirPattern::Int(n) if svt == ValType::I64 => {
                                emit_i64_const(&mut self.code, *n as i64);
                                self.code.push(0x51);
                            }
                            MirPattern::Int(n) => {
                                emit_i32_const(&mut self.code, *n as i32);
                                self.code.push(0x46);
                            }
                            MirPattern::Bool(b) => {
                                if !b {
                                    self.code.push(0x45);
                                }
                            }
                            MirPattern::EnumVariant { variant_idx, .. } => {
                                if is_mem_type(&sty, self.enums) {
                                    emit_load_op(&mut self.code, 0x28, 2, 0);
                                }
                                emit_i32_const(&mut self.code, *variant_idx as i32);
                                self.code.push(0x46);
                            }
                            MirPattern::Ok(_) | MirPattern::Some(_) | MirPattern::Err(_) | MirPattern::None => {
                                emit_load_op(&mut self.code, 0x2d, 0, 0);
                                if matches!(arm.pattern, MirPattern::Err(_) | MirPattern::None) {
                                    self.code.push(0x45);
                                }
                            }
                            MirPattern::Wildcard => unreachable!(),
                        }
                        self.code.extend_from_slice(&[0x04, 0x40]);
                        self.ctrl_depth += 1;
                        if let MirPattern::EnumVariant { variant_idx, binds, .. } = &arm.pattern {
                            if let Type::Enum(ename) = &sty {
                                for (bi, &slot) in binds.iter().enumerate() {
                                    let ty = self.func.locals[slot].ty.clone();
                                    let offset = enum_field_offset(ename, *variant_idx, bi, self.structs, self.enums);
                                    if is_mem_type(&ty, self.enums) {
                                        let dst = self.alloc_wasm_local(ValType::I32);
                                        self.emit_local_addr(slot);
                                        emit_local_set(&mut self.code, dst);
                                        let src = self.field_ptr(scrut_l, offset);
                                        emit_memcpy_const(&mut self.code, dst, src, type_layout(&ty, self.structs, self.enums).0);
                                    } else {
                                        let LocalLoc::WasmLocal(local) = self.local_slots[slot] else { unreachable!() };
                                        emit_local_get(&mut self.code, scrut_l);
                                        emit_load_scalar_at(&mut self.code, &ty, offset);
                                        emit_local_set(&mut self.code, local);
                                    }
                                }
                            }
                        }
                        if let MirPattern::Some(Some(slot)) | MirPattern::Ok(Some(slot)) | MirPattern::Err(Some(slot)) = arm.pattern {
                            let ty = &self.func.locals[slot].ty;
                            let offset = payload_offset(ty, self.structs, self.enums);
                            if is_mem_type(ty, self.enums) {
                                let dst = self.alloc_wasm_local(ValType::I32);
                                self.emit_local_addr(slot);
                                emit_local_set(&mut self.code, dst);
                                let src = self.field_ptr(scrut_l, offset);
                                emit_memcpy_const(&mut self.code, dst, src, type_layout(ty, self.structs, self.enums).0);
                            } else {
                                let LocalLoc::WasmLocal(local) = self.local_slots[slot] else { unreachable!() };
                                emit_local_get(&mut self.code, scrut_l);
                                emit_load_scalar_at(&mut self.code, ty, offset);
                                emit_local_set(&mut self.code, local);
                            }
                        }
                        self.emit_stmts(&arm.body);
                        self.code.push(0x0c);
                        write_u32(&mut self.code, self.ctrl_depth - match_end);
                        self.code.push(0x0b);
                        self.ctrl_depth -= 1;
                    }
                    self.code.push(0x0b);
                    self.ctrl_depth -= 1;
                }
                MirStmt::ArenaScope { body } => {
                    let mark = self.alloc_wasm_local(ValType::I32);
                    emit_global_get(&mut self.code, G_ARENA);
                    emit_local_set(&mut self.code, mark);
                    self.arena_marks.push(mark);
                    self.emit_stmts(body);
                    self.arena_marks.pop();
                    self.emit_arena_restore(mark);
                }
                MirStmt::Assert { cond, .. } => {
                    self.emit_expr(cond);
                    self.code.push(0x45);
                    self.code.push(0x04);
                    self.code.push(0x40);
                    self.code.push(0x00);
                    self.code.push(0x0b);
                }
                MirStmt::Return { val, .. } => {
                    if let Some(e) = val {
                        if is_mem_type(&self.func.ret, self.enums) {
                            let sret = self.sret_local.unwrap();
                            self.emit_expr_into_mem(e, sret);
                            if let Some(outer_mark) = self.arena_marks.first().copied() {
                                self.emit_arena_restore(outer_mark);
                            }
                            if let Some(saved_sp) = self.saved_sp_local {
                                emit_local_get(&mut self.code, saved_sp);
                                emit_global_set(&mut self.code, G_SP);
                            }
                            self.code.push(0x0f);
                        } else {
                            self.emit_expr(e);
                            if let Some(outer_mark) = self.arena_marks.first().copied() {
                                let rvt = scalar_val_type(&self.func.ret);
                                let tmp = self.alloc_wasm_local(rvt);
                                emit_local_set(&mut self.code, tmp);
                                self.emit_arena_restore(outer_mark);
                                if let Some(saved_sp) = self.saved_sp_local {
                                    emit_local_get(&mut self.code, saved_sp);
                                    emit_global_set(&mut self.code, G_SP);
                                }
                                emit_local_get(&mut self.code, tmp);
                            } else if let Some(saved_sp) = self.saved_sp_local {
                                let rvt = scalar_val_type(&self.func.ret);
                                let tmp = self.alloc_wasm_local(rvt);
                                emit_local_set(&mut self.code, tmp);
                                emit_local_get(&mut self.code, saved_sp);
                                emit_global_set(&mut self.code, G_SP);
                                emit_local_get(&mut self.code, tmp);
                            }
                            self.code.push(0x0f);
                        }
                    } else {
                        if let Some(outer_mark) = self.arena_marks.first().copied() {
                            self.emit_arena_restore(outer_mark);
                        }
                        if let Some(saved_sp) = self.saved_sp_local {
                            emit_local_get(&mut self.code, saved_sp);
                            emit_global_set(&mut self.code, G_SP);
                        }
                        self.code.push(0x0f);
                    }
                }
                MirStmt::Expr(e) => self.emit_discarded(e),
                _ => {}
            }
        }
    }
}

fn c_push(buf: &mut Vec<u8>, b: u8) {
    buf.push(b);
}

fn emit_scale_by(c: &mut Vec<u8>, esz: u32) {
    if esz <= 1 {
        return;
    }
    if esz.is_power_of_two() {
        emit_i32_const(c, esz.trailing_zeros() as i32);
        c.push(0x74);
    } else {
        emit_i32_const(c, esz as i32);
        c.push(0x6c);
    }
}

fn emit_wasm_bytes(
    raw_mir: &MirProgram,
    fuel: Option<i64>,
    max_pages: u32,
    only_entry: Option<&str>,
) -> Result<(Vec<u8>, Vec<String>, Vec<String>, usize, usize, u32), String> {
    if raw_mir.uses_systems {
        return Err("[wasm_unsupported] readonly parameters, scoped cleanup and user effect handlers require a native or VM target".into());
    }
    let mut pruned_cow = std::borrow::Cow::Borrowed(raw_mir);
    if raw_mir.funcs.iter().any(|f| f.source_file.as_deref().is_some_and(|s| s.starts_with("std/"))) {
        pruned_cow.to_mut().prune_unused_std();
    }
    let raw_mir = pruned_cow.as_ref();
    for f in &raw_mir.funcs {
        if let Some(cap) = f.needs.iter().find(|c| {
            matches!(c.as_str(), "fs" | "env" | "rand" | "exec" | "proc" | "ffi")
                || (only_entry.is_none() && c.as_str() == "net")
        }) {
            let msg = format!(
                "[wasm_capability_denied] function `{}` requires `needs {{ {cap} }}`, which is forbidden in Wasm32 builds",
                f.name
            );
            return Err(match crate::check::diagnostic_hint("wasm_capability_denied", &msg) {
                Some(hint) => format!("{msg}\n  hint: {hint}"),
                None => msg,
            });
        }
    }
    let opt_mir = raw_mir.for_build(true);
    let mir = opt_mir.as_ref();
    let target = Target::Wasm;
    #[cfg(test)]
    let target = if only_entry.is_some() { Target::WasmTest } else { target };
    let codegen = Codegen::select(mir, target);
    if codegen.eligible.is_empty() {
        let reason = mir.funcs.iter().find(|f| f.name == only_entry.unwrap_or("main"))
            .or_else(|| mir.funcs.first())
            .map(|f| codegen.explain(mir, f)).unwrap_or_default();
        return Err(format!("[wasm_unsupported] no Wasm-eligible functions found in program: {reason}"));
    }
    let required_entry = only_entry.unwrap_or("main");
    if let Some(entry_fn) = mir.funcs.iter().find(|f| f.name == required_entry) {
        if !codegen.eligible.contains(required_entry) {
            return Err(format!("[wasm_unsupported] {}", codegen.explain(mir, entry_fn)));
        }
    }
    let structs = &codegen.structs;
    let enums = &codegen.enums;
    let eligible = &codegen.eligible;
    let func_map: HashMap<&str, &MirFunc> = mir.funcs.iter().map(|f| (f.name.as_str(), f)).collect();
    let reassigned_mut_scalars = compute_reassigned_mut_scalars(mir, eligible, enums);
    let mut growing = mir.growing_elements();
    let (mut features, pool_elems) = scan_features(mir, eligible);
    for elem in &features.bounded_elements {
        if !growing.contains(elem) {
            growing.push(elem.clone());
        }
    }
    features.pool_heap |= !growing.is_empty();
    #[cfg(test)]
    if only_entry.is_some() {
        features.pool_heap |= features.host_log;
        features.print = false;
        features.host_log = false;
    }

    let mut types = TypeRegistry::new();
    let mut defined_funcs: Vec<DefinedFunc> = Vec::new();
    let mut imports = Vec::new();
    let mut import = |module, name, params, results| {
        let index = imports.len() as u32;
        imports.push((module, name, types.intern(FuncSig { params, results })));
        index
    };
    let host_log_fn = features.host_log.then(|| import("env", "host_log", vec![ValType::I64], vec![]));
    let print_fn = features.print.then(|| import("magic.v1", "1", vec![ValType::I64; 2], vec![ValType::I32]));
    let mut command_fns = HashMap::new();
    if only_entry.is_none() {
        for &op in &features.commands {
            let number = match op {
                Command::Eprint => "2",
                Command::ReadStdin => "3",
                Command::Args => "4",
                Command::Exit => "5",
                Command::StdinReadLine => continue,
                _ => unreachable!(),
            };
            command_fns.insert(op, import("magic.v1", number, vec![ValType::I64; 2], vec![ValType::I32]));
        }
    }
    let import_count = imports.len() as u32;

    let arena_alloc_fn = if features.arena {
        let idx = import_count + defined_funcs.len() as u32;
        defined_funcs.push(build_arena_alloc_fn(&mut types));
        Some(idx)
    } else {
        None
    };

    let pool_alloc_fn = if features.pool_heap {
        let idx = import_count + defined_funcs.len() as u32;
        defined_funcs.push(build_pool_alloc_fn(&mut types, max_pages));
        Some(idx)
    } else {
        None
    };

    let mut pool_helpers: HashMap<String, PoolHelperFns> = HashMap::new();
    for elem in &pool_elems {
        let key = crate::mono::mangle_type(elem);
        let helpers = build_pool_helpers_for(
            elem,
            structs,
            enums,
            pool_alloc_fn.unwrap(),
            fuel.is_some(),
            max_pages,
            &mut types,
            &mut defined_funcs,
            import_count,
        );
        pool_helpers.insert(key, helpers);
    }

    let fuel_fns = if fuel.is_some() {
        let set_idx = import_count + defined_funcs.len() as u32;
        let set_ty = types.intern(FuncSig { params: vec![ValType::I64], results: vec![] });
        let mut set_body = Vec::new();
        emit_local_get(&mut set_body, 0);
        emit_i64_const(&mut set_body, 0);
        set_body.push(0x53);
        emit_trap_if(&mut set_body);
        emit_local_get(&mut set_body, 0);
        emit_global_set(&mut set_body, G_FUEL);
        defined_funcs.push(DefinedFunc { type_idx: set_ty, extra_locals: Vec::new(), body: set_body });

        let get_idx = import_count + defined_funcs.len() as u32;
        let get_ty = types.intern(FuncSig { params: vec![], results: vec![ValType::I64] });
        let mut get_body = Vec::new();
        emit_global_get(&mut get_body, G_FUEL);
        defined_funcs.push(DefinedFunc { type_idx: get_ty, extra_locals: Vec::new(), body: get_body });
        Some((set_idx, get_idx))
    } else {
        None
    };

    let eligible_funcs: Vec<&MirFunc> = mir
        .funcs
        .iter()
        .filter(|f| eligible.contains(f.name.as_str()))
        .collect();

    let mut func_indices: HashMap<String, u32> = HashMap::new();
    let user_base_idx = import_count + defined_funcs.len() as u32;
    for (i, f) in eligible_funcs.iter().enumerate() {
        func_indices.insert(f.name.clone(), user_base_idx + i as u32);
    }

    let mut runtime = Runtime::new(user_base_idx + eligible_funcs.len() as u32, growing);
    #[cfg(test)]
    if only_entry.is_some() {
        runtime.data.resize(16, 0);
    }
    let mut library = None;
    let mut exports: Vec<(String, u32)> = Vec::new();
    let mut skipped_non_abi: Vec<String> = Vec::new();
    let mut hoisted_loops = 0usize;

    let mut next = 0;
    while next < eligible_funcs.len() + runtime.helpers.len() {
        let internal = next >= eligible_funcs.len();
        let index = next;
        next += 1;
        let f = if internal {
            match runtime.helpers[index - eligible_funcs.len()].clone() {
                Helper::Integer(ty, op) => {
                    defined_funcs.push(build_checked_integer_fn(&ty, op, &mut types));
                    continue;
                }
                Helper::Display(ty) => {
                    defined_funcs.push(display::build(&ty, structs, enums, &mut runtime, &mut types, fuel.is_some()));
                    continue;
                }
                Helper::TableEq(ty) => {
                    defined_funcs.push(collections::build_table_eq(&ty, structs, enums, &mut runtime, &mut types, fuel.is_some()));
                    continue;
                }
                Helper::JsonEncode(ty) => {
                    defined_funcs.push(json_codec::build_encode(&ty, structs, enums, &mut runtime, &mut types, fuel.is_some()));
                    continue;
                }
                Helper::JsonDecode(ty) => {
                    defined_funcs.push(json_codec::build_decode(&ty, structs, enums, &func_indices, &mut runtime, &mut types, fuel.is_some()));
                    continue;
                }
                Helper::Library(name) => {
                    if library.is_none() {
                        library = Some(runtime::library(!features.commands.is_empty())?);
                    }
                    library.as_ref().unwrap().funcs.iter().find(|f| f.name == name)
                        .ok_or_else(|| format!("missing Wasm runtime function {name}"))?
                }
            }
        } else {
            eligible_funcs[index]
        };
        let mut sig_params = Vec::new();
        let mut local_slots: Vec<LocalLoc> = Vec::with_capacity(f.locals.len());
        let mut extra_locals: Vec<ValType> = Vec::new();
        let mut frame_bytes = 0u32;
        let mut need_frame = false;

        let mut param_map: HashMap<usize, u32> = HashMap::new();
        for p in &f.params {
            let pidx = sig_params.len() as u32;
            let is_ptr_param = is_mem_type(&p.ty, enums)
                || (p.is_mut && reassigned_mut_scalars.contains(&(f.name.clone(), p.local)));
            if is_ptr_param {
                sig_params.push(ValType::I32);
            } else {
                sig_params.push(scalar_val_type(&p.ty));
            }
            param_map.insert(p.local, pidx);
        }

        let (sret_local, sig_results) = if is_mem_type(&f.ret, enums) {
            let sret_idx = sig_params.len() as u32;
            sig_params.push(ValType::I32);
            (Some(sret_idx), Vec::new())
        } else if f.ret == Type::Void {
            (None, Vec::new())
        } else {
            (None, vec![scalar_val_type(&f.ret)])
        };
        let param_count = sig_params.len() as u32;

        for l in &f.locals {
            if let Some(&pidx) = param_map.get(&l.id) {
                let is_ptr_param = is_mem_type(&l.ty, enums)
                    || (l.is_mut_param && reassigned_mut_scalars.contains(&(f.name.clone(), l.id)));
                if is_ptr_param {
                    local_slots.push(LocalLoc::WasmPtrParam(pidx));
                } else {
                    local_slots.push(LocalLoc::WasmLocal(pidx));
                }
            } else if is_mem_type(&l.ty, enums) {
                need_frame = true;
                let (sz, al) = type_layout(&l.ty, structs, enums);
                let off = align_up(frame_bytes, al);
                frame_bytes = off + sz.max(1);
                local_slots.push(LocalLoc::FrameSlot(off));
            } else {
                let wl = param_count + extra_locals.len() as u32;
                extra_locals.push(scalar_val_type(&l.ty));
                local_slots.push(LocalLoc::WasmLocal(wl));
            }
        }

        let mut emitter = FuncEmitter {
            func: f,
            structs,
            enums,
            func_map: &func_map,
            func_indices: &func_indices,
            runtime: &mut runtime,
            internal,
            #[cfg(test)]
            providers: only_entry.is_some(),
            pool_alloc_fn,
            wide_result: None,
            reassigned_mut_scalars: &reassigned_mut_scalars,
            arena_alloc_fn,
            command_fns: &command_fns,
            host_log_fn,
            print_fn,
            pool_helpers: &pool_helpers,
            fuel_enabled: fuel.is_some(),
            max_pages,
            sret_local,
            local_slots,
            extra_locals,
            param_count,
            fp_local: None,
            saved_sp_local: None,
            frame_bytes,
            arena_marks: Vec::new(),
            ctrl_depth: 0,
            loop_stack: Vec::new(),
            hoisted_loops: 0,
            code: Vec::new(),
        };
        if need_frame {
            emitter.ensure_fp();
        }
        if fuel.is_some() {
            emit_fuel_tick(&mut emitter.code);
        }
        for p in &f.params {
            if let LocalLoc::WasmLocal(slot) = emitter.local_slots[p.local] {
                let bounds = match p.ty {
                    Type::Bool => Some((0, 1)),
                    Type::Void => Some((0, 0)),
                    Type::I8 | Type::I16 | Type::U8 | Type::U16 => p.ty.int_bounds(),
                    _ => None,
                };
                if let Some((lo, hi)) = bounds {
                    emit_local_get(&mut emitter.code, slot);
                    if lo != 0 {
                        emit_i32_const(&mut emitter.code, lo as i32);
                        emitter.code.push(0x6b);
                    }
                    emit_i32_const(&mut emitter.code, (hi - lo) as i32);
                    emitter.code.push(0x4b);
                    emit_trap_if(&mut emitter.code);
                }
            }
        }
        emitter.emit_stmts(&f.body);
        hoisted_loops += emitter.hoisted_loops;

        let mut final_body = Vec::new();
        if let (Some(fp), Some(saved_sp)) = (emitter.fp_local, emitter.saved_sp_local) {
            let total_frame = align_up(emitter.frame_bytes, 8);
            emit_global_get(&mut final_body, G_SP);
            emit_local_tee(&mut final_body, saved_sp);
            emit_i32_const(&mut final_body, total_frame.saturating_add(STACK_BOTTOM) as i32);
            final_body.push(0x49);
            emit_trap_if(&mut final_body);
            emit_local_get(&mut final_body, saved_sp);
            emit_i32_const(&mut final_body, total_frame as i32);
            final_body.push(0x6b);
            emit_local_tee(&mut final_body, fp);
            emit_global_set(&mut final_body, G_SP);
        }
        final_body.extend_from_slice(&emitter.code);

        if let Some(saved_sp) = emitter.saved_sp_local {
            emit_local_get(&mut final_body, saved_sp);
            emit_global_set(&mut final_body, G_SP);
        }
        if !is_mem_type(&f.ret, enums) && f.ret != Type::Void {
            match scalar_val_type(&f.ret) {
                ValType::I32 => emit_i32_const(&mut final_body, 0),
                ValType::I64 => emit_i64_const(&mut final_body, 0),
                ValType::F32 => emit_f32_const(&mut final_body, 0.0),
                ValType::F64 => emit_f64_const(&mut final_body, 0.0),
            }
        }

        let type_idx = types.intern(FuncSig { params: sig_params, results: sig_results });
        let fidx = user_base_idx + index as u32;
        defined_funcs.push(DefinedFunc {
            type_idx,
            extra_locals: emitter.extra_locals,
            body: final_body,
        });

        let public_top = !internal && !f.is_priv && !f.name.contains("__");
        let js_exportable = public_top
            && !is_mem_type(&f.ret, enums) && !matches!(f.ret, Type::Enum(_))
            && f.params.iter().all(|p| {
                !is_mem_type(&p.ty, enums) && !matches!(p.ty, Type::Enum(_))
                    && !(p.is_mut && reassigned_mut_scalars.contains(&(f.name.clone(), p.local)))
            });
        if public_top && only_entry.is_none_or(|entry| f.name == entry) {
            if js_exportable {
                if f.name == "memory"
                    || (fuel.is_some() && matches!(f.name.as_str(), "magic_set_fuel" | "magic_get_fuel"))
                {
                    return Err(format!("[wasm_export] export name `{}` is reserved by the Wasm runtime", f.name));
                }
                exports.push((if only_entry.is_some() { "main".into() } else { f.name.clone() }, fidx));
            } else {
                skipped_non_abi.push(f.name.clone());
            }
        }
    }
    if exports.is_empty() {
        let entry_name = only_entry.unwrap_or("main");
        if let Some(f) = mir.funcs.iter().find(|f| f.name == entry_name && !eligible.contains(f.name.as_str())) {
            return Err(format!("[wasm_unsupported] {}", codegen.explain(mir, f)));
        }
        return Err("[wasm_export] no Wasm-eligible function has an exportable signature".into());
    }

    let data_end = STACK_TOP as usize + runtime.data.len();
    if data_end > max_pages as usize * 65536 {
        return Err("[wasm_memory] string constants exceed --mem-pages".into());
    }
    let initial_pages = data_end.div_ceil(65536) as u32;

    let needs: BTreeSet<_> = eligible_funcs.iter().filter(|f| f.name == only_entry.unwrap_or("main"))
        .flat_map(|f| &f.needs).collect();

    let mut wasm = Vec::with_capacity(2048);
    wasm.extend_from_slice(&[0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00]);

    {
        let mut sec = Vec::new();
        write_u32(&mut sec, types.sigs.len() as u32);
        for sig in &types.sigs {
            sec.push(0x60);
            write_u32(&mut sec, sig.params.len() as u32);
            for p in &sig.params {
                sec.push(p.byte());
            }
            write_u32(&mut sec, sig.results.len() as u32);
            for r in &sig.results {
                sec.push(r.byte());
            }
        }
        write_section(&mut wasm, 1, &sec);
    }

    if !imports.is_empty() {
        let mut sec = Vec::new();
        write_u32(&mut sec, import_count);
        for (module, name, sig) in imports {
            write_str(&mut sec, module);
            write_str(&mut sec, name);
            sec.push(0x00);
            write_u32(&mut sec, sig);
        }
        write_section(&mut wasm, 2, &sec);
    }

    {
        let mut sec = Vec::new();
        write_u32(&mut sec, defined_funcs.len() as u32);
        for df in &defined_funcs {
            write_u32(&mut sec, df.type_idx);
        }
        write_section(&mut wasm, 3, &sec);
    }

    {
        let mut sec = Vec::new();
        write_u32(&mut sec, 1);
        sec.push(0x01);
        write_u32(&mut sec, initial_pages);
        write_u32(&mut sec, max_pages.max(1));
        write_section(&mut wasm, 5, &sec);
    }

    let allocates = arena_alloc_fn.is_some() || pool_alloc_fn.is_some();
    let gcount = if fuel.is_some() { G_FUEL + 1 }
        else if allocates { G_OOM + 1 } else { G_POOL + 1 };
    {
        let mut sec = Vec::new();
        write_u32(&mut sec, gcount + needs.len() as u32);

        sec.push(ValType::I32.byte());
        sec.push(0x01);
        emit_i32_const(&mut sec, STACK_TOP as i32);
        sec.push(0x0b);

        sec.push(ValType::I32.byte());
        sec.push(0x01);
        emit_i32_const(&mut sec, align_up(data_end as u32, 8) as i32);
        sec.push(0x0b);

        sec.push(ValType::I32.byte());
        sec.push(0x01);
        emit_i32_const(&mut sec, (max_pages.max(1) * 65536) as i32);
        sec.push(0x0b);

        if gcount > G_OOM {
            sec.extend_from_slice(&[ValType::I32.byte(), 0x01]);
            emit_i32_const(&mut sec, 0);
            sec.push(0x0b);
        }
        if let Some(init_fuel) = fuel {
            sec.push(ValType::I64.byte());
            sec.push(0x01);
            emit_i64_const(&mut sec, init_fuel);
            sec.push(0x0b);
        }
        for _ in &needs {
            sec.extend_from_slice(&[ValType::I32.byte(), 0x00]);
            emit_i32_const(&mut sec, 1);
            sec.push(0x0b);
        }
        write_section(&mut wasm, 6, &sec);
    }

    let mut exported_names: Vec<String> = Vec::new();
    {
        let mut sec = Vec::new();
        let extra = 2 * usize::from(fuel_fns.is_some()) + usize::from(allocates);
        write_u32(&mut sec, (1 + exports.len() + extra + needs.len()) as u32);

        write_str(&mut sec, "memory");
        sec.push(0x02);
        write_u32(&mut sec, 0);

        if allocates {
            write_str(&mut sec, "magic.oom");
            sec.push(0x03);
            write_u32(&mut sec, G_OOM);
        }
        for (index, cap) in needs.iter().enumerate() {
            write_str(&mut sec, &format!("magic.needs.{cap}"));
            sec.push(0x03);
            write_u32(&mut sec, gcount + index as u32);
        }

        for (name, fidx) in &exports {
            write_str(&mut sec, name);
            sec.push(0x00);
            write_u32(&mut sec, *fidx);
            exported_names.push(name.clone());
        }

        if let Some((set_idx, get_idx)) = fuel_fns {
            write_str(&mut sec, "magic_set_fuel");
            sec.push(0x00);
            write_u32(&mut sec, set_idx);
            exported_names.push("magic_set_fuel".into());

            write_str(&mut sec, "magic_get_fuel");
            sec.push(0x00);
            write_u32(&mut sec, get_idx);
            exported_names.push("magic_get_fuel".into());
        }
        write_section(&mut wasm, 7, &sec);
    }

    {
        let mut sec = Vec::new();
        write_u32(&mut sec, defined_funcs.len() as u32);
        for df in &defined_funcs {
            let mut body = Vec::new();
            let mut groups: Vec<(u32, ValType)> = Vec::new();
            for &vt in &df.extra_locals {
                if let Some(last) = groups.last_mut() {
                    if last.1 == vt {
                        last.0 += 1;
                        continue;
                    }
                }
                groups.push((1, vt));
            }
            write_u32(&mut body, groups.len() as u32);
            for (cnt, vt) in groups {
                write_u32(&mut body, cnt);
                body.push(vt.byte());
            }
            body.extend_from_slice(&df.body);
            body.push(0x0b);

            write_u32(&mut sec, body.len() as u32);
            sec.extend_from_slice(&body);
        }
        write_section(&mut wasm, 10, &sec);
    }

    if !runtime.data.is_empty() {
        let mut sec = vec![1, 0];
        emit_i32_const(&mut sec, STACK_TOP as i32);
        sec.push(0x0b);
        write_u32(&mut sec, runtime.data.len() as u32);
        sec.extend_from_slice(&runtime.data);
        write_section(&mut wasm, 11, &sec);
    }
    Ok((wasm, exported_names, skipped_non_abi, eligible_funcs.len(), hoisted_loops, initial_pages))
}

#[cfg(target_arch = "wasm32")]
pub fn compile_wasm_bytes(
    mir: &MirProgram,
    fuel: Option<i64>,
    max_pages: u32,
) -> Result<Vec<u8>, String> {
    let (bytes, _, _, _, _, _) = emit_wasm_bytes(mir, fuel, max_pages, None)?;
    Ok(bytes)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn build_wasm(
    mir: &MirProgram,
    out_path: &str,
    fuel: Option<i64>,
    max_pages: u32,
) -> Result<WasmBuildInfo, String> {
    let t0 = Instant::now();
    let (bytes, exported_fns, skipped_non_abi, total_fns, hoisted_loops, initial_pages) = emit_wasm_bytes(mir, fuel, max_pages, None)?;
    fs::write(out_path, &bytes).map_err(|e| format!("failed to write {out_path}: {e}"))?;
    let emit_ms = t0.elapsed().as_secs_f64() * 1000.0;
    Ok(WasmBuildInfo {
        bytes: bytes.len(),
        exported_fns,
        skipped_non_abi,
        total_fns,
        initial_pages,
        hoisted_loops,
        emit_ms,
    })
}
