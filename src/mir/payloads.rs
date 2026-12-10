use super::*;
use std::borrow::Cow;
use std::collections::HashSet;

impl MirProgram {
    pub fn prune_unused_std(&mut self) {
        let is_std = |f: &MirFunc| f.source_file.as_deref().is_some_and(|s| s.starts_with("std/"));
        if !self.funcs.iter().any(is_std) {
            return;
        }
        let mut adj: HashMap<String, HashSet<String>> = HashMap::new();
        for f in &self.funcs {
            let mut calls = HashSet::new();
            crate::mir_opt::collect_calls_stmts(&f.body, &mut calls);
            adj.insert(f.name.clone(), calls);
        }
        let mut reachable: HashSet<String> = HashSet::new();
        let mut stack: Vec<String> = self
            .funcs
            .iter()
            .filter(|f| !is_std(f))
            .map(|f| f.name.clone())
            .collect();
        while let Some(name) = stack.pop() {
            if !reachable.insert(name.clone()) {
                continue;
            }
            if let Some(callees) = adj.get(&name) {
                for c in callees {
                    if !reachable.contains(c) {
                        stack.push(c.clone());
                    }
                }
            }
        }
        self.funcs.retain(|f| !is_std(f) || reachable.contains(&f.name));
    }

    pub fn for_build(&self, optimize: bool) -> Cow<'_, Self> {
        let mut program = Cow::Borrowed(self);
        if self.funcs.iter().any(|f| f.source_file.as_deref().is_some_and(|s| s.starts_with("std/"))) {
            program.to_mut().prune_unused_std();
        }
        if optimize {
            crate::mir_opt::optimize(program.to_mut());
            if program.funcs.iter().any(|f| f.source_file.as_deref().is_some_and(|s| s.starts_with("std/"))) {
                program.to_mut().prune_unused_std();
            }
        }
        program
    }
}
