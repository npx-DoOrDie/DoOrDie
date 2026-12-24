# How a run works

One agent decides what "done" means and checks it. Others do the work. The two never mix.

<Animation name="loop" alt="The evaluator briefs a team, checks its report, and sends it back or replaces it until the result is accepted" :width="880" :height="420" />

## Intake

The evaluator reads your task and looks around: files, installed programs, credentials by name, MCP servers, existing agents. Then it does one of two things.

- **It rejects the task**, because no reading of it gives an end that can be checked, or because nothing available could achieve it. It says what is missing. Answer with `--resume`.
- **It starts.** It writes acceptance criteria, creates the agents and skills that the task needs, and names a lead.

The criteria stay the same for the whole run. A simple task gets one agent, a large one gets a team.

## Work

The lead works with a shell, an exact editor and your MCP servers. It can start subagents and wait for their reports, or go on while they work.

<Animation name="team" alt="The lead keeps working while two subagents and a background job run in parallel and report when they are done" :width="880" :height="380" />

Agents can send each other messages, stop a subagent and wake it up again with its memory intact.

Nobody sits and waits. A command that takes longer than two minutes moves to the background by itself, and the agent gets a message when it ends. To wait for a payment or a DNS change, an agent starts a small loop in the background and goes on with something else.

## Review

A round ends with the lead's report. Now a **fresh** evaluator starts, which has not seen the work. It gets the task, the criteria, the report and the earlier decisions, and checks every criterion itself.

| Decision | What happens |
| --- | --- |
| Accept | The report is printed and the run ends. |
| Continue | The same lead goes on, with its memory and with what failed. |
| Replan | The team is stopped. New or changed agents start with a clean memory and the lessons learned. |
| Reject | The task is proven impossible, or only you can remove the obstacle. |

Two rounds with the same failure are the signal to replan. That is how a run gets from an audiobook shop to a speech API to subtitles, as in the [example on the start page](/).

## Long runs

- **Memory.** When a conversation fills the model's context, the agent summarizes the older part and goes on. Decisions and dead ends are also in shared notes on disk.
- **Failures.** Network errors and rate limits are retried for about 25 minutes. After that the run stops and can be resumed.
- **Limits.** By default a run ends after 50 rounds. There is no limit on cost or time until you [set one](./tasks#set-a-budget).

[Long runs](./long-runs) explains the details, and how to let a run go on without end.

Every run has its own folder in `.agents/runs` with all conversations, notes and command output.
