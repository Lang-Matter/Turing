---
name: hyperplan
description: Adversarial multi-agent planning with hostile cross-critique before a plan is formalized.
---

# Hyperplan

Use when the cost of a wrong plan is high.

1. State the goal, constraints, non-goals and evidence available.
2. Draft the plan with explicit decisions (what, where, why, verification, rollback).
3. Red-team the draft from at least two hostile roles: an implementer who has to build it and a reviewer who has to break it (edge cases, failure paths, security, concurrency, Windows behavior, missing verification).
4. Resolve every disagreement into a decision; never leave open questions unassigned.
5. Return the final decision-complete plan with numbered steps, file paths, checks and risks.
