<p align="center"><img src="https://npx-doordie.github.io/DoOrDie/logo.svg" width="88" alt=""></p>

<h1 align="center">doordie</h1>

<p align="center">Give it a task and leave. Agents work on it until an independent evaluator has checked that it is done.</p>

<p align="center"><a href="https://npx-doordie.github.io/DoOrDie/"><b>Documentation</b></a></p>

<p align="center"><a href="https://npx-doordie.github.io/DoOrDie/"><picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://npx-doordie.github.io/DoOrDie/story-dark.svg">
  <img src="https://npx-doordie.github.io/DoOrDie/story-light.svg" width="880" alt="Simulated run: six rounds and three teams of agents until the wallet holds 20 USDC">
</picture></a></p>

Put a key from [OpenRouter](https://openrouter.ai/keys) into the environment or a `.env` file. It starts with free models. Any other OpenAI-compatible API works too.

```sh
OPENAI_API_KEY=...
OPENAI_BASE_URL=https://openrouter.ai/api/v1  # the default
OPENAI_MODEL=openrouter/free                  # the default
```

Then run it in the folder where the agents should work. The task needs no quotes.

```sh
npx doordie YOUR TASK    # or: uvx doordie YOUR TASK
```

The task can also be a text on the web: `npx doordie example.com/prompt`.

It first shows its settings and checks that the model answers. Then it works in Docker, where agents reach only this folder. You can close the terminal, the run goes on.

`npx doordie` alone opens the web client: type a task, watch every command, write to the agents, sign in to MCP servers, stop and resume. Several tasks can work at the same time. There is also a [desktop app](https://github.com/npx-DoOrDie/DoOrDie/releases/latest) that stays in the menu bar.

<p align="center"><a href="https://npx-doordie.github.io/DoOrDie/guide/safety"><picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://npx-doordie.github.io/DoOrDie/sandbox-dark.svg">
  <img src="https://npx-doordie.github.io/DoOrDie/sandbox-light.svg" width="880" alt="Agents work in the background in a Docker container. They share one folder with your computer and cannot reach the rest of the disk">
</picture></a></p>

| To | Run |
| --- | --- |
| Watch and steer in the browser | `npx doordie --web` |
| List all runs, and choose one | `npx doordie --runs`, `--id 2` |
| Watch in the terminal | `npx doordie --logs` |
| See progress and usage | `npx doordie --status` |
| Tell the lead something | `npx doordie --send MESSAGE` |
| Add an [MCP server](https://npx-doordie.github.io/DoOrDie/guide/mcp) | `npx doordie mcp add NAME --url example.com/mcp` |
| Stop, and go on later | `npx doordie --stop`, `npx doordie --resume` |

Without Node and Python, Docker alone is enough: `docker run -d -v .:/work richage/doordie YOUR TASK`.

> [!WARNING]
> Agents run shell commands without asking. If you have no Docker, doordie asks whether to work without it. Then they have all your rights, so [read this first](https://npx-doordie.github.io/DoOrDie/guide/safety#without-docker).

A run goes on until the evaluator accepts the result, for days if need be. [Set a budget](https://npx-doordie.github.io/DoOrDie/guide/tasks#set-a-budget) with `--max-cost 5`, and read [how long runs work](https://npx-doordie.github.io/DoOrDie/guide/long-runs).

- [Get started](https://npx-doordie.github.io/DoOrDie/guide/start)
- [How a run works](https://npx-doordie.github.io/DoOrDie/guide/how-it-works)
- [Long runs](https://npx-doordie.github.io/DoOrDie/guide/long-runs)
- [Agents](https://npx-doordie.github.io/DoOrDie/guide/agents), [skills](https://npx-doordie.github.io/DoOrDie/guide/skills) and [MCP servers](https://npx-doordie.github.io/DoOrDie/guide/mcp)
- [Contribute](https://github.com/npx-DoOrDie/DoOrDie/blob/main/CONTRIBUTING.md)

MIT License
