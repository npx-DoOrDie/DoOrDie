# Tools

Agents have few built-in tools, because every definition takes up context in each request. The shell already reads, searches and downloads.

| Tool | What it does |
| --- | --- |
| `shell` | Runs a command, waits for it, or leaves it in the background |
| `edit` | Replaces an exact piece of text, or writes a file |
| `view` | Asks a multimodal model about an image, audio or video file |
| `skill` | Loads a [skill](/guide/skills) |
| `agent_start` | Gives a task to a subagent and waits, or goes on at once |
| `agent_send` | Sends a message, or wakes up a subagent that has ended |
| `agent_wait` | Waits for the next report or message |
| `agent_stop` | Stops a subagent and everything below it |
| `agent_list` | Shows all agents and background jobs |
| `decide` | Records the decision of the evaluator, which alone has it |

`edit` exists because quoting code through a shell is where models fail most often.

## Shell

Commands run in Bash, or `sh` where Bash is missing, and in PowerShell on Windows.

| Mode | Behavior |
| --- | --- |
| `wait` | Returns the output. After `shell_seconds` it becomes a background job. |
| `background` | Returns at once. The agent gets a message when the command ends. Stopped at the end of the run. |
| `detached` | Keeps running after the run, for services that must stay up. |

## Names from other clients

Agent files that list `Bash`, `Read`, `Glob`, `Grep`, `Write` or `Patch` work unchanged. The names are mapped to `shell` and `edit`.

MCP tools have names like `mcp__github__list_issues` for the model. In your files, write `github/list_issues`.
