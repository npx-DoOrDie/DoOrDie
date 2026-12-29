# Command line

```
doordie
doordie [OPTIONS] TASK...
doordie [OPTIONS] URL
doordie --resume [--id N] [MORE INSTRUCTIONS...]
doordie mcp add NAME --url URL [--header NAME=VALUE]...
doordie mcp add NAME [--env NAME=VALUE]... COMMAND [ARGUMENTS...]
doordie mcp remove NAME
```

Options come before the task. Everything after the first word of the task belongs to the task. Without a task, `doordie` opens the [web client](/guide/start#in-the-browser), or reads the task from standard input if there is no terminal; `--` ends the options.

If the task is only a URL, [the text there is the task](/guide/tasks#keep-the-task-in-a-file). `mcp` changes the list of [MCP servers](/guide/mcp).

## Options

| Option | Meaning |
| --- | --- |
| `-m`, `--model NAME` | Model for this run |
| `-a`, `--agent NAME` | Skip the intake and give the task to this agent |
| `--no-eval` | Accept the first report without review, only with `--agent` |
| `--disable PATTERN` | [Switch something off](./settings#switch-things-off), repeatable |
| `--max-rounds N` | Stop after N rounds; without it, or with 0, there is no limit |
| `--max-cost USD` | Stop at this cost, if the API reports it |
| `--max-minutes N` | Stop after this time |
| `--max-tokens N` | Stop after this many tokens |
| `--stop-on-error` | Stop when the lead or the evaluator fails, instead of [trying again](/guide/long-runs#errors) |
| `-r`, `--resume` | Continue a run with the options it had |
| `-d`, `--detach` | Start in the background and print the number of the run |
| `--no-docker` | [Work directly on this computer](/guide/safety#without-docker), with all your rights |
| `-C`, `--dir DIR` | Work in this folder |
| `--init` | Write all default files into `.agents`, to edit them |
| `--list` | Show agents, skills and tools, and test the connection to each MCP server |
| `--login SERVER` | Sign in to an MCP server before a run needs it |
| `--logout SERVER` | Forget the sign-in |
| `--show NAME` | Print exactly what an agent sends to the model |
| `--serve` | Start the server of the web client and print its address |
| `--quit` | Stop the runs of all folders and the server of the web client |
| `-v`, `--verbose` | Show tool output as well |
| `-q`, `--quiet` | Print only the result, warnings and errors |
| `-h`, `--help` | Show the help |
| `-V`, `--version` | Show the version |

## The runs in this folder

| Option | Meaning |
| --- | --- |
| `--runs` | List them with their numbers |
| `--id N` | Choose [one of several](/guide/long-runs#several-runs) for `--resume` and for the options below |
| `--web` | Open it [in the browser](/guide/start#in-the-browser); before a task, open it from the start |
| `--logs` | Show what the agents do, for runs in Docker or in the background; <kbd>Ctrl</kbd>+<kbd>C</kbd> leaves the run working |
| `--status` | Show state, criteria, decisions, agents and usage |
| `--transcript ID` | Show the whole conversation of an agent, for example `evaluator-1` |
| `--send MESSAGE...` | Send a message to the lead; a stopped run reads it after `--resume` |
| `--stop` | Stop the run |

## Environment

Variables that are set already win over `.env` in the folder, and that wins over `~/.doordie/.env`, where the web client saves its settings.

| Variable | Meaning |
| --- | --- |
| `OPENAI_BASE_URL` | Address of the API, `https://openrouter.ai/api/v1` by default |
| `OPENAI_API_KEY` | Key, may be missing for local servers |
| `OPENAI_MODEL` | Model for all agents, `openrouter/free` by default; required with another address |
| `OPENAI_MODEL_MODALITIES_TEXT_IMAGE_AUDIO_VIDEO` | Model for the `view` tool |
| `DOORDIE_HOME` | Folder for the settings and the list of folders, `~/.doordie` by default |
| `BROWSER` | Program that opens pages |
| `NO_COLOR` | Switches colors off |

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | The result was accepted |
| 1 | Error; the run can be resumed |
| 2 | Wrong usage |
| 3 | The evaluator rejected the task |
| 4 | Interrupted or a limit was reached; the run can be resumed |

A run in Docker passes its code on. If you leave it with <kbd>Ctrl</kbd>+<kbd>C</kbd>, the code is 0.

## Install a binary

Each [release](https://github.com/npx-DoOrDie/DoOrDie/releases) has binaries for Linux, macOS and Windows on x86-64 and ARM, with checksums. The Linux ones run on any distribution.
