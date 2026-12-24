# Skills

A skill is knowledge that an agent loads when it needs it. Until then it costs one line of context.

```
.agents/skills/x402/
  SKILL.md
  example-server.js
```

```markdown
---
name: x402
description: How to charge per API call with x402, with addresses we have verified.
---
Start from example-server.js in this folder.
...
```

The description decides whether an agent finds the skill, so say when it is useful. Other files in the folder can be anything; the agent is told where they are.

The format is the one of [agentskills.io](https://agentskills.io/specification), so skills written for other agents work here too.

The evaluator writes skills by itself when several agents need the same facts. To choose which agents may use one, see [Agents](./agents#fields).
