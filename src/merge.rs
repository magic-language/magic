use std::collections::HashMap;

use crate::fmt::{self, ItemBucket, RenderedItem, RenderedPayload};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeOutcome {
    Clean(String),
    Conflict(String),
    Fallback(String),
}

struct MergedEntry {
    bucket: ItemBucket,
    is_extern: bool,
    text: String,
}

impl MergedEntry {
    fn from_item(item: &RenderedItem) -> Self {
        Self {
            bucket: item.bucket,
            is_extern: item.is_extern,
            text: item.text.clone(),
        }
    }
}

fn validate_and_dedup(items: Vec<RenderedItem>) -> Result<Vec<RenderedItem>, String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<RenderedItem> = Vec::with_capacity(items.len());
    for mut item in items {
        if let Some(&prev_idx) = seen.get(&item.key) {
            if item.bucket == ItemBucket::Import && out[prev_idx].text == item.text {
                continue;
            }
            return Err(format!("duplicate symbol key `{}`", item.key));
        }
        item.payload = match item.payload {
            RenderedPayload::Leaf => RenderedPayload::Leaf,
            RenderedPayload::Impl {
                header,
                methods,
                footer,
                close,
            } => RenderedPayload::Impl {
                header,
                methods: validate_and_dedup(methods)?,
                footer,
                close,
            },
            RenderedPayload::Module {
                header,
                items: children,
                footer,
                close,
            } => RenderedPayload::Module {
                header,
                items: validate_and_dedup(children)?,
                footer,
                close,
            },
        };
        seen.insert(item.key.clone(), out.len());
        out.push(item);
    }
    Ok(out)
}

fn format_conflict(ours: Option<&str>, theirs: Option<&str>) -> String {
    let mut out = String::new();
    out.push_str("<<<<<<< ours\n");
    if let Some(o) = ours {
        out.push_str(o);
        if !o.is_empty() && !o.ends_with('\n') {
            out.push('\n');
        }
    }
    out.push_str("=======\n");
    if let Some(t) = theirs {
        out.push_str(t);
        if !t.is_empty() && !t.ends_with('\n') {
            out.push('\n');
        }
    }
    out.push_str(">>>>>>> theirs\n");
    out
}

fn merge_str_3way<'a>(base: Option<&'a str>, ours: &'a str, theirs: &'a str) -> Result<&'a str, ()> {
    if ours == theirs {
        return Ok(ours);
    }
    if let Some(b) = base {
        if ours == b {
            return Ok(theirs);
        }
        if theirs == b {
            return Ok(ours);
        }
    }
    Err(())
}

fn join_entries(entries: &[MergedEntry], is_top_level: bool) -> String {
    let mut out = String::new();
    let mut prev_was_import = false;
    let mut prev_was_extern = false;
    for (idx, e) in entries.iter().enumerate() {
        let is_import = e.bucket == ItemBucket::Import;
        let is_extern = e.is_extern;
        if idx > 0 {
            if is_top_level {
                if !(prev_was_import && is_import) && !(prev_was_extern && is_extern) {
                    out.push('\n');
                }
            } else {
                out.push('\n');
            }
        }
        out.push_str(&e.text);
        prev_was_import = is_import;
        prev_was_extern = is_extern;
    }
    out
}

fn merge_container(
    base_parts: Option<(&str, &[RenderedItem], &str, &str)>,
    ours_parts: (&str, &[RenderedItem], &str, &str),
    theirs_parts: (&str, &[RenderedItem], &str, &str),
    ours_full: &str,
    theirs_full: &str,
) -> (String, bool) {
    let (b_hdr, b_items, b_ftr, b_cls) = match base_parts {
        Some((h, it, f, c)) => (Some(h), it, Some(f), Some(c)),
        None => (None, &[][..], None, None),
    };
    let (o_hdr, o_items, o_ftr, o_cls) = ours_parts;
    let (t_hdr, t_items, t_ftr, t_cls) = theirs_parts;
    let Ok(merged_hdr) = merge_str_3way(b_hdr, o_hdr, t_hdr) else {
        return (format_conflict(Some(ours_full), Some(theirs_full)), true);
    };
    let Ok(merged_cls) = merge_str_3way(b_cls, o_cls, t_cls) else {
        return (format_conflict(Some(ours_full), Some(theirs_full)), true);
    };
    let (entries, mut has_conflict) = merge_item_list(b_items, o_items, t_items, false);
    let mut out = String::new();
    out.push_str(merged_hdr);
    out.push_str(&join_entries(&entries, false));
    match merge_str_3way(b_ftr, o_ftr, t_ftr) {
        Ok(ftr) => out.push_str(ftr),
        Err(()) => {
            has_conflict = true;
            out.push_str(&format_conflict(
                if o_ftr.is_empty() { None } else { Some(o_ftr) },
                if t_ftr.is_empty() { None } else { Some(t_ftr) },
            ));
        }
    }
    out.push_str(merged_cls);
    (out, has_conflict)
}

