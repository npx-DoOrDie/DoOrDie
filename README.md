<p align="center"><img src="https://npx-doordie.github.io/DoOrDie/logo.svg" width="88" alt=""></p>

<h1 align="center">doordie</h1>

<p align="center">Give it a task and leave. Agents work on it until an independent evaluator has checked that it is done.</p>

<p align="center"><a href="https://npx-doordie.github.io/DoOrDie/"><b>Documentation</b></a></p>

<p align="center"><a href="https://npx-doordie.github.io/DoOrDie/"><picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://npx-doordie.github.io/DoOrDie/story-dark.svg">
  <img src="https://npx-doordie.github.io/DoOrDie/story-light.svg" width="880" alt="Simulated run: six rounds and three teams of agents until the wallet holds 20 USDC">
</picture></a></p>

Put your model into the environment or a `.env` file. Any OpenAI-compatible API works.

```sh
OPENAI_BASE_URL=https://openrouter.ai/api/v1
OPENAI_API_KEY=...
OPENAI_MODEL=...
```

Then run it in the folder where the agents should work. The task needs no quotes.

```sh
docker run -d -v .:/work richage/doordie YOUR TASK
```

It works in the background, so you can close the terminal. `docker logs -f $(docker ps -lq)` shows what the agents do.

<p align="center"><a href="https://npx-doordie.github.io/DoOrDie/guide/safety"><picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://npx-doordie.github.io/DoOrDie/sandbox-dark.svg">
  <img src="https://npx-doordie.github.io/DoOrDie/sandbox-light.svg" width="880" alt="Agents work in the background in a Docker container. They share one folder with your computer and cannot reach the rest of the disk">
</picture></a></p>

It works without Docker as well:

```sh
npx doordie YOUR TASK
uvx doordie YOUR TASK
```

> [!WARNING]
> Agents run shell commands without asking. Without Docker they have all your rights, so [use Docker](https://npx-doordie.github.io/DoOrDie/guide/safety) unless you trust the task, the model and the MCP servers.

A run goes on until the evaluator accepts the result, for days if need be. [Set a budget](https://npx-doordie.github.io/DoOrDie/guide/tasks#set-a-budget) with `--max-cost 5`, and see [how to watch, stop and resume it](https://npx-doordie.github.io/DoOrDie/guide/long-runs#run-it-in-the-background).

- [Get started](https://npx-doordie.github.io/DoOrDie/guide/start)
- [How a run works](https://npx-doordie.github.io/DoOrDie/guide/how-it-works)
- [Long runs](https://npx-doordie.github.io/DoOrDie/guide/long-runs)
- [Agents](https://npx-doordie.github.io/DoOrDie/guide/agents), [skills](https://npx-doordie.github.io/DoOrDie/guide/skills) and [MCP servers](https://npx-doordie.github.io/DoOrDie/guide/mcp)
- [Contribute](https://github.com/npx-DoOrDie/DoOrDie/blob/main/CONTRIBUTING.md)

MIT License
