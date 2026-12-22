---
name: moore-automaton
description: Model sessions as Moore automata, inspect state/output transitions and drive reverse-drive verbs.
---

# Moore Automaton

A session is a Moore machine `(Q, Sigma, delta, lambda, q0)`: output `lambda(q)` depends only on the current state.

States: idle (ready), thinking (reasoning), calling_tool (tool_call), awaiting_tool (tool_result), reviewing (review), complete (done), error (error), frozen (held).

- Use `/moore status` or `moore_status` to inspect state, output, events, snapshots and recent transitions.
- Use `/moore snapshot <label>` before risky work.
- `freeze` holds all transitions; `resume` releases; `rewind [n|snapshot]` rolls back; `replay` re-emits transitions from the last snapshot.
- `/moore dot` prints the Mermaid and Graphviz state diagrams.
