use std::collections::{HashMap, HashSet};
#[cfg(not(target_arch = "wasm32"))]
use std::fs;
use std::path::{Path, PathBuf};

use crate::ast::{
    self, CallArg, CompoundTarget, Expr, ExprKind, FuncDef, InterpPart, Pattern, Program, Stmt,
    StmtKind, Type,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::pkg;
use crate::{lexer, parser};

#[derive(Debug, Clone)]
pub struct ModuleExportInfo {
    #[allow(dead_code)]
    pub source_file: String,
    pub structs: HashMap<String, String>,
    pub enums: HashMap<String, String>,
    pub enum_variants: HashMap<String, Vec<String>>,
    pub traits: HashMap<String, String>,
    effects: HashMap<String, String>,
    pub funcs: HashMap<String, (String, bool)>,
    pub is_std: bool,
    pub builtin_aliases: HashMap<String, String>,
}

pub struct LoadedProgram {
    pub program: Program,
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub audit_names: HashMap<String, String>,
    #[allow(dead_code)]
    pub root_aliases: HashMap<String, ModuleExportInfo>,
    #[allow(dead_code)]
    pub import_errors: Vec<(usize, String)>,
}

struct LoadedFile {
    canon: PathBuf,
    is_std: bool,
    prog: Program,
    import_edges: Vec<(Option<String>, PathBuf, usize)>,
}

fn embedded_std_module(spec: &str) -> Option<(&'static str, &'static str)> {
    let trimmed = spec.strip_prefix("std/")?;
    let name = trimmed.strip_suffix(".mg").unwrap_or(trimmed);
    match name {
        "fs" => Some(("std/fs.mg", include_str!("std/fs.mg"))),
        "http" => Some(("std/http.mg", include_str!("std/http.mg"))),
        "runtime" => Some(("std/runtime.mg", include_str!("std/runtime.mg"))),
        "json" => Some(("std/json.mg", include_str!("std/json.mg"))),
        "log" => Some(("std/log.mg", include_str!("std/log.mg"))),
        "crypto" => Some(("std/crypto.mg", include_str!("std/crypto.mg"))),
        "env" => Some(("std/env.mg", include_str!("std/env.mg"))),
        "time" => Some(("std/time.mg", include_str!("std/time.mg"))),
        "proc" => Some(("std/proc.mg", include_str!("std/proc.mg"))),
        "url" => Some(("std/url.mg", include_str!("std/url.mg"))),
        "router" => Some(("std/router.mg", include_str!("std/router.mg"))),
        "ws" => Some(("std/ws.mg", include_str!("std/ws.mg"))),
        "uuid" => Some(("std/uuid.mg", include_str!("std/uuid.mg"))),
        "datetime" => Some(("std/datetime.mg", include_str!("std/datetime.mg"))),
        _ => None,
    }
}

fn parse_source_str(src: &str) -> Result<Program, String> {
    let tokens = lexer::lex(src)?;
    let mut p = parser::Parser::new(tokens);
    p.parse_program()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn parse_file(path: &str) -> Result<Program, String> {
    let loaded = load_file(path)?;
    Ok(loaded.program)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn load_file(path: &str) -> Result<LoadedProgram, String> {
    load_program(Path::new(path), None, false)
}

#[allow(dead_code)]
pub fn load_program_from_source(src: &str) -> Result<Program, String> {
    let root_prog = parse_source_str(src)?;
    let loaded = load_with_root(Path::new("<memory>"), root_prog, None, false, true)?;
    Ok(loaded.program)
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(dead_code)]
pub fn load_program_for_lsp(
    root_path: Option<&Path>,
    root_src: &str,
    docs: &HashMap<String, String>,
) -> Result<LoadedProgram, String> {
    let root_prog = parse_source_str(root_src)?;
    match root_path {
        Some(p) => load_with_root(p, root_prog, Some(docs), true, false),
        None => load_with_root(Path::new("<memory>"), root_prog, Some(docs), true, true),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn read_doc_or_disk(canon: &Path, docs: Option<&HashMap<String, String>>) -> Result<String, String> {
    if let Some(map) = docs {
        let uri = format!("file://{}", canon.to_string_lossy());
        if let Some(src) = map.get(&uri) {
            return Ok(src.clone());
        }
    }
    fs::read_to_string(canon).map_err(|e| format!("cannot read {}: {e}", canon.display()))
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_from_disk(canon: &Path, docs: Option<&HashMap<String, String>>) -> Result<Program, String> {
    let src = read_doc_or_disk(canon, docs)?;
    parse_source_str(&src)
}

#[cfg(not(target_arch = "wasm32"))]
fn load_program(
    path: &Path,
    docs: Option<&HashMap<String, String>>,
    collect_import_errors: bool,
) -> Result<LoadedProgram, String> {
    let canon = fs::canonicalize(path).map_err(|e| format!("cannot resolve {}: {e}", path.display()))?;
    let root_prog = parse_from_disk(&canon, docs)?;
    load_with_root(&canon, root_prog, docs, collect_import_errors, false)
}

fn load_with_root(
    root_path: &Path,
    root_prog: Program,
    docs: Option<&HashMap<String, String>>,
    collect_import_errors: bool,
    virtual_root: bool,
) -> Result<LoadedProgram, String> {
    #[cfg(not(target_arch = "wasm32"))]
    let root_canon = if virtual_root {
        root_path.to_path_buf()
    } else {
        fs::canonicalize(root_path).unwrap_or_else(|_| root_path.to_path_buf())
    };
    #[cfg(target_arch = "wasm32")]
    let root_canon = {
        let _ = virtual_root;
        root_path.to_path_buf()
    };
    let mut files: Vec<LoadedFile> = Vec::new();
    let mut index_by_canon: HashMap<PathBuf, usize> = HashMap::new();
    let mut unqualified: HashSet<PathBuf> = HashSet::new();
    let mut import_errors: Vec<(usize, String)> = Vec::new();

    unqualified.insert(root_canon.clone());
    visit_file(
        root_canon.clone(),
        Some(root_prog),
        true,
        false,
        virtual_root,
        docs,
        collect_import_errors,
        &mut files,
        &mut index_by_canon,
        &mut unqualified,
        &mut import_errors,
    )?;

    let mut prefixes: Vec<String> = Vec::with_capacity(files.len());
    for (idx, lf) in files.iter().enumerate() {
        if unqualified.contains(&lf.canon) {
            prefixes.push(String::new());
        } else {
            prefixes.push(format!("__mgm{idx}__"));
        }
    }

    let mut exports: Vec<ModuleExportInfo> = Vec::with_capacity(files.len());
    for (idx, lf) in files.iter().enumerate() {
        exports.push(build_export_info(&lf.prog, &prefixes[idx], &lf.canon, lf.is_std));
    }

    let root_idx = index_by_canon[&root_canon];
    if unqualified.contains(Path::new("std/json.mg")) {
        exports[root_idx].builtin_aliases.insert("encode".into(), "json_encode".into());
        exports[root_idx].builtin_aliases.insert("decode".into(), "json_decode".into());
    }
    let mut root_aliases: HashMap<String, ModuleExportInfo> = HashMap::new();
    for (alias_opt, dep_canon, _) in &files[root_idx].import_edges {
        if let Some(alias) = alias_opt {
            if let Some(&dep_idx) = index_by_canon.get(dep_canon) {
                root_aliases.insert(alias.clone(), exports[dep_idx].clone());
            }
        }
    }

    let mut audit_names = HashMap::new();
    for file in &files {
        for (alias, dep, _) in &file.import_edges {
            let Some(alias) = alias else { continue };
            let Some(&idx) = index_by_canon.get(dep) else { continue };
            let exported = &exports[idx];
            for (source, resolved) in exported.structs.iter().chain(&exported.enums).chain(&exported.traits) {
                if source != resolved {
                    audit_names.entry(resolved.clone()).or_insert_with(|| format!("{alias}.{source}"));
                }
            }
        }
    }
    let mut combined = Program {
        imports: Vec::new(),
        items: Vec::new(),
        structs: Vec::new(),
        enums: Vec::new(),
        traits: Vec::new(),
        impls: Vec::new(),
        funcs: Vec::new(),
        tests: Vec::new(),
        fuzzes: Vec::new(),
    };

    for idx in 0..files.len() {
        let pfx = prefixes[idx].clone();
        let own = exports[idx].clone();
        let mut alias_map: HashMap<String, ModuleExportInfo> = HashMap::new();
        for (alias_opt, dep_canon, _) in &files[idx].import_edges {
            if let Some(alias) = alias_opt {
                if let Some(&dep_idx) = index_by_canon.get(dep_canon) {
                    alias_map.insert(alias.clone(), exports[dep_idx].clone());
                }
            }
        }
        let is_root = idx == root_idx;
        let lf = &mut files[idx];
        rewrite_program(&mut lf.prog, &pfx, &own, &alias_map, is_root);
    }

    for (idx, lf) in files.into_iter().enumerate() {
        let is_root = idx == root_idx;
        let is_unqualified_std = lf.is_std && unqualified.contains(&lf.canon);
        combined.structs.extend(lf.prog.structs);
        combined.enums.extend(lf.prog.enums);
        combined.traits.extend(lf.prog.traits);
        combined.impls.extend(lf.prog.impls);
        if is_unqualified_std {
            combined.funcs.extend(
                lf.prog
                    .funcs
                    .into_iter()
                    .filter(|f| !crate::check::is_builtin_call(&f.name)),
            );
        } else {
            combined.funcs.extend(lf.prog.funcs);
        }
        if is_root {
            combined.imports = lf.prog.imports;
            combined.items = lf.prog.items;
            combined.tests.extend(lf.prog.tests);
            combined.fuzzes.extend(lf.prog.fuzzes);
        }
    }

    parser::resolve_program_enums(&mut combined);
    Ok(LoadedProgram {
        program: combined,
        audit_names,
        root_aliases,
        import_errors,
    })
}

fn visit_file(
    canon: PathBuf,
    preparsed: Option<Program>,
    is_root: bool,
    is_std: bool,
    virtual_root: bool,
    docs: Option<&HashMap<String, String>>,
    collect_import_errors: bool,
    files: &mut Vec<LoadedFile>,
    index_by_canon: &mut HashMap<PathBuf, usize>,
    unqualified: &mut HashSet<PathBuf>,
    import_errors: &mut Vec<(usize, String)>,
) -> Result<(), String> {
    if index_by_canon.contains_key(&canon) {
        return Ok(());
    }
    let mut file_prog = match preparsed {
        Some(p) => p,
        None => {
            #[cfg(not(target_arch = "wasm32"))]
            {
                parse_from_disk(&canon, docs)?
            }
            #[cfg(target_arch = "wasm32")]
            {
                let _ = docs;
                return Err(format!("cannot read {} in wasm target", canon.display()));
            }
        }
    };
    if is_std && canon == Path::new("std/http.mg") {
        for ty in &mut file_prog.structs {
            ty.opaque = matches!(ty.name.as_str(), "Listener" | "Connection");
        }
    }
    let source_tag = Some(canon.to_string_lossy().to_string());
    for s in &mut file_prog.structs {
        s.source_file = source_tag.clone();
    }
    for f in &mut file_prog.funcs {
        f.source_file = source_tag.clone();
    }
    for imp in &mut file_prog.impls {
        for m in &mut imp.methods {
            m.source_file = source_tag.clone();
        }
    }
    for t in &mut file_prog.tests {
        t.source_file = source_tag.clone();
    }
    for fz in &mut file_prog.fuzzes {
        fz.source_file = source_tag.clone();
    }

    let mut seen_aliases: HashSet<String> = HashSet::new();
    for imp in &mut file_prog.imports {
        if imp.alias.is_none() {
            if let Some(path) = imp.path.strip_prefix("std/") {
                let name = path.strip_suffix(".mg").unwrap_or(path);
                if matches!(name, "url" | "router" | "ws" | "uuid" | "datetime") {
                    imp.alias = Some(name.to_owned());
                }
            }
        }
        if let Some(ref al) = imp.alias {
            if !seen_aliases.insert(al.clone()) {
                let msg = format!(
                    "{} line {}: duplicate import alias `{al}`",
                    canon.display(),
                    imp.line
                );
                if collect_import_errors && is_root {
                    import_errors.push((imp.line, msg));
                } else {
                    return Err(msg);
                }
            }
        }
    }

    let base_dir = canon.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
    let raw_imports = file_prog.imports.clone();
    let placeholder_idx = files.len();
    index_by_canon.insert(canon.clone(), placeholder_idx);
    files.push(LoadedFile {
        canon: canon.clone(),
        is_std,
        prog: file_prog,
        import_edges: Vec::new(),
    });

    let mut edges: Vec<(Option<String>, PathBuf, usize)> = Vec::new();
    for imp in raw_imports {
        if imp.path == "std" || imp.path.starts_with("std/") {
            let Some((vpath, vsrc)) = embedded_std_module(&imp.path) else {
                let detail = format!(
                    "unknown standard library module `{}` (available: std/fs, std/http, std/json, std/log, std/crypto, std/env, std/time, std/proc, std/url, std/router, std/ws, std/uuid, std/datetime, std/runtime)",
                    imp.path
                );
                if collect_import_errors && is_root {
                    import_errors.push((imp.line, detail));
                    continue;
                } else {
                    return Err(format!("{} line {}: {detail}", canon.display(), imp.line));
                }
            };
            let dep_canon = PathBuf::from(vpath);
            if imp.alias.is_none() {
                unqualified.insert(dep_canon.clone());
            }
            edges.push((imp.alias.clone(), dep_canon.clone(), imp.line));
            if !index_by_canon.contains_key(&dep_canon) {
                let dep_prog = parse_source_str(vsrc).map_err(|e| {
                    format!("{} line {}: failed to load `{}`: {e}", canon.display(), imp.line, imp.path)
                })?;
                visit_file(
                    dep_canon,
                    Some(dep_prog),
                    false,
                    true,
                    virtual_root,
                    docs,
                    collect_import_errors,
                    files,
                    index_by_canon,
                    unqualified,
                    import_errors,
                )?;
            }
            continue;
        }
        #[cfg(not(target_arch = "wasm32"))]
        let dep_res: Result<PathBuf, String> = if virtual_root {
            Err("file imports require a saved file path; only `std/*` modules are available in memory".into())
        } else {
            pkg::resolve_import_path(&base_dir, &imp.path).and_then(|p| {
                fs::canonicalize(&p).map_err(|e| format!("cannot resolve {}: {e}", p.display()))
            })
        };
        #[cfg(target_arch = "wasm32")]
        let dep_res: Result<PathBuf, String> = {
            let _ = (&base_dir, virtual_root);
            Err("only embedded `std/*` imports are supported in Wasm compilation".into())
        };
        let dep_canon = match dep_res {
            Ok(c) => c,
            Err(e) => {
                let msg = format!(
                    "{} line {}: failed to import `{}`: {e}",
                    canon.display(),
                    imp.line,
                    imp.path
                );
                if collect_import_errors && is_root {
                    import_errors.push((imp.line, format!("failed to import `{}`: {e}", imp.path)));
                    continue;
                } else {
                    return Err(msg);
                }
            }
        };
        if imp.alias.is_none() {
            unqualified.insert(dep_canon.clone());
        }
        edges.push((imp.alias.clone(), dep_canon.clone(), imp.line));
        if let Err(e) = visit_file(
            dep_canon,
            None,
            false,
            false,
            virtual_root,
            docs,
            collect_import_errors,
            files,
            index_by_canon,
            unqualified,
            import_errors,
        ) {
            let msg = format!(
                "{} line {}: failed to import `{}`: {e}",
                canon.display(),
                imp.line,
                imp.path
            );
            if collect_import_errors && is_root {
                import_errors.push((imp.line, format!("failed to import `{}`: {e}", imp.path)));
            } else {
                return Err(msg);
            }
        }
    }

    files[placeholder_idx].import_edges = edges;
    Ok(())
}

fn build_export_info(prog: &Program, pfx: &str, canon: &Path, is_std: bool) -> ModuleExportInfo {
    let mut structs = HashMap::new();
    let mut enums = HashMap::new();
    let mut enum_variants: HashMap<String, Vec<String>> = HashMap::new();
    let mut traits = HashMap::new();
    let mut funcs = HashMap::new();

    for s in &prog.structs {
        structs.insert(s.name.clone(), format!("{pfx}{}", s.name));
    }
    for e in &prog.enums {
        enums.insert(e.name.clone(), format!("{pfx}{}", e.name));
        for v in &e.variants {
            enum_variants
                .entry(v.name.clone())
                .or_default()
                .push(e.name.clone());
        }
    }
    let mut effects = HashMap::new();
    for tr in &prog.traits {
        let name = format!("{pfx}{}", tr.name);
        if tr.is_effect {
            effects.insert(tr.name.clone(), name.clone());
        }
        traits.insert(tr.name.clone(), name);
    }
    for f in &prog.funcs {
        funcs.insert(f.name.clone(), (format!("{pfx}{}", f.name), f.is_priv));
    }
    if is_std && canon == Path::new("std/json.mg") {
        funcs.insert("encode".into(), ("json_encode".into(), false));
        funcs.insert("decode".into(), ("json_decode".into(), false));
    }

    ModuleExportInfo {
        source_file: canon.to_string_lossy().to_string(),
        structs,
        enums,
        enum_variants,
        effects,
        traits,
        funcs,
        is_std,
        builtin_aliases: HashMap::new(),
    }
}

fn is_builtin_variant(name: &str) -> bool {
    matches!(name, "Ok" | "Err" | "Some" | "None")
}

fn mangle_module_tag(module: &mut Option<String>, pfx: &str) {
    if !pfx.is_empty() {
        if let Some(m) = module.as_mut() {
            *m = format!("{pfx}{m}");
        }
    }
}

fn resolve_type_name(
    name: &str,
    type_params: &HashSet<String>,
    pfx: &str,
    own: &ModuleExportInfo,
    aliases: &HashMap<String, ModuleExportInfo>,
) -> Option<(String, bool)> {
    if type_params.contains(name) {
        return None;
    }
    if let Some((al, member)) = name.split_once('.') {
        if let Some(mod_info) = aliases.get(al) {
            if let Some(mangled) = mod_info.enums.get(member) {
                return Some((mangled.clone(), true));
            }
            if let Some(mangled) = mod_info.structs.get(member) {
                return Some((mangled.clone(), false));
            }
        }
        return None;
    }
    if !pfx.is_empty() {
        if let Some(mangled) = own.enums.get(name) {
            return Some((mangled.clone(), true));
        }
        if let Some(mangled) = own.structs.get(name) {
            return Some((mangled.clone(), false));
        }
    }
    None
}

fn resolve_trait_name(
    name: &str,
    pfx: &str,
    own: &ModuleExportInfo,
    aliases: &HashMap<String, ModuleExportInfo>,
) -> String {
    if let Some((al, member)) = name.split_once('.') {
        if let Some(mod_info) = aliases.get(al) {
            if let Some(mangled) = mod_info.traits.get(member) {
                return mangled.clone();
            }
        }
        return name.to_string();
    }
    if !pfx.is_empty() {
        if let Some(mangled) = own.traits.get(name) {
            return mangled.clone();
        }
    }
    name.to_string()
}

fn rewrite_type(
    ty: &mut Type,
    type_params: &HashSet<String>,
    pfx: &str,
    own: &ModuleExportInfo,
    aliases: &HashMap<String, ModuleExportInfo>,
) {
    match ty {
        Type::Struct(name) => {
            if let Some((mangled, is_enum)) = resolve_type_name(name, type_params, pfx, own, aliases) {
                if is_enum {
                    *ty = Type::Enum(mangled);
                } else {
                    *name = mangled;
                }
            }
        }
        Type::Enum(name) => {
            if let Some((mangled, _)) = resolve_type_name(name, type_params, pfx, own, aliases) {
                *name = mangled;
            }
        }
        Type::Generic(name, args) => {
            for a in args.iter_mut() {
                rewrite_type(a, type_params, pfx, own, aliases);
            }
            if let Some((mangled, _)) = resolve_type_name(name, type_params, pfx, own, aliases) {
                *name = mangled;
            }
        }
        Type::Array(inner, _) | Type::List(inner)
        | Type::Set(inner)
        | Type::Chan(inner)
        | Type::Mutex(inner)
        | Type::Option(inner)
        | Type::Pool(inner)
        | Type::Id(inner)
        | Type::Table(inner)
        | Type::Idx(inner) => rewrite_type(inner, type_params, pfx, own, aliases),
        Type::Map(k, v) => {
            rewrite_type(k, type_params, pfx, own, aliases);
            rewrite_type(v, type_params, pfx, own, aliases);
        }
        Type::Result(ok, err) => {
            rewrite_type(ok, type_params, pfx, own, aliases);
            rewrite_type(err, type_params, pfx, own, aliases);
        }
        Type::Tuple(elems) => {
            for e in elems.iter_mut() {
                rewrite_type(e, type_params, pfx, own, aliases);
            }
        }
        _ => {}
    }
}

fn rewrite_pattern(
    pat: &mut Pattern,
    pfx: &str,
    own: &ModuleExportInfo,
    aliases: &HashMap<String, ModuleExportInfo>,
) {
    let Pattern::Variant(opt_e, vname, _) = pat else {
        return;
    };
    if let Some(e_str) = opt_e.clone() {
        if let Some((al, ename)) = e_str.split_once('.') {
            if let Some(mod_info) = aliases.get(al) {
                if let Some(mangled) = mod_info.enums.get(ename) {
                    *opt_e = Some(mangled.clone());
                }
            }
            return;
        }
        if let Some(mod_info) = aliases.get(e_str.as_str()) {
            if let Some(enums) = mod_info.enum_variants.get(vname.as_str()) {
                if enums.len() == 1 {
                    if let Some(mangled) = mod_info.enums.get(&enums[0]) {
                        *opt_e = Some(mangled.clone());
                    }
                }
            }
            return;
        }
        if !pfx.is_empty() {
            if let Some(mangled) = own.enums.get(e_str.as_str()) {
                *opt_e = Some(mangled.clone());
            }
        }
    } else if !pfx.is_empty() && !is_builtin_variant(vname) {
        if let Some(enums) = own.enum_variants.get(vname.as_str()) {
            if enums.len() == 1 {
                if let Some(mangled) = own.enums.get(&enums[0]) {
                    *opt_e = Some(mangled.clone());
                }
            }
        }
    }
}

fn rewrite_call_args(
    args: &mut [CallArg],
    locals: &HashSet<String>,
    type_params: &HashSet<String>,
    pfx: &str,
    own: &ModuleExportInfo,
    aliases: &HashMap<String, ModuleExportInfo>,
) {
    for a in args {
        rewrite_expr(&mut a.expr, locals, type_params, pfx, own, aliases);
    }
}

fn rewrite_expr(
    expr: &mut Expr,
    locals: &HashSet<String>,
    type_params: &HashSet<String>,
    pfx: &str,
    own: &ModuleExportInfo,
    aliases: &HashMap<String, ModuleExportInfo>,
) {
    let line = expr.line;
    match &mut expr.kind {
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_) | ExprKind::RawStr(_, _) => {}
        ExprKind::Interp(parts) => {
            for p in parts {
                if let InterpPart::Expr(e) = p {
                    rewrite_expr(e, locals, type_params, pfx, own, aliases);
                }
            }
        }
        ExprKind::Var(v) => {
            if !locals.contains(v.as_str()) && !pfx.is_empty() {
                if let Some(mangled) = own.structs.get(v.as_str()) {
                    *v = mangled.clone();
                } else if let Some(mangled) = own.enums.get(v.as_str()) {
                    *v = mangled.clone();
                } else if !(own.is_std && crate::check::is_builtin_call(v)) {
                    if let Some((mangled, _)) = own.funcs.get(v.as_str()) {
                        *v = mangled.clone();
                    } else if !is_builtin_variant(v) {
                        if let Some(enums) = own.enum_variants.get(v.as_str()) {
                            if enums.len() == 1 {
                                if let Some(mangled_enum) = own.enums.get(&enums[0]) {
                                    let vname = v.clone();
                                    expr.kind = ExprKind::Field(
                                        Box::new(Expr {
                                            id: 0,
                                            kind: ExprKind::Var(mangled_enum.clone()),
                                            line,
                                        }),
                                        vname,
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
        ExprKind::Field(base, field) => {
            if let ExprKind::Var(al) = &base.kind {
                if !locals.contains(al.as_str()) {
                    if let Some(mod_info) = aliases.get(al.as_str()) {
                        let fname = field.clone();
                        if let Some(mangled) = mod_info.structs.get(&fname) {
                            expr.kind = ExprKind::Var(mangled.clone());
                            return;
                        }
                        if let Some(mangled) = mod_info.enums.get(&fname) {
                            expr.kind = ExprKind::Var(mangled.clone());
                            return;
                        }
                        if let Some((mangled, _)) = mod_info.funcs.get(&fname) {
                            expr.kind = ExprKind::Var(mangled.clone());
                            return;
                        }
                        if let Some(enums) = mod_info.enum_variants.get(&fname) {
                            if enums.len() == 1 {
                                if let Some(mangled_enum) = mod_info.enums.get(&enums[0]) {
                                    expr.kind = ExprKind::Field(
                                        Box::new(Expr {
                                            id: 0,
                                            kind: ExprKind::Var(mangled_enum.clone()),
                                            line,
                                        }),
                                        fname,
                                    );
                                    return;
                                }
                            }
                        }
                        let al_name = al.clone();
                        expr.kind = ExprKind::Var(format!("{al_name}.{fname}"));
                        return;
                    }
                }
            }
            rewrite_expr(base, locals, type_params, pfx, own, aliases);
        }
        ExprKind::MethodCall(base, method, args) => {
            rewrite_call_args(args, locals, type_params, pfx, own, aliases);
            if let ExprKind::Var(al) = &base.kind {
                if !locals.contains(al.as_str()) {
                    if let Some(mod_info) = aliases.get(al.as_str()) {
                        let mname = method.clone();
                        let moved_args = std::mem::take(args);
                        if let Some((mangled, _)) = mod_info.funcs.get(&mname) {
                            expr.kind = ExprKind::Call(mangled.clone(), Vec::new(), moved_args);
                            return;
                        }
                        if let Some(mangled) = mod_info.structs.get(&mname) {
                            if moved_args.is_empty() {
                                expr.kind = ExprKind::StructLit(mangled.clone(), Vec::new(), Vec::new());
                            } else {
                                expr.kind = ExprKind::Call(mangled.clone(), Vec::new(), moved_args);
                            }
                            return;
                        }
                        if let Some(enums) = mod_info.enum_variants.get(&mname) {
                            if enums.len() == 1 {
                                if let Some(mangled_enum) = mod_info.enums.get(&enums[0]) {
                                    expr.kind = ExprKind::MethodCall(
                                        Box::new(Expr {
                                            id: 0,
                                            kind: ExprKind::Var(mangled_enum.clone()),
                                            line,
                                        }),
                                        mname,
                                        moved_args,
                                    );
                                    return;
                                }
                            }
                        }
                        let al_name = al.clone();
                        expr.kind = ExprKind::Call(format!("{al_name}.{mname}"), Vec::new(), moved_args);
                        return;
                    }
                }
            }
            let effect = match &base.kind {
                ExprKind::Var(name) if !locals.contains(name) => own.effects.get(name),
                ExprKind::Field(module, name) => match &module.kind {
                    ExprKind::Var(alias) if !locals.contains(alias) => aliases.get(alias).and_then(|m| m.effects.get(name)),
                    _ => None,
                },
                _ => None,
            };
            if let Some(effect) = effect {
                base.kind = ExprKind::Var(effect.clone());
            } else {
                rewrite_expr(base, locals, type_params, pfx, own, aliases);
            }
        }
        ExprKind::StructLit(name, targs, fields) => {
            for t in targs.iter_mut() {
                rewrite_type(t, type_params, pfx, own, aliases);
            }
            for (_, v) in fields.iter_mut() {
                rewrite_expr(v, locals, type_params, pfx, own, aliases);
            }
            if let Some((al, member)) = name.split_once('.') {
                if !locals.contains(al) {
                    if let Some(mod_info) = aliases.get(al) {
                        if let Some(mangled) = mod_info.structs.get(member) {
                            *name = mangled.clone();
                        }
                    }
                }
            } else if !pfx.is_empty() {
                if let Some(mangled) = own.structs.get(name.as_str()) {
                    *name = mangled.clone();
                }
            }
        }
        ExprKind::Call(name, targs, args) => {
            for t in targs.iter_mut() {
                rewrite_type(t, type_params, pfx, own, aliases);
            }
            rewrite_call_args(args, locals, type_params, pfx, own, aliases);
            if let Some((al, member)) = name.split_once('.') {
                if !locals.contains(al) {
                    if let Some(mod_info) = aliases.get(al) {
                        if let Some((mangled, _)) = mod_info.funcs.get(member) {
                            *name = mangled.clone();
                        } else if let Some(mangled) = mod_info.structs.get(member) {
                            *name = mangled.clone();
                        } else if let Some(enums) = mod_info.enum_variants.get(member) {
                            if enums.len() == 1 {
                                if let Some(mangled_enum) = mod_info.enums.get(&enums[0]) {
                                    let mname = member.to_string();
                                    let moved_args = std::mem::take(args);
                                    expr.kind = ExprKind::MethodCall(
                                        Box::new(Expr {
                                            id: 0,
                                            kind: ExprKind::Var(mangled_enum.clone()),
                                            line,
                                        }),
                                        mname,
                                        moved_args,
                                    );
                                }
                            }
                        }
                    }
                }
            } else if !pfx.is_empty() {
                if !(own.is_std && crate::check::is_builtin_call(name)) {
                    if let Some((mangled, _)) = own.funcs.get(name.as_str()) {
                        *name = mangled.clone();
                    } else if let Some(mangled) = own.structs.get(name.as_str()) {
                        *name = mangled.clone();
                    } else if !is_builtin_variant(name) {
                        if let Some(enums) = own.enum_variants.get(name.as_str()) {
                            if enums.len() == 1 {
                                if let Some(mangled_enum) = own.enums.get(&enums[0]) {
                                    let vname = name.clone();
                                    let moved_args = std::mem::take(args);
                                    expr.kind = ExprKind::MethodCall(
                                        Box::new(Expr {
                                            id: 0,
                                            kind: ExprKind::Var(mangled_enum.clone()),
                                            line,
                                        }),
                                        vname,
                                        moved_args,
                                    );
                                }
                            }
                        }
                    }
                }
            } else if !locals.contains(name.as_str()) && !own.funcs.contains_key(name.as_str()) {
                if let Some(target) = own.builtin_aliases.get(name.as_str()) {
                    *name = target.clone();
                }
            }
        }
        ExprKind::TypeRef(name, targs) => {
            for t in targs.iter_mut() {
                rewrite_type(t, type_params, pfx, own, aliases);
            }
            if let Some((mangled, _)) = resolve_type_name(name, type_params, pfx, own, aliases) {
                *name = mangled;
            }
        }
        ExprKind::Index(a, b) | ExprKind::Binary(_, a, b) | ExprKind::Pipe(a, b) => {
            rewrite_expr(a, locals, type_params, pfx, own, aliases);
            rewrite_expr(b, locals, type_params, pfx, own, aliases);
        }
        ExprKind::Slice(base, start, end) => {
            rewrite_expr(base, locals, type_params, pfx, own, aliases);
            if let Some(s) = start {
                rewrite_expr(s, locals, type_params, pfx, own, aliases);
            }
            if let Some(e) = end {
                rewrite_expr(e, locals, type_params, pfx, own, aliases);
            }
        }
        ExprKind::Unary(_, inner) | ExprKind::Try(inner) | ExprKind::Old(inner) => {
            rewrite_expr(inner, locals, type_params, pfx, own, aliases);
        }
        ExprKind::ListLit(items, _) | ExprKind::TupleLit(items) => {
            for it in items {
                rewrite_expr(it, locals, type_params, pfx, own, aliases);
            }
        }
        ExprKind::MapLit(entries) => {
            for (k, v) in entries {
                rewrite_expr(k, locals, type_params, pfx, own, aliases);
                rewrite_expr(v, locals, type_params, pfx, own, aliases);
            }
        }
        ExprKind::Lambda(params, body) => {
            let mut inner_locals = locals.clone();
            for p in params.iter() {
                inner_locals.insert(p.clone());
            }
            rewrite_expr(body, &inner_locals, type_params, pfx, own, aliases);
        }
        ExprKind::Quantifier { var, start, end, body, .. } => {
            rewrite_expr(start, locals, type_params, pfx, own, aliases);
            rewrite_expr(end, locals, type_params, pfx, own, aliases);
            let mut inner_locals = locals.clone();
            inner_locals.insert(var.clone());
            rewrite_expr(body, &inner_locals, type_params, pfx, own, aliases);
        }
        ExprKind::If(c, t, e) => {
            rewrite_expr(c, locals, type_params, pfx, own, aliases);
            rewrite_expr(t, locals, type_params, pfx, own, aliases);
            if let Some(el) = e {
                rewrite_expr(el, locals, type_params, pfx, own, aliases);
            }
        }
        ExprKind::Match(scrut, arms) => {
            rewrite_expr(scrut, locals, type_params, pfx, own, aliases);
            for arm in arms {
                rewrite_pattern(&mut arm.pattern, pfx, own, aliases);
                let mut arm_locals = locals.clone();
                if let Pattern::Variant(_, _, binds) = &arm.pattern {
                    for b in binds {
                        arm_locals.insert(b.clone());
                    }
                }
                rewrite_stmts(&mut arm.stmts, &mut arm_locals, type_params, pfx, own, aliases);
                if let Some(v) = &mut arm.value {
                    rewrite_expr(v, &arm_locals, type_params, pfx, own, aliases);
                }
            }
        }
        ExprKind::Lock { mutex, binding, stmts, value, .. } => {
            rewrite_expr(mutex, locals, type_params, pfx, own, aliases);
            let mut lock_locals = locals.clone();
            lock_locals.insert(binding.clone());
            rewrite_stmts(stmts, &mut lock_locals, type_params, pfx, own, aliases);
            if let Some(v) = value {
                rewrite_expr(v, &lock_locals, type_params, pfx, own, aliases);
            }
        }
    }
}

fn rewrite_stmts(
    stmts: &mut [Stmt],
    locals: &mut HashSet<String>,
    type_params: &HashSet<String>,
    pfx: &str,
    own: &ModuleExportInfo,
    aliases: &HashMap<String, ModuleExportInfo>,
) {
    for s in stmts {
        match &mut s.kind {
            StmtKind::Let(name, _, ty_ann, e) | StmtKind::ScopedLet(name, _, ty_ann, e) => {
                if let Some(ty) = ty_ann {
                    rewrite_type(ty, type_params, pfx, own, aliases);
                }
                rewrite_expr(e, locals, type_params, pfx, own, aliases);
                locals.insert(name.clone());
            }
            StmtKind::LetTuple(binds, ty_ann, e) => {
                if let Some(ty) = ty_ann {
                    rewrite_type(ty, type_params, pfx, own, aliases);
                }
                rewrite_expr(e, locals, type_params, pfx, own, aliases);
                for b in binds {
                    locals.insert(b.name.clone());
                }
            }
            StmtKind::Assign(_, e) | StmtKind::Assert(e) | StmtKind::Expr(e) => {
                rewrite_expr(e, locals, type_params, pfx, own, aliases);
            }
            StmtKind::FieldAssign(base, _, val) => {
                rewrite_expr(base, locals, type_params, pfx, own, aliases);
                rewrite_expr(val, locals, type_params, pfx, own, aliases);
            }
            StmtKind::IndexAssign(base, idx, val) => {
                rewrite_expr(base, locals, type_params, pfx, own, aliases);
                rewrite_expr(idx, locals, type_params, pfx, own, aliases);
                rewrite_expr(val, locals, type_params, pfx, own, aliases);
            }
            StmtKind::CompoundAssign(target, _, val) => {
                match target {
                    CompoundTarget::Var(_) => {}
                    CompoundTarget::Field(base, _) => {
                        rewrite_expr(base, locals, type_params, pfx, own, aliases);
                    }
                    CompoundTarget::Index(base, idx) => {
                        rewrite_expr(base, locals, type_params, pfx, own, aliases);
                        rewrite_expr(idx, locals, type_params, pfx, own, aliases);
                    }
                }
                rewrite_expr(val, locals, type_params, pfx, own, aliases);
            }
            StmtKind::If(c, t, e) => {
                rewrite_expr(c, locals, type_params, pfx, own, aliases);
                let mut tl = locals.clone();
                rewrite_stmts(t, &mut tl, type_params, pfx, own, aliases);
                let mut el = locals.clone();
                rewrite_stmts(e, &mut el, type_params, pfx, own, aliases);
            }
            StmtKind::While(c, invs, b) => {
                rewrite_expr(c, locals, type_params, pfx, own, aliases);
                for inv in invs {
                    rewrite_expr(inv, locals, type_params, pfx, own, aliases);
                }
                let mut bl = locals.clone();
                rewrite_stmts(b, &mut bl, type_params, pfx, own, aliases);
            }
            StmtKind::WhileLet { pat, expr, body } => {
                rewrite_expr(expr, locals, type_params, pfx, own, aliases);
                rewrite_pattern(pat, pfx, own, aliases);
                let mut bl = locals.clone();
                if let Pattern::Variant(_, _, binds) = pat {
                    for b in binds {
                        bl.insert(b.clone());
                    }
                }
                rewrite_stmts(body, &mut bl, type_params, pfx, own, aliases);
            }
            StmtKind::For(var, iter, invs, b) => {
                rewrite_expr(iter, locals, type_params, pfx, own, aliases);
                let mut bl = locals.clone();
                bl.insert(var.clone());
                for inv in invs {
                    rewrite_expr(inv, &bl, type_params, pfx, own, aliases);
                }
                rewrite_stmts(b, &mut bl, type_params, pfx, own, aliases);
            }
            StmtKind::ForRange(var, start, end, _, invs, b) => {
                rewrite_expr(start, locals, type_params, pfx, own, aliases);
                rewrite_expr(end, locals, type_params, pfx, own, aliases);
                let mut bl = locals.clone();
                bl.insert(var.clone());
                for inv in invs {
                    rewrite_expr(inv, &bl, type_params, pfx, own, aliases);
                }
                rewrite_stmts(b, &mut bl, type_params, pfx, own, aliases);
            }
            StmtKind::Match(scrut, arms) => {
                rewrite_expr(scrut, locals, type_params, pfx, own, aliases);
                for arm in arms {
                    rewrite_pattern(&mut arm.pattern, pfx, own, aliases);
                    let mut al = locals.clone();
                    if let Pattern::Variant(_, _, binds) = &arm.pattern {
                        for b in binds {
                            al.insert(b.clone());
                        }
                    }
                    rewrite_stmts(&mut arm.body, &mut al, type_params, pfx, own, aliases);
                }
            }
            StmtKind::Handle(effect, provider, body) => {
                *effect = resolve_trait_name(effect, pfx, own, aliases);
                rewrite_expr(provider, locals, type_params, pfx, own, aliases);
                rewrite_stmts(body, &mut locals.clone(), type_params, pfx, own, aliases);
            }
            StmtKind::Arena(b) | StmtKind::Scope(b) | StmtKind::Defer(b) | StmtKind::Block(b) => {
                let mut bl = locals.clone();
                rewrite_stmts(b, &mut bl, type_params, pfx, own, aliases);
            }
            StmtKind::Lock { mutex, binding, body, .. } => {
                rewrite_expr(mutex, locals, type_params, pfx, own, aliases);
                let mut bl = locals.clone();
                bl.insert(binding.clone());
                rewrite_stmts(body, &mut bl, type_params, pfx, own, aliases);
            }
            StmtKind::Spawn(fname, args) => {
                rewrite_call_args(args, locals, type_params, pfx, own, aliases);
                if let Some((al, member)) = fname.split_once('.') {
                    if !locals.contains(al) {
                        if let Some(mod_info) = aliases.get(al) {
                            if let Some((mangled, _)) = mod_info.funcs.get(member) {
                                *fname = mangled.clone();
                            }
                        }
                    }
                } else if !pfx.is_empty() {
                    if let Some((mangled, _)) = own.funcs.get(fname.as_str()) {
                        *fname = mangled.clone();
                    }
                }
            }
            StmtKind::Return(Some(e)) => {
                rewrite_expr(e, locals, type_params, pfx, own, aliases);
            }
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
        }
    }
}

fn rewrite_func(
    f: &mut FuncDef,
    extra_type_params: &[String],
    pfx: &str,
    own: &ModuleExportInfo,
    aliases: &HashMap<String, ModuleExportInfo>,
    mangle_self_name: bool,
) {
    for need in &mut f.needs {
        let effect = if let Some((alias, member)) = need.split_once('.') {
            aliases.get(alias).and_then(|m| m.effects.get(member))
        } else {
            own.effects.get(need)
        };
        if let Some(effect) = effect {
            *need = effect.clone();
        }
    }

    if mangle_self_name && !pfx.is_empty() {
        f.name = format!("{pfx}{}", f.name);
    }
    mangle_module_tag(&mut f.module, pfx);
    let mut tps: HashSet<String> = f.type_params.iter().cloned().collect();
    for tp in extra_type_params {
        tps.insert(tp.clone());
    }
    for (_, bounds) in &mut f.type_bounds {
        for b in bounds.iter_mut() {
            *b = resolve_trait_name(b, pfx, own, aliases);
        }
    }
    let mut locals: HashSet<String> = HashSet::new();
    for p in &mut f.params {
        rewrite_type(&mut p.ty, &tps, pfx, own, aliases);
        locals.insert(p.name.clone());
    }
    rewrite_type(&mut f.ret, &tps, pfx, own, aliases);
    for req in &mut f.requires {
        rewrite_expr(req, &locals, &tps, pfx, own, aliases);
    }
    let mut ens_locals = locals.clone();
    ens_locals.insert("result".to_string());
    for ens in &mut f.ensures {
        rewrite_expr(ens, &ens_locals, &tps, pfx, own, aliases);
    }
    rewrite_stmts(&mut f.body, &mut locals, &tps, pfx, own, aliases);
}

fn rewrite_program(
    prog: &mut Program,
    pfx: &str,
    own: &ModuleExportInfo,
    aliases: &HashMap<String, ModuleExportInfo>,
    is_root: bool,
) {
    for s in &mut prog.structs {
        if !pfx.is_empty() {
            s.name = format!("{pfx}{}", s.name);
        }
        mangle_module_tag(&mut s.module, pfx);
        let tps: HashSet<String> = s.type_params.iter().cloned().collect();
        let empty_locals: HashSet<String> = HashSet::new();
        let mut field_locals: HashSet<String> = HashSet::new();
        for f in &mut s.fields {
            rewrite_type(&mut f.ty, &tps, pfx, own, aliases);
            if let Some(ref mut ja) = f.json {
                if let Some(ref mut def_expr) = ja.default {
                    rewrite_expr(def_expr, &empty_locals, &tps, pfx, own, aliases);
                }
            }
            field_locals.insert(f.name.clone());
        }
        for inv in &mut s.invariants {
            rewrite_expr(inv, &field_locals, &tps, pfx, own, aliases);
        }
    }
    let empty_tps: HashSet<String> = HashSet::new();
    for e in &mut prog.enums {
        if !pfx.is_empty() {
            e.name = format!("{pfx}{}", e.name);
        }
        mangle_module_tag(&mut e.module, pfx);
        for v in &mut e.variants {
            for ft in &mut v.fields {
                rewrite_type(ft, &empty_tps, pfx, own, aliases);
            }
        }
    }
    for tr in &mut prog.traits {
        if !pfx.is_empty() {
            tr.name = format!("{pfx}{}", tr.name);
        }
        mangle_module_tag(&mut tr.module, pfx);
        for m in &mut tr.methods {
            rewrite_func(m, &[], pfx, own, aliases, false);
        }
    }
    for imp in &mut prog.impls {
        mangle_module_tag(&mut imp.module, pfx);
        if let Some(ref mut tr_name) = imp.trait_name {
            *tr_name = resolve_trait_name(tr_name, pfx, own, aliases);
        }
        if let Some((mangled, _)) = resolve_type_name(&imp.struct_name, &empty_tps, pfx, own, aliases) {
            imp.struct_name = mangled;
        }
        let extra = imp.type_params.clone();
        for m in &mut imp.methods {
            rewrite_func(m, &extra, pfx, own, aliases, false);
        }
    }
    for f in &mut prog.funcs {
        rewrite_func(f, &[], pfx, own, aliases, true);
    }
    if is_root {
        for t in &mut prog.tests {
            let empty_locals: HashSet<String> = HashSet::new();
            for p in &mut t.providers {
                for a in &mut p.args {
                    rewrite_expr(a, &empty_locals, &empty_tps, pfx, own, aliases);
                }
            }
            let mut locals: HashSet<String> = HashSet::new();
            rewrite_stmts(&mut t.body, &mut locals, &empty_tps, pfx, own, aliases);
        }
        for fz in &mut prog.fuzzes {
            let mut locals: HashSet<String> = HashSet::new();
            for p in &mut fz.params {
                rewrite_type(&mut p.ty, &empty_tps, pfx, own, aliases);
                locals.insert(p.name.clone());
            }
            rewrite_stmts(&mut fz.body, &mut locals, &empty_tps, pfx, own, aliases);
        }
    }
    let _ = ast::demangle_module_name;
}
