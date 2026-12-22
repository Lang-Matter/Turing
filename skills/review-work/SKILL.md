---
name: review-work
description: Post-implementation gate review - manual QA on the real surface plus one adversarial gate reviewer.
---

# Review Work

1. Restate the goal and acceptance criteria.
2. Run manual QA on the real user-facing surface; capture concrete evidence (commands, screenshots, outputs).
3. Launch one gate reviewer that was not the author. It audits: goal fit, constraints, code quality, security, missed context, QA evidence.
4. Resolve every finding; re-run checks after fixes.
5. PASS only on a clean QA matrix plus an explicit APPROVE verdict.
