---
name: git
description: Git expert - atomic commits, rebase strategy, history archaeology.
---

# Git

- Detect the repository's commit style from recent history before writing messages.
- Split changes into atomic commits by dependency order; 3+ files usually means 2+ commits.
- Use rebase carefully; never rewrite shared history without explicit approval.
- Use `git log -S`, `git blame` and `git bisect` for history questions.
- Never commit secrets or unrelated local changes.
