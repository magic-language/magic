# AST-Aware Git Merge Driver

Magic ships with a built-in AST-aware commutative 3-way Git merge driver so contributors editing the same `.mg` file (appending imports, functions, structs, enums, traits, `impl` methods, `module` items, tests, or fuzz blocks) merge cleanly without false line-based conflicts.

## Quick Setup

Run inside any Git repository:

```sh
magic init-git
```

This idempotently:
1. Appends `*.mg merge=magic` to `.gitattributes` at the repository root.
2. Configures local Git settings:
   - `merge.magic.name = "Magic AST commutative merge driver"`
   - `merge.magic.driver = "magic merge-driver %O %A %B"`

Commit `.gitattributes` to share the attribute mapping. Each contributor runs `magic init-git` once to register the local driver.

## How `magic merge-driver` Works

Git invokes `magic merge-driver <base> <ours> <theirs>` whenever both branches modify the same `.mg` file:

- **Canonical symbol keys:** Every top-level declaration is keyed deterministically (`import:<path>:<alias>`, `fn:<name>`, `struct:<name>`, `enum:<name>`, `trait:<name>`, `impl:<trait_or_empty>:<type>`, `module:<name>`, `test:<name>`, `fuzz:<name>`).
- **Formatting-insensitive comparison:** Each item is compared in canonical `magic fmt` form so pure whitespace or reformatting differences never cause spurious conflicts.
- **Recursive `impl` and `module` merging:** Divergent edits to different methods inside the same `impl` block or different items inside the same `module` block merge cleanly.
- **Deterministic order & canonical output:** Preserves `ours` ordering, inserts newly added items from `theirs` in relative order (imports at top, declarations in the middle, tests/fuzzes at bottom), and formats clean merges canonically so they pass `magic fmt --check`.
- **Safe conflict handling & fallback:** True divergent edits to the same symbol or modify/delete conflicts emit standard `<<<<<<< ours` / `=======` / `>>>>>>> theirs` markers scoped only to the conflicting symbol and exit `1`. If any input fails to parse or contains duplicate non-import keys in the same scope, Magic safely delegates to `git merge-file` rather than dropping code.
