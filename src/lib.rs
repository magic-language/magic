pub mod ast;
pub mod check;
pub mod fmt;
pub mod lexer;
pub mod merge;
pub mod mir;
pub mod mir_opt;
pub mod mir_regions;
pub mod modules;
pub mod mono;
pub mod parser;
pub mod skill;
pub mod wasm;

#[cfg(not(target_arch = "wasm32"))]
pub mod lsp;
#[cfg(not(target_arch = "wasm32"))]
pub mod pkg;
#[cfg(not(target_arch = "wasm32"))]
pub mod prove;
#[cfg(not(target_arch = "wasm32"))]
pub mod release_c;
#[cfg(not(target_arch = "wasm32"))]
pub mod sched;
#[cfg(not(target_arch = "wasm32"))]
pub mod sim;
#[cfg(not(target_arch = "wasm32"))]
pub mod vm;

#[cfg(target_arch = "wasm32")]
pub mod wasm_api;

pub fn escape_json(s: &str) -> String {
    use std::fmt::Write;

    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0'..='\u{1f}' => {
                let _ = write!(out, "\\u{:04x}", ch as u32);
            }
            _ => out.push(ch),
        }
    }
    out
}

pub fn collect_loop_invariants<'a>(stmts: &'a [ast::Stmt], out: &mut Vec<&'a ast::Expr>) {
    for s in stmts {
        match &s.kind {
            ast::StmtKind::While(_, invs, body) | ast::StmtKind::ForRange(_, _, _, _, invs, body) => {
                for inv in invs {
                    out.push(inv);
                }
                collect_loop_invariants(body, out);
            }
            ast::StmtKind::If(_, t, e) => {
                collect_loop_invariants(t, out);
                collect_loop_invariants(e, out);
            }
            ast::StmtKind::Arena(b)
            | ast::StmtKind::Scope(b)
            | ast::StmtKind::Handle(_, _, b)
            | ast::StmtKind::Block(b)
            | ast::StmtKind::Defer(b)
            | ast::StmtKind::For(_, _, _, b)
            | ast::StmtKind::WhileLet { body: b, .. }
            | ast::StmtKind::Lock { body: b, .. } => {
                collect_loop_invariants(b, out);
            }
            ast::StmtKind::Match(_, arms) => {
                for arm in arms {
                    collect_loop_invariants(&arm.body, out);
                }
            }
            _ => {}
        }
    }
}

pub fn uses_arena(stmts: &[ast::Stmt]) -> bool {
    for s in stmts {
        match &s.kind {
            ast::StmtKind::Arena(_) => return true,
            ast::StmtKind::If(_, t, e) => {
                if uses_arena(t) || uses_arena(e) {
                    return true;
                }
            }
            ast::StmtKind::While(_, _, b)
            | ast::StmtKind::WhileLet { body: b, .. }
            | ast::StmtKind::For(_, _, _, b)
            | ast::StmtKind::ForRange(_, _, _, _, _, b)
            | ast::StmtKind::Scope(b)
            | ast::StmtKind::Handle(_, _, b)
            | ast::StmtKind::Block(b)
            | ast::StmtKind::Lock { body: b, .. } => {
                if uses_arena(b) {
                    return true;
                }
            }
            ast::StmtKind::Match(_, arms) => {
                if arms.iter().any(|a| uses_arena(&a.body)) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

#[cfg(not(target_arch = "wasm32"))]
pub fn parse_file(path: &str) -> Result<ast::Program, String> {
    modules::parse_file(path)
}
