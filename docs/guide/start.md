# Get started

You need an API key for a model, and [Docker](https://docs.docker.com/get-docker/) to keep the agents away from your other files.

<Animation name="story" alt="Simulated run: six rounds and three teams of agents until the wallet holds 20 USDC" :width="880" :height="500" />

## 1. Choose a model

Get a key from [OpenRouter](https://openrouter.ai/keys). Put it into a `.env` file in the folder where the agents should work, or set the same variable in your environment:

```sh
OPENAI_API_KEY=...
```

This uses `openrouter/free`, which picks a free model. For another model or any other OpenAI-compatible API, set these as well:

```sh
OPENAI_BASE_URL=https://openrouter.ai/api/v1
OPENAI_MODEL=openrouter/free
```

The model must support tool calls. A stronger model needs fewer rounds; the evaluator profits the most, and it [can have its own](./agents#fields).

## 2. Start

Go to the folder where the agents should work:

::: code-group

```sh [npx]
npx doordie Write a changelog from the git history and check every link in it
```

```sh [uvx]
uvx doordie Write a changelog from the git history and check every link in it
```

```sh [Docker]
docker run -d -v .:/work richage/doordie \
  Write a changelog from the git history and check every link in it
```

```sh [Cargo]
cargo install doordie
doordie Write a changelog from the git history and check every link in it
```

:::

Before anything starts, `doordie` shows the task, folder, model, sandbox and limits, and asks the model for one word. If the key or the model is wrong, it says so and stops.

The name is all lowercase. The task needs no quotes, unless it contains characters that your shell interprets, such as `'`, `$`, `&` or `?`.

`doordie` starts the run in a Docker container, where agents reach only this folder and the network. If Docker is missing, it asks whether to work without it. [Read this](./safety#without-docker) before you say yes.

## 3. Leave

The evaluator first prints when it will call the task done. From then on you can watch or go. The run ends when the evaluator accepts the result, however long that takes, so [set a budget](./tasks#set-a-budget) before you leave. The run works in the background. <kbd>Ctrl</kbd>+<kbd>C</kbd> or closing the terminal only ends the view. From the same folder you can come back to it:

| To | Run |
| --- | --- |
| Watch and steer in the browser | `npx doordie --web` |
| Watch in the terminal | `npx doordie --logs` |
| See progress, criteria and usage | `npx doordie --status` |
| Read the conversation of one agent | `npx doordie --transcript ID` |
| Send the lead a message | `npx doordie --send MESSAGE` |
| Stop | `npx doordie --stop` |

The result is printed to standard output, everything else to standard error, so this works too:

```sh
npx doordie Summarize the open issues of this repository > summary.md
```

While you watch, you can also type a line and press Enter. It reaches the lead agent as a message, and the evaluator treats it as part of the task.

## In the browser

`npx doordie` without a task opens the web client. Type what should get done, choose the folder, the model and a budget, and start. You need the terminal for nothing else: a key can be saved under **Settings**.

On the left are the tasks of all folders in which doordie has worked. Several can work at the same time. An open task shows:

- **Activity**: what every agent says and does. Click a command to see all of it with its output. Choose an agent above to see only that one.
- **Overview**: the task, when it is done, decisions, settings, MCP servers and the result.
- **Files**: your agents, skills, `mcp.json` and settings, to edit them.

Write to the lead or to an agent at work, stop one agent or the whole run. When an MCP server wants a sign-in, the button for it is at the top. When a run has ended, answer the evaluator or ask for more in the same place, and it goes on.

The web client works only on this computer and only with its whole address, which contains a key. A small server in the background serves it. The server leaves by itself when no run is at work and no page is open.

## As an app

The [desktop app](https://github.com/npx-DoOrDie/DoOrDie/releases/latest) for macOS, Windows and Linux shows the web client in its own window. Closing the window leaves it in the menu bar or in the tray, and tasks go on even if you choose **Quit, tasks go on** there. **Stop all tasks and quit** also stops the runs of all folders with their containers; you can resume them later. The app is not signed yet, so macOS and Windows ask before they open it the first time. It is built on a preview version of Tauri.

## Stop and go on

Stop at any time. Nothing is lost:

```sh
npx doordie --stop
npx doordie --resume
npx doordie --resume Use the staging server instead
```

A run keeps its options, such as the model and the limits; what you give with `--resume` replaces them. With several runs, choose one with [`--id`](./long-runs#several-runs).

This also continues after a crash, after a limit, and after the evaluator has rejected a task as unclear. In that case, add the answer.
