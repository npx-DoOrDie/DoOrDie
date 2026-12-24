# Stay safe

Agents work without asking for permission. That is the point, and it is the risk.

## What an agent can do

Everything you can do in a terminal: read and delete files, use the network, install programs. It can also read every variable in its environment and in `.env`, including your API key, and the sign-ins in `.agents/auth`.

Text from the internet can contain instructions meant for the agent. No prompt protects reliably against that. What an agent has no access to, it can't lose.

## Run it in a container

<Animation name="sandbox" alt="Agents in a Docker container share one folder with your computer and cannot reach the rest of the disk; the result stays when the container is gone" :width="880" :height="460" />

```sh
docker run --rm -it -v .:/work richage/doordie YOUR TASK
```

| Part | Meaning |
| --- | --- |
| `--rm` | Remove the container at the end; your folder stays |
| `-it` | Show colors and let you type messages to the lead |
| `-v .:/work` | Share this folder, and only this one. Docker before version 23 needs `-v "$PWD:/work"` |

The container sees the folder you mount and nothing else of your disk. Inside this folder agents can change and delete everything, so do not start it in your home folder. They still have the network and your `.env`.

The same image is at `ghcr.io/npx-doordie/doordie`. It is plain Alpine with one program added, about 5 MB. Agents install what they need with `apk`. MCP servers that start with `npx` need Node first, so build a small image for them:

```dockerfile
FROM richage/doordie
RUN apk add --no-cache nodejs npm
```

## Give it less

- Use an API key with a spending limit, and [set a budget](./tasks#set-a-budget).
- Give tokens only the rights that the task needs.
- Work in a separate folder or a fresh clone.
- Switch off dangerous MCP tools: `--disable "mcp:cloudflare/delete_*"`.

## Where secrets end up

Conversations and command output are stored in `.agents/runs`. The folder is ignored by git and, on Linux and macOS, readable only by you. Everything an agent reads is also sent to the API you have configured. If a task creates a secret, such as a wallet key, it is in the report and in these files.