fn merge_same_key_pair(
    base: Option<&RenderedItem>,
    ours: &RenderedItem,
    theirs: &RenderedItem,
) -> (MergedEntry, bool) {
    match (&ours.payload, &theirs.payload) {
        (
            RenderedPayload::Impl {
                header: oh,
                methods: om,
                footer: of,
                close: oc,
            },
            RenderedPayload::Impl {
                header: th,
                methods: tm,
                footer: tf,
                close: tc,
            },
        ) => {
            let bp = match base {
                Some(RenderedItem {
                    payload:
                        RenderedPayload::Impl {
                            header: bh,
                            methods: bm,
                            footer: bf,
                            close: bc,
                        },
                    ..
                }) => Some((bh.as_str(), bm.as_slice(), bf.as_str(), bc.as_str())),
                None => None,
                Some(_) => {
                    return (
                        MergedEntry {
                            bucket: ours.bucket,
                            is_extern: ours.is_extern,
                            text: format_conflict(Some(&ours.text), Some(&theirs.text)),
                        },
                        true,
                    );
                }
            };
            let (text, conflict) = merge_container(
                bp,
                (oh.as_str(), om.as_slice(), of.as_str(), oc.as_str()),
                (th.as_str(), tm.as_slice(), tf.as_str(), tc.as_str()),
                &ours.text,
                &theirs.text,
            );
            (
                MergedEntry {
                    bucket: ours.bucket,
                    is_extern: false,
                    text,
                },
                conflict,
            )
        }
        (
            RenderedPayload::Module {
                header: oh,
                items: oi,
                footer: of,
                close: oc,
            },
            RenderedPayload::Module {
                header: th,
                items: ti,
                footer: tf,
                close: tc,
            },
        ) => {
            let bp = match base {
                Some(RenderedItem {
                    payload:
                        RenderedPayload::Module {
                            header: bh,
                            items: bi,
                            footer: bf,
                            close: bc,
                        },
                    ..
                }) => Some((bh.as_str(), bi.as_slice(), bf.as_str(), bc.as_str())),
                None => None,
                Some(_) => {
                    return (
                        MergedEntry {
                            bucket: ours.bucket,
                            is_extern: ours.is_extern,
                            text: format_conflict(Some(&ours.text), Some(&theirs.text)),
                        },
                        true,
                    );
                }
            };
            let (text, conflict) = merge_container(
                bp,
                (oh.as_str(), oi.as_slice(), of.as_str(), oc.as_str()),
                (th.as_str(), ti.as_slice(), tf.as_str(), tc.as_str()),
                &ours.text,
                &theirs.text,
            );
            (
                MergedEntry {
                    bucket: ours.bucket,
                    is_extern: false,
                    text,
                },
                conflict,
            )
        }
        _ => (
            MergedEntry {
                bucket: ours.bucket,
                is_extern: ours.is_extern && theirs.is_extern,
                text: format_conflict(Some(&ours.text), Some(&theirs.text)),
            },
            true,
        ),
    }
}

