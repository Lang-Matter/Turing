---
name: team-mode
description: Experimental lead + member coordination with mailbox and shared tasks.
---

# Team Mode

Experimental; opt in by enabling `plugin-team-mode`.
- `team_create(goal, members)` creates the roster.
- `team_send(member, message)` queues mailbox messages.
- `team_status` shows goal, members and message count.
Limits: lead + up to 8 members; do not nest teams.
