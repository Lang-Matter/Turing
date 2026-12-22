---
name: remove-ai-slops
description: Removes AI-generated code smells and junk tests while preserving behavior.
---

# Remove AI Slops

1. Inspect the diff first; list candidate smells.
2. Cut verbose or redundant comments that restate code; keep only comments explaining why (invariants, math, security).
3. Cut redundant error handling, over-abstracted one-use helpers and generic AI phrasing.
4. Remove junk tests: prose pins, source greps, copied inventories, mock echoes. Keep tests that can fail for a real reason.
5. Run the relevant tests/build after each batch. Never weaken a test to make it pass.