fn merge_item_list(
    base: &[RenderedItem],
    ours: &[RenderedItem],
    theirs: &[RenderedItem],
    is_top_level: bool,
) -> (Vec<MergedEntry>, bool) {
    let base_map: HashMap<&str, &RenderedItem> = base.iter().map(|i| (i.key.as_str(), i)).collect();
    let ours_map: HashMap<&str, &RenderedItem> = ours.iter().map(|i| (i.key.as_str(), i)).collect();
    let theirs_map: HashMap<&str, &RenderedItem> =
        theirs.iter().map(|i| (i.key.as_str(), i)).collect();

    let mut has_conflict = false;
    let mut merged: Vec<MergedEntry> = Vec::with_capacity(ours.len() + theirs.len());

    for o in ours {
        let b_opt = base_map.get(o.key.as_str()).copied();
        let t_opt = theirs_map.get(o.key.as_str()).copied();
        match (b_opt, t_opt) {
            (None, None) => {
                merged.push(MergedEntry::from_item(o));
            }
            (None, Some(t)) => {
                if o.text == t.text {
                    merged.push(MergedEntry::from_item(o));
                } else {
                    let (entry, conflict) = merge_same_key_pair(None, o, t);
                    if conflict {
                        has_conflict = true;
                    }
                    merged.push(entry);
                }
            }
            (Some(b), Some(t)) => {
                if o.text == t.text {
                    merged.push(MergedEntry::from_item(o));
                } else if o.text == b.text {
                    merged.push(MergedEntry::from_item(t));
                } else if t.text == b.text {
                    merged.push(MergedEntry::from_item(o));
                } else {
                    let (entry, conflict) = merge_same_key_pair(Some(b), o, t);
                    if conflict {
                        has_conflict = true;
                    }
                    merged.push(entry);
                }
            }
            (Some(b), None) => {
                if o.text != b.text {
                    has_conflict = true;
                    merged.push(MergedEntry {
                        bucket: o.bucket,
                        is_extern: o.is_extern,
                        text: format_conflict(Some(&o.text), None),
                    });
                }
            }
        }
    }

    let mut theirs_imports = Vec::new();
    let mut theirs_decls = Vec::new();
    let mut theirs_tests = Vec::new();
    for t in theirs {
        if ours_map.contains_key(t.key.as_str()) {
            continue;
        }
        let b_opt = base_map.get(t.key.as_str()).copied();
        let entry = match b_opt {
            None => MergedEntry::from_item(t),
            Some(b) => {
                if t.text == b.text {
                    continue;
                }
                has_conflict = true;
                MergedEntry {
                    bucket: t.bucket,
                    is_extern: t.is_extern,
                    text: format_conflict(None, Some(&t.text)),
                }
            }
        };
        match entry.bucket {
            ItemBucket::Import => theirs_imports.push(entry),
            ItemBucket::Decl => theirs_decls.push(entry),
            ItemBucket::TestOrFuzz => theirs_tests.push(entry),
        }
    }

    if !theirs_imports.is_empty() {
        let pos = merged
            .iter()
            .rposition(|e| e.bucket == ItemBucket::Import)
            .map(|i| i + 1)
            .unwrap_or(0);
        merged.splice(pos..pos, theirs_imports);
    }
    if !theirs_decls.is_empty() {
        let pos = if is_top_level {
            merged
                .iter()
                .rposition(|e| e.bucket == ItemBucket::Decl)
                .map(|i| i + 1)
                .or_else(|| {
                    merged
                        .iter()
                        .rposition(|e| e.bucket == ItemBucket::Import)
                        .map(|i| i + 1)
                })
                .unwrap_or(0)
        } else {
            merged
                .iter()
                .rposition(|e| e.bucket == ItemBucket::Decl)
                .map(|i| i + 1)
                .unwrap_or(0)
        };
        merged.splice(pos..pos, theirs_decls);
    }
    if !theirs_tests.is_empty() {
        merged.extend(theirs_tests);
    }

    (merged, has_conflict)
}

