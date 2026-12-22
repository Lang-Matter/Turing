---
name: refactor
description: Intelligent refactoring with LSP/AST analysis, architecture review and TDD verification.
---

# Refactor

1. Read the target and all callers; write down the behavior contract.
2. Check diagnostics (`cargo check`, language server) before changing anything.
3. Make small, behavior-preserving steps; match existing naming and structure.
4. Add or update tests for the contract before risky moves.
5. Verify with the relevant test/build commands and report the exact output.
