# Settings

`npx doordie --init` writes `.agents/doordie.json` with all defaults. You can also create it yourself with only the values you want to change.

```json
{
  "model": "some/model",
  "limits": { "cost_usd": 5, "rounds": 20 },
  "disable": ["tool:view", "mcp:cloudflare/delete_*"]
}
```

## Switch things off

`disable` takes patterns of the form `kind:name`. `--disable` does the same for one run.

| Pattern | Switches off |
| --- | --- |
| `tool:view` | A built-in tool |
| `agent:old-*` | All agents whose names start with `old-` |
| `skill:x402` | A skill |
| `mcp:github` | An MCP server |
| `mcp:github/delete_*` | Some tools of a server |

## Limits

0 means no limit for `rounds`, `minutes`, `cost_usd` and `tokens`.

| Key | Default | Meaning |
| --- | --- | --- |
| `rounds` | 0 | Rounds until the run stops |
| `minutes` | 0 | Time |
| `cost_usd` | 0 | Cost, if the API reports it |
| `tokens` | 0 | Input and output tokens |
| `steps` | 300 | Model requests per agent and assignment, at least 1 |
| `depth` | 3 | Levels of subagents |
| `parallel` | 8 | Agents that work at the same time |
| `retries` | 30 | Attempts after network errors and rate limits |
| `request_seconds` | 900 | Time for one model request |
| `context_tokens` | 128000 | Context of the model; at 85 % the agent [summarizes](/guide/long-runs#memory). 0: only when the API refuses a request as too long |
| `keep_tokens` | 20000 | Latest messages that a summary leaves as they are, at most a quarter of the context |
| `output_chars` | 16000 | Tool output shown to the model; the rest stays in a file |
| `shell_seconds` | 120 | Time until a command moves to the background |
| `shell_seconds_max` | 600 | The longest wait an agent can ask for |
| `shell_output_mb` | 100 | A command that prints more is stopped |

## Other keys

| Key | Meaning |
| --- | --- |
| `model` | Used instead of `OPENAI_MODEL` |
| `docker` | `false` works [without Docker](/guide/safety#without-docker) |
| `docker_image` | Image instead of `richage/doordie` in the version of the program |
| `web` | `false` starts no [page in the browser](/guide/start#in-the-browser) |
| `vision_model` | Used by the `view` tool |
| `request` | JSON merged into every API request, for example `{"temperature": 0}` |
| `shell` | Program and arguments of the shell, for example `["zsh", "-c"]` |
| `prompts` | Every message that doordie itself sends to agents |
| `tools` | Descriptions and parameters of the built-in tools |

Texts can be a string or a list of lines. Placeholders in double braces are filled in when the text is used.

## Files

| Path in `.agents` | Content | Commit it? |
| --- | --- | --- |
| `agents/NAME.md` | [Agents](/guide/agents) | Yes |
| `skills/NAME/SKILL.md` | [Skills](/guide/skills) | Yes |
| `mcp.json` | [MCP servers](/guide/mcp) | Yes, without secrets |
| `doordie.json` | Settings | Yes |
| `auth/` | Sign-ins to MCP servers | No, ignored by git |
| `runs/` | Conversations, notes and output of each run | No, ignored by git |
