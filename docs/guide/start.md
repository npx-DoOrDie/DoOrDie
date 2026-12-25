# Get started

You need an API key for a model, and [Docker](https://docs.docker.com/get-docker/) to keep the agents away from your other files.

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

The name is all lowercase. The task needs no quotes, unless it contains characters that your shell interprets, such as `'`, `$`, `&` or `?`.

`doordie` starts the run in a Docker container, where agents reach only this folder and the network. If Docker is missing, it asks whether to work without it. [Read this](./safety#without-docker) before you say yes.

## 3. Leave

The evaluator first prints when it will call the task done. From then on you can watch or go. The run ends when the evaluator accepts the result, however long that takes, so [set a budget](./tasks#set-a-budget) before you leave. The run works in the background. <kbd>Ctrl</kbd>+<kbd>C</kbd> or closing the terminal only ends the view. From the same folder you can come back to it:

| To | Run |
| --- | --- |
| Watch the agents | `npx doordie --logs` |
| See progress, criteria and usage | `npx doordie --status` |
| Read the conversation of one agent | `npx doordie --transcript ID` |
| Send the lead a message | `npx doordie --send MESSAGE` |
| Stop | `npx doordie --stop` |

The result is printed to standard output, everything else to standard error, so this works too:

```sh
npx doordie Summarize the open issues of this repository > summary.md
```

While you watch, you can also type a line and press Enter. It reaches the lead agent as a message, and the evaluator treats it as part of the task.

## Stop and go on

Stop at any time. Nothing is lost:

```sh
npx doordie --stop
npx doordie --resume
npx doordie --resume Use the staging server instead
```

This also continues after a crash, after a limit, and after the evaluator has rejected a task as unclear. In that case, add the answer.
