# Agents

An agent is a Markdown file in `.agents/agents`. The text below the front matter is its **entire** system prompt; nothing is added.

```markdown
---
name: api-builder
description: Builds and deploys small paid HTTP APIs. Returns the URL and test calls.
tools: [shell, edit]
skills: [x402]
mcp: [cloudflare]
agents: []
---
You build small HTTP APIs that other programs pay for per call.
Deploy early, then test from outside with a real request.
Report the public URL and the output of the test.
```

The evaluator writes such files for each task. It uses agents that exist already, so good ones pay off again. Your own files are never changed by design, but agents have a shell: keep `.agents` in git.

## Fields

Only the prompt is required.

| Field | Meaning | Default |
| --- | --- | --- |
| `name` | How others call it | File name |
| `description` | Tells other agents when to call it | |
| `tools` | Built-in [tools](/reference/tools) it may use | All |
| `skills` | [Skills](./skills) it may load | All |
| `mcp` | [MCP](./mcp) servers or `server/tool` | All |
| `agents` | Agents it may start | All |
| `model` | Another model of the same API | `OPENAI_MODEL` |
| `max_steps` | Model requests per assignment | 300 |
| `request` | One-line JSON merged into the API request | |
| `disabled` | `true` switches the agent off | `false` |

The four lists work the same way: leave one out to allow everything, `[]` allows nothing, `*` is a wildcard, `!name` excludes.

```yaml
mcp: [github, "cloudflare/kv_*", "!github/delete_*"]
request: {"reasoning": {"effort": "high"}}
```

## The evaluator

The evaluator is built in and improves with every version. To change it, edit `evaluator.md` in the web client under **Files**, or write it with `--init`. Then your file is used: change how strict it is, how it builds teams, or give it a stronger `model` than the others. Delete the file to get the original back.

The evaluator is read once, when the run starts. Agents can't soften their own judge while they work.

## Skip the evaluator

```sh
npx doordie --agent api-builder Add a health check
npx doordie --agent api-builder --no-eval Add a health check
```

The first command gives the task to your agent and still reviews the result. The second one does not review it.

## See what is sent

```sh
npx doordie --show api-builder
```

This prints the complete request: system prompt, tool definitions, and the facts about your machine that open every conversation.
