# Get started

You need an API key for a model. Everything else comes with `doordie`.

<Animation name="story" alt="Simulated run: six rounds and three teams of agents until the wallet holds 20 USDC" :width="880" :height="500" />

## 1. Choose a model

Any OpenAI-compatible API works. Put it into a `.env` file in the folder where the agents should work, or set the same variables in your environment:

```sh
OPENAI_BASE_URL=https://openrouter.ai/api/v1
OPENAI_API_KEY=...
OPENAI_MODEL=...
```

The model must support tool calls. A stronger model needs fewer rounds; the evaluator profits the most, and it [can have its own](./agents#fields).

## 2. Start

Go to the folder where the agents should work:

::: code-group

```sh [Docker]
docker run -d -v .:/work richage/doordie \
  Write a changelog from the git history and check every link in it
```

```sh [npx]
npx doordie Write a changelog from the git history and check every link in it
```

```sh [uvx]
uvx doordie Write a changelog from the git history and check every link in it
```

```sh [Cargo]
cargo install doordie
doordie Write a changelog from the git history and check every link in it
```

:::

The name is all lowercase. The task needs no quotes, unless it contains characters that your shell interprets, such as `'`, `$`, `&` or `?`.

::: warning
Agents run shell commands and do not ask first. In Docker they reach only this folder and the network. Without it they have all your rights, so [use Docker](./safety) unless you trust the task, the model and the MCP servers.
:::

The other pages write `npx doordie` for short. With Docker, put `docker run -d -v .:/work richage/doordie` in its place.

## 3. Leave

The evaluator first prints when it will call the task done. From then on you can watch or go. The run ends when the evaluator accepts the result, however long that takes, so [set a budget](./tasks#set-a-budget) before you leave. With Docker it works in the background, and you can close the terminal. This shows what the agents do, and at the end the result:

```sh
docker logs -f $(docker ps -lq)
```

Without Docker, the result is printed to standard output, everything else to standard error, so this works:

```sh
npx doordie Summarize the open issues of this repository > summary.md
```

While it works in your terminal, you can type a line and press Enter. It reaches the lead agent as a message, and the evaluator treats it as part of the task.

## Stop and go on

Stop at any time, with `docker stop` or <kbd>Ctrl</kbd>+<kbd>C</kbd>. Nothing is lost:

::: code-group

```sh [Docker]
docker stop $(docker ps -lq)
docker run -d -v .:/work richage/doordie --resume
docker run -d -v .:/work richage/doordie --resume Use the staging server instead
```

```sh [npx]
npx doordie --resume
npx doordie --resume Use the staging server instead
```

:::

This also continues after a crash, after a limit, and after the evaluator has rejected a task as unclear. In that case, add the answer.