pub fn merge_sources(base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    let base_prog = match fmt::render_program_items(base) {
        Ok(p) => p,
        Err(e) => return MergeOutcome::Fallback(format!("base parse failed: {e}")),
    };
    let ours_prog = match fmt::render_program_items(ours) {
        Ok(p) => p,
        Err(e) => return MergeOutcome::Fallback(format!("ours parse failed: {e}")),
    };
    let theirs_prog = match fmt::render_program_items(theirs) {
        Ok(p) => p,
        Err(e) => return MergeOutcome::Fallback(format!("theirs parse failed: {e}")),
    };

    let base_items = match validate_and_dedup(base_prog.items) {
        Ok(v) => v,
        Err(e) => return MergeOutcome::Fallback(format!("base {e}")),
    };
    let ours_items = match validate_and_dedup(ours_prog.items) {
        Ok(v) => v,
        Err(e) => return MergeOutcome::Fallback(format!("ours {e}")),
    };
    let theirs_items = match validate_and_dedup(theirs_prog.items) {
        Ok(v) => v,
        Err(e) => return MergeOutcome::Fallback(format!("theirs {e}")),
    };

    let (entries, mut has_conflict) = merge_item_list(&base_items, &ours_items, &theirs_items, true);
    let mut out = join_entries(&entries, true);

    match merge_str_3way(
        Some(base_prog.trailing.as_str()),
        ours_prog.trailing.as_str(),
        theirs_prog.trailing.as_str(),
    ) {
        Ok(tr) => out.push_str(tr),
        Err(()) => {
            has_conflict = true;
            if !out.is_empty() && !out.ends_with("\n\n") {
                out.push('\n');
            }
            out.push_str(&format_conflict(
                if ours_prog.trailing.is_empty() {
                    None
                } else {
                    Some(ours_prog.trailing.as_str())
                },
                if theirs_prog.trailing.is_empty() {
                    None
                } else {
                    Some(theirs_prog.trailing.as_str())
                },
            ));
        }
    }

    if has_conflict {
        MergeOutcome::Conflict(out)
    } else {
        match fmt::format_source(&out) {
            Ok(canonical) => MergeOutcome::Clean(canonical),
            Err(e) => MergeOutcome::Fallback(format!("merged format check failed: {e}")),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn git_merge_file_fallback(base_path: &str, ours_path: &str, theirs_path: &str) -> i32 {
    use std::fs;
    use std::process::Command;

    match Command::new("git")
        .args([
            "merge-file",
            "-L",
            "ours",
            "-L",
            "base",
            "-L",
            "theirs",
            ours_path,
            base_path,
            theirs_path,
        ])
        .status()
    {
        Ok(status) => {
            if status.success() {
                0
            } else {
                1
            }
        }
        Err(_) => {
            let ours_txt = fs::read_to_string(ours_path).unwrap_or_default();
            let theirs_txt = fs::read_to_string(theirs_path).unwrap_or_default();
            let conflict = format_conflict(Some(&ours_txt), Some(&theirs_txt));
            let _ = fs::write(ours_path, conflict);
            1
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn run_merge_driver(rest: &[String]) {
    use std::fs;
    use std::process;

    if rest.len() != 3 {
        eprintln!("usage: magic merge-driver <base> <ours> <theirs>");
        process::exit(2);
    }
    let base_path = &rest[0];
    let ours_path = &rest[1];
    let theirs_path = &rest[2];

    let (Ok(base), Ok(ours), Ok(theirs)) = (
        fs::read_to_string(base_path),
        fs::read_to_string(ours_path),
        fs::read_to_string(theirs_path),
    ) else {
        process::exit(git_merge_file_fallback(base_path, ours_path, theirs_path));
    };

    match merge_sources(&base, &ours, &theirs) {
        MergeOutcome::Clean(merged) => {
            if let Err(e) = fs::write(ours_path, merged) {
                eprintln!("magic merge-driver error: cannot write {ours_path}: {e}");
                process::exit(1);
            }
            process::exit(0);
        }
        MergeOutcome::Conflict(merged) => {
            if let Err(e) = fs::write(ours_path, merged) {
                eprintln!("magic merge-driver error: cannot write {ours_path}: {e}");
                process::exit(1);
            }
            process::exit(1);
        }
        MergeOutcome::Fallback(_) => {
            process::exit(git_merge_file_fallback(base_path, ours_path, theirs_path));
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn run_init_git(rest: &[String]) {
    use std::fs;
    use std::path::PathBuf;
    use std::process::{self, Command};

    if !rest.is_empty() {
        eprintln!("usage: magic init-git");
        process::exit(2);
    }

    let top_out = match Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .output()
    {
        Ok(o) => o,
        Err(e) => {
            eprintln!("magic init-git: cannot run git: {e}");
            process::exit(1);
        }
    };
    if !top_out.status.success() {
        eprintln!("magic init-git: not inside a git repository (run `git init` first)");
        process::exit(1);
    }
    let root_str = String::from_utf8_lossy(&top_out.stdout).trim().to_string();
    if root_str.is_empty() {
        eprintln!("magic init-git: unable to determine git repository root");
        process::exit(1);
    }
    let root = PathBuf::from(&root_str);
    let attrs_path = root.join(".gitattributes");
    let existing = match fs::read_to_string(&attrs_path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => {
            eprintln!("magic init-git: cannot read {}: {e}", attrs_path.display());
            process::exit(1);
        }
    };
    let already = existing.lines().any(|line| {
        let mut parts = line.split_whitespace();
        parts.next() == Some("*.mg") && parts.any(|tok| tok == "merge=magic")
    });
    if !already {
        let mut updated = existing;
        if !updated.is_empty() && !updated.ends_with('\n') {
            updated.push('\n');
        }
        updated.push_str("*.mg merge=magic\n");
        if let Err(e) = fs::write(&attrs_path, updated) {
            eprintln!("magic init-git: cannot write {}: {e}", attrs_path.display());
            process::exit(1);
        }
    }

    let cfg_name = Command::new("git")
        .args([
            "-C",
            &root_str,
            "config",
            "merge.magic.name",
            "Magic AST commutative merge driver",
        ])
        .status();
    if !cfg_name.is_ok_and(|s| s.success()) {
        eprintln!("magic init-git: failed to set git config merge.magic.name");
        process::exit(1);
    }
    let cfg_driver = Command::new("git")
        .args([
            "-C",
            &root_str,
            "config",
            "merge.magic.driver",
            "magic merge-driver %O %A %B",
        ])
        .status();
    if !cfg_driver.is_ok_and(|s| s.success()) {
        eprintln!("magic init-git: failed to set git config merge.magic.driver");
        process::exit(1);
    }

    println!(
        "magic init-git ok: configured {} and git merge.magic.driver",
        attrs_path.display()
    );
}

#[cfg(test)]
mod tests {
    use super::{MergeOutcome, merge_sources};

    #[test]
    fn merges_parallel_imports_decls_and_tests() {
        let base = "fn base_fn() -> i64 {\n    return 1\n}\n";
        let ours = "import std/json as json\n\nfn base_fn() -> i64 {\n    return 1\n}\n\nfn a() -> str {\n    return json.escape(\"a\")\n}\n\ntest \"a\" {\n    assert a() == \"a\"\n}\n";
        let theirs = "import std/crypto as crypto\n\nfn base_fn() -> i64 {\n    return 1\n}\n\nfn b() -> str {\n    return crypto.sha256_hex(\"b\")\n}\n\ntest \"b\" {\n    assert b().len() == 64\n}\n";
        match merge_sources(base, ours, theirs) {
            MergeOutcome::Clean(out) => {
                assert!(out.contains("import std/json as json\nimport std/crypto as crypto\n"));
                assert!(out.contains("fn a()"));
                assert!(out.contains("fn b()"));
                assert!(out.contains("test \"a\""));
                assert!(out.contains("test \"b\""));
                let pos_imp = out.find("import std/crypto").unwrap();
                let pos_fn = out.find("fn b()").unwrap();
                let pos_test = out.find("test \"b\"").unwrap();
                assert!(pos_imp < pos_fn && pos_fn < pos_test);
                assert_eq!(crate::fmt::format_source(&out).unwrap(), out);
            }
            other => panic!("expected clean merge, got {other:?}"),
        }
    }

    #[test]
    fn merges_same_impl_methods_and_nested_module_impl() {
        let base = "module core {\n    struct S {\n        v: i64\n    }\n\n    impl S {\n        fn get(self) -> i64 {\n            return self.v\n        }\n    }\n}\n";
        let ours = "module core {\n    struct S {\n        v: i64\n    }\n\n    impl S {\n        fn get(self) -> i64 {\n            return self.v\n        }\n\n        fn inc(self) -> i64 {\n            return self.v + 1\n        }\n    }\n}\n";
        let theirs = "module core {\n    struct S {\n        v: i64\n    }\n\n    impl S {\n        fn get(self) -> i64 {\n            return self.v\n        }\n\n        fn dec(self) -> i64 {\n            return self.v - 1\n        }\n    }\n}\n";
        match merge_sources(base, ours, theirs) {
            MergeOutcome::Clean(out) => {
                assert!(out.contains("fn get(self)"));
                assert!(out.contains("fn inc(self)"));
                assert!(out.contains("fn dec(self)"));
                assert_eq!(crate::fmt::format_source(&out).unwrap(), out);
            }
            other => panic!("expected clean merge, got {other:?}"),
        }
    }

    #[test]
    fn whitespace_reformat_does_not_conflict() {
        let base = "fn f(x: i64) -> i64 { return x + 1; }\n";
        let ours = "fn f(x: i64) -> i64 {\n    return x + 1\n}\n\nfn g() -> i64 {\n    return 2\n}\n";
        let theirs = "fn f(x: i64) -> i64 { return x + 9; }\n";
        match merge_sources(base, ours, theirs) {
            MergeOutcome::Clean(out) => {
                assert!(out.contains("return x + 9"));
                assert!(out.contains("fn g()"));
            }
            other => panic!("expected clean merge, got {other:?}"),
        }
    }

    #[test]
    fn catches_same_method_conflict_inside_impl() {
        let base = "struct A {\n    x: i64\n}\n\nimpl A {\n    fn calc(self) -> i64 {\n        return self.x\n    }\n}\n";
        let ours = "struct A {\n    x: i64\n}\n\nimpl A {\n    fn calc(self) -> i64 {\n        return self.x + 1\n    }\n\n    fn only_o(self) -> i64 {\n        return 1\n    }\n}\n";
        let theirs = "struct A {\n    x: i64\n}\n\nimpl A {\n    fn calc(self) -> i64 {\n        return self.x + 2\n    }\n\n    fn only_t(self) -> i64 {\n        return 2\n    }\n}\n";
        match merge_sources(base, ours, theirs) {
            MergeOutcome::Conflict(out) => {
                assert!(out.contains("<<<<<<< ours"));
                assert!(out.contains("======="));
                assert!(out.contains(">>>>>>> theirs"));
                assert!(out.contains("return self.x + 1"));
                assert!(out.contains("return self.x + 2"));
                assert!(out.contains("fn only_o(self)"));
                assert!(out.contains("fn only_t(self)"));
            }
            other => panic!("expected conflict, got {other:?}"),
        }
    }

    #[test]
    fn catches_modify_delete_both_directions() {
        let base = "fn keep() -> i64 {\n    return 1\n}\n\nfn drop_me() -> i64 {\n    return 2\n}\n";
        let ours_del = "fn keep() -> i64 {\n    return 1\n}\n";
        let theirs_mod = "fn keep() -> i64 {\n    return 1\n}\n\nfn drop_me() -> i64 {\n    return 99\n}\n";
        match merge_sources(base, ours_del, theirs_mod) {
            MergeOutcome::Conflict(out) => {
                assert!(out.contains("<<<<<<< ours\n=======\nfn drop_me()"));
                assert!(out.contains("return 99"));
            }
            other => panic!("expected conflict, got {other:?}"),
        }
        match merge_sources(base, theirs_mod, ours_del) {
            MergeOutcome::Conflict(out) => {
                assert!(out.contains("<<<<<<< ours\nfn drop_me()"));
                assert!(out.contains("=======\n>>>>>>> theirs"));
            }
            other => panic!("expected conflict, got {other:?}"),
        }
    }

    #[test]
    fn falls_back_on_duplicate_keys_or_parse_error() {
        let base = "fn a() -> i64 {\n    return 1\n}\n";
        let dup = "fn a() -> i64 {\n    return 1\n}\n\nfn a() -> i64 {\n    return 2\n}\n";
        assert!(matches!(merge_sources(base, dup, base), MergeOutcome::Fallback(_)));
        assert!(matches!(merge_sources(base, "fn broken(", base), MergeOutcome::Fallback(_)));
    }

    #[test]
    fn preserves_attached_comments_on_merge() {
        let slash = format!("{}{}", '/', '/');
        let base = format!("{slash} base doc\nfn base_fn() -> i64 {{\n    return 1\n}}\n");
        let ours = format!("{slash} base doc\nfn base_fn() -> i64 {{\n    return 1\n}}\n\n{slash} ours doc\nfn a() -> i64 {{\n    return 2\n}}\n");
        let theirs = format!("{slash} base doc\nfn base_fn() -> i64 {{\n    return 1\n}}\n\n{slash} theirs doc\nfn b() -> i64 {{\n    return 3\n}}\n");
        match merge_sources(&base, &ours, &theirs) {
            MergeOutcome::Clean(out) => {
                assert!(out.contains(&format!("{slash} base doc\nfn base_fn")));
                assert!(out.contains(&format!("{slash} ours doc\nfn a")));
                assert!(out.contains(&format!("{slash} theirs doc\nfn b")));
            }
            other => panic!("expected clean merge, got {other:?}"),
        }
    }
}
