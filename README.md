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

Then run it in any folder. The task needs no quotes.

```sh
npx doordie YOUR TASK
uvx doordie YOUR TASK
docker run --rm -it --init -v "$PWD:/work" ghcr.io/npx-doordie/doordie YOUR TASK
```

> [!WARNING]
> Agents run shell commands without asking. [Use Docker](https://npx-doordie.github.io/DoOrDie/guide/safety) unless you trust the task, the model and the MCP servers.

- [Get started](https://npx-doordie.github.io/DoOrDie/guide/start)
- [How a run works](https://npx-doordie.github.io/DoOrDie/guide/how-it-works)
- [Agents](https://npx-doordie.github.io/DoOrDie/guide/agents), [skills](https://npx-doordie.github.io/DoOrDie/guide/skills) and [MCP servers](https://npx-doordie.github.io/DoOrDie/guide/mcp)
- [Contribute](https://github.com/npx-DoOrDie/DoOrDie/blob/main/CONTRIBUTING.md)

MIT License
