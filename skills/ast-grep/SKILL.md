---
name: ast-grep
description: Structural search and rewrite over syntax trees with ast-grep (sg).
---

# AST-Grep

Use `ast_grep_search` / `ast_grep_replace` tools (backed by the `sg` binary) when the target is a syntax pattern rather than literal text.
- Search: `ast_grep_search(pattern, path)`.
- Rewrite: `ast_grep_replace(pattern, rewrite, path)`; review the diff afterwards.
- If `sg` is not installed, fall back to grep for literals.
