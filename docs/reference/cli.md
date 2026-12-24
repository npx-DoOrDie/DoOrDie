# Command line

```
doordie [OPTIONS] TASK...
doordie --resume [MORE INSTRUCTIONS...]
```

Options come before the task. Everything after the first word of the task belongs to the task. Without a task it is read from standard input; `--` ends the options.

## Options

| Option | Meaning |
| --- | --- |
| `-m`, `--model NAME` | Model for this run |
| `-a`, `--agent NAME` | Skip the intake and give the task to this agent |
| `--no-eval` | Accept the first report without review, only with `--agent` |
| `--disable PATTERN` | [Switch something off](./settings#switch-things-off), repeatable |
| `--forever` | [Work until the evaluator accepts or rejects](/guide/long-runs#run-without-end): no limit on rounds, and errors lead to a new attempt |
| `--max-rounds N` | Stop after N rounds, 50 by default, 0 for no limit |
| `--max-cost USD` | Stop at this cost, if the API reports it |
| `--max-minutes N` | Stop after this time |
| `--max-tokens N` | Stop after this many tokens |
| `-r`, `--resume` | Continue the latest run in this folder |
| `-C`, `--dir DIR` | Work in this folder |
| `--init` | Write all default files into `.agents`, to edit them |
| `--list` | Show agents, skills and tools, and test the connection to each MCP server |
| `--login SERVER` | Sign in to an MCP server in the browser |
| `--logout SERVER` | Forget the sign-in |
| `--show NAME` | Print exactly what an agent sends to the model |
| `-v`, `--verbose` | Show tool output as well |
| `-q`, `--quiet` | Print only the result, warnings and errors |
| `-h`, `--help` | Show the help |
| `-V`, `--version` | Show the version |

## Environment

Variables that are set already win over `.env`.

| Variable | Meaning |
| --- | --- |
| `OPENAI_BASE_URL` | Address of the API, `https://api.openai.com/v1` by default |
| `OPENAI_API_KEY` | Key, may be missing for local servers |
| `OPENAI_MODEL` | Model for all agents |
| `OPENAI_MODEL_MODALITIES_TEXT_IMAGE_AUDIO_VIDEO` | Model for the `view` tool |
| `BROWSER` | Program that opens the sign-in page |
| `NO_COLOR` | Switches colors off |

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | The result was accepted |
| 1 | Error; the run can be resumed |
| 2 | Wrong usage |
| 3 | The evaluator rejected the task |
| 4 | Interrupted or a limit was reached; the run can be resumed |

## Install a binary

Each [release](https://github.com/npx-DoOrDie/DoOrDie/releases) has binaries for Linux, macOS and Windows on x86-64 and ARM, with checksums. The Linux ones run on any distribution.
