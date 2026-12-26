# Write a good task

Say what you want to have at the end. How to get there is not your problem.

## Name a result that can be checked

| Instead of | Write |
| --- | --- |
| Improve the tests | Raise test coverage of `src/` to 90 % without changing the code under test |
| Make the site faster | Get the start page to a Lighthouse performance score of 95 on mobile |
| Look at the logs | Find out why orders failed on Monday and write the cause and the proof to `cause.md` |

You do not have to list the criteria. The evaluator writes them and prints them before the work starts. If they are wrong, press <kbd>Ctrl</kbd>+<kbd>C</kbd> and correct them:

```sh
npx doordie --resume The report must be in German
```

## Open-ended goals

```sh
npx doordie --max-cost 10 Get 20 USDC by any means and show wallet PK
```

No agent can force other people to pay, so a single idea will probably fail. For such goals the evaluator asks for several independent approaches at once, a cheap test for each, and a condition for dropping it. "Everything is online, now we wait" is not accepted as a result.

What the team can try depends on what you give it. Useful for a goal like this one:

- somewhere to publish, for example an MCP server for your hosting, or a domain;
- the APIs it may use, as variables in `.env`;
- accounts it may post from, if you want it to.

"By any means" has limits. The evaluator's instructions rule out breaking the law, deceiving people, spamming, bypassing access controls and gambling.

::: info
The run on the start page is a simulation. There is no promise that such a goal is reached, only that nobody claims it was when it was not.
:::

## Keep the task in a file

A long task is easier to write in a file. Pass it on standard input, or give the address of a text on the web:

```sh
npx doordie < task.md
npx doordie example.com/prompt
```

`doordie` downloads the text, and it becomes the task as if you had typed it, so use only addresses you trust. `https://` may be missing if a path follows the name of the site. If there is a web page instead of plain text, or more than 100 KB, the agents get the address and open it themselves.

This works only if the address is the whole task. In `npx doordie Follow example.com/prompt`, it is up to the agents to open it.

## Set a budget

```sh
npx doordie --max-cost 5 --max-minutes 120 --max-rounds 10 YOUR TASK
```

A run that reaches a limit stops and can be resumed with a new one. `--max-cost` works only if the API reports costs, as OpenRouter does. Otherwise use `--max-tokens`.
