# Long runs

A run can take days. This page is about what keeps it going, and how to watch it.

## When a run ends

A run goes on until

- the evaluator accepts the result,
- the evaluator rejects the task, because it is proven impossible or only you can remove an obstacle,
- a limit that you have set is reached, or
- you stop it.

In the last two cases all agents and their background jobs end, and the exit code is 4. Nothing is lost: `--resume` goes on with the same memory.

::: warning
Without a limit, a run can cost without end. [Set a budget](./tasks#set-a-budget) with `--max-cost`, or with `--max-tokens` if the API does not report costs, and use an API key with a spending limit.
:::

A run keeps its options. What you give when you resume replaces them, for example a higher `--max-cost`. Only `--no-docker` has to be given again, so that no agent can leave the container by itself.

## Errors

| What happens | What doordie does |
| --- | --- |
| Network error, rate limit, overloaded API | Tries again up to 30 times, for about 25 minutes, or when the API says so |
| A tool fails | The agent gets the error and decides |
| A subagent fails | The agent that started it gets the error and decides |
| The conversation is too long | The agent summarizes it, see below |
| The lead or the evaluator fails | The step starts again after 2 seconds, then 4, then 8, up to 5 minutes |
| The model has not answered once since the start | The run stops with exit code 1, because the key, the address or the model name is probably wrong |

So a run outlives an outage or an empty account, once you have topped it up. After every third failure of the lead in a row, the evaluator looks at what happened and can replace it.

With `--stop-on-error` the run stops when the lead or the evaluator fails, for example in a script that should not wait. It can be resumed.

Changes to `.env` take effect only after a restart: stop the run and resume it.

## Memory

A model can read only a limited amount of text at once. When a conversation reaches 85 % of `context_tokens`, doordie makes room:

| Part of the conversation | What happens to it |
| --- | --- |
| System prompt and task | Stay as they are |
| Everything older | Replaced by a summary that the agent writes: instructions, state, decisions, dead ends, references, next steps |
| Latest messages, up to `keep_tokens` | Stay word for word; a tool call is never separated from its result |

The next summary includes the one before, so this can happen any number of times. The complete conversation is kept in `.agents/runs/RUN/agents/NAME.full-N.jsonl`. The agent knows the path and can search it for a detail.

If the API refuses a request as too long before that, doordie assumes a smaller context for this agent and summarizes. If the model can't write a summary, excerpts of the old messages take its place, and the work goes on.

Set `context_tokens` in the [settings](/reference/settings#limits) to the real context of your model. With a router that picks a different model each time, use the smallest one.

## Run it in the background

A run in Docker does not depend on your terminal. Add `-d` to get the prompt back at once:

```sh
npx doordie -d --max-cost 20 YOUR TASK
```

These work from the same folder, at any time:

| To | Run |
| --- | --- |
| Watch and steer in the browser | `npx doordie --web` |
| Watch in the terminal | `npx doordie --logs` |
| See round, criteria, decisions, agents and usage | `npx doordie --status` |
| Read the conversation of one agent | `npx doordie --transcript lead-1` |
| Send a message to the lead | `npx doordie --send MESSAGE` |
| Stop | `npx doordie --stop` |
| Go on | `npx doordie -d --resume` |

The next start in a folder removes the containers of runs that have ended, with their logs and with the programs that agents installed; conversations, notes and your files stay in the folder.

If you started the container yourself with `docker run -d`, use `docker logs -f`, `docker stop` and the same command with `--resume`. Do not use `docker start` or `--restart`: they would begin the task again.

## Several runs

Several runs can work at the same time, also in the same folder. Each has a number and a container of its own:

```sh
npx doordie --runs
npx doordie --status --id 2
npx doordie --resume --id 1 Use the staging server instead
```

Without `--id`, these options take the only run at work, or else the latest. If several are at work, doordie asks you to choose. `--resume` takes the latest that is not at work. In scripts, `-d` prints the number: `id=$(npx doordie -d YOUR TASK)`.

Runs in one folder share its files and agents. If their tasks change the same files, give each a folder of its own.

A computer that sleeps stops the run until it wakes up.

## Look inside

Every run has a folder in `.agents/runs`, named after its number:

| File | Content |
| --- | --- |
| `state.json` | Phase, round, criteria, decisions, agents and usage |
| `notes.md` | Notes that the agents share |
| `events.jsonl` | Everything that happened, in order; the page in the browser shows it |
| `agents/NAME.jsonl` | Conversation of one agent, one message per line |
| `out/` | Output of commands and tools |

To follow one agent with [jq](https://jqlang.org):

```sh
tail -n +1 -f .agents/runs/RUN/agents/NAME.jsonl | jq --unbuffered -r \
  'select(.role != "system") | "[\(.role)] \(.content // "")", (.tool_calls[]? | "  \(.function.name) \(.function.arguments)")'
```
