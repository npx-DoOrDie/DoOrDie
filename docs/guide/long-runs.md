# Long runs

A run can take days. This page is about what keeps it going, and how to watch it.

## Run without end

By default a run stops after 50 rounds: all agents and their background jobs end, and the exit code is 4. Nothing is lost. `--resume` goes on with the same memory and allows another 50 rounds.

To go on without stopping:

```sh
npx doordie --forever --max-cost 20 YOUR TASK
```

`--forever` removes the limit on rounds and recovers from errors. The run ends only when

- the evaluator accepts the result,
- the evaluator rejects the task, because it is proven impossible or only you can remove an obstacle,
- a limit that you have set is reached, or
- you stop it.

::: warning
Without a limit, a run without end can cost without end. Set `--max-cost`, or `--max-tokens` if the API does not report costs, and use an API key with a spending limit.
:::

Give `--forever` again when you resume. Options are not stored.

## Errors

| What happens | What doordie does |
| --- | --- |
| Network error, rate limit, overloaded API | Tries again up to 30 times, for about 25 minutes, or when the API says so |
| A tool fails | The agent gets the error and decides |
| A subagent fails | The agent that started it gets the error and decides |
| The conversation is too long | The agent summarizes it, see below |
| The lead or the evaluator fails | The run stops with exit code 1 and can be resumed |

With `--forever` the last case is different. The failed step starts again after 2 seconds, then 4, then 8, up to 5 minutes. So the run outlives an outage or an empty account, once you have topped it up. After every third failure of the lead in a row, the evaluator looks at what happened and can replace it.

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

```sh
docker run -dit --init --name doordie -v "$PWD:/work" ghcr.io/npx-doordie/doordie \
  --forever --max-cost 20 YOUR TASK
```

| To | Run |
| --- | --- |
| Watch all agents | `docker logs -f doordie` |
| Send a message to the lead | `docker attach doordie`, type a line, press Enter. Leave with <kbd>Ctrl</kbd>+<kbd>P</kbd> <kbd>Ctrl</kbd>+<kbd>Q</kbd>; <kbd>Ctrl</kbd>+<kbd>C</kbd> stops the run |
| Stop | `docker stop -t 30 doordie` |
| Go on | `docker rm doordie`, then the first command with `--resume` instead of the task |

Do not use `docker start` or `--restart`: they would begin the task again instead of resuming it. Programs that agents installed in the container are gone after `docker rm`; the files in your folder stay.

A computer that sleeps stops the run until it wakes up.

## Look inside

Every run has a folder in `.agents/runs`:

| File | Content |
| --- | --- |
| `state.json` | Phase, round, criteria, decisions, agents and usage |
| `notes.md` | Notes that the agents share |
| `agents/NAME.jsonl` | Conversation of one agent, one message per line |
| `out/` | Output of commands and tools |

To follow one agent with [jq](https://jqlang.org):

```sh
tail -n +1 -f .agents/runs/RUN/agents/NAME.jsonl | jq --unbuffered -r \
  'select(.role != "system") | "[\(.role)] \(.content // "")", (.tool_calls[]? | "  \(.function.name) \(.function.arguments)")'
```
