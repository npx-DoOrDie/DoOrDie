# Stay safe

Agents work without asking for permission. That is the point, and it is the risk.

## What an agent can do

Everything you can do in a terminal: read and delete files, use the network, install programs. It can also read every variable in its environment and in `.env`, including your API key, and the sign-ins in `.agents/auth`.

Text from the internet can contain instructions meant for the agent. No prompt protects reliably against that. What an agent has no access to, it can't lose.

## Docker by default

<Animation name="sandbox" alt="Agents work in the background in a Docker container. They share one folder with your computer and cannot reach the rest of the disk" :width="880" :height="460" />

`npx doordie`, `uvx doordie` and the installed program start every run in a container. The agents see the folder where you started and nothing else of your disk.

Still open to them:

- **This folder.** They can change and delete everything in it, so do not start in your home folder.
- **The network**, with your `.env` and the variables that `mcp.json` names. Other variables of your shell stay outside.

The image is plain Alpine with two small programs added, about 5 MB. Agents install what they need with `apk`.

### Programs for MCP servers

MCP servers start before any agent does, so the image must have their programs already. For servers that start with `npx` or `uvx`, build one with Node and uv:

```dockerfile
FROM richage/doordie
RUN apk add --no-cache nodejs npm uv
```

```sh
docker build -t my-doordie .
```

Then set it in `.agents/doordie.json`:

```json
{ "docker_image": "my-doordie" }
```

### The page in the browser

The container serves [its page](./start#in-the-browser) on a port that Docker opens for this computer only. The address contains a random key, so other people on the computer and other web pages can neither read nor steer the run. Agents work inside the same container, so the key is no barrier for them. `"web": false` in `.agents/doordie.json` switches the page off.

### Good to know

A model server on your own computer works as well: `localhost` in `OPENAI_BASE_URL` is translated for the container. On Linux the server must listen on more than `127.0.0.1`, and files that agents create belong to root.

You can also start the container yourself, without Node or Python:

```sh
docker run -d -v .:/work richage/doordie YOUR TASK
```

The same image is at `ghcr.io/npx-doordie/doordie`.

## Without Docker

If Docker is missing or not running, `doordie` asks whether to work without it. In a script, where nobody can answer, it stops instead. You can also decide in advance:

```sh
npx doordie --no-docker YOUR TASK
```

`"docker": false` in `.agents/doordie.json` does the same for every run in this folder.

Then agents have all your rights: your files, your programs, your sign-ins. Do this if a task needs them, for example Xcode, and if you trust the task, the model and the MCP servers. Such a run lives in its terminal: closing it or <kbd>Ctrl</kbd>+<kbd>C</kbd> stops the run, and `--logs` and `--stop` do not apply.

Inside a container or a dev container, `doordie` works directly and does not ask.

## Give it less

- Use an API key with a spending limit, and [set a budget](./tasks#set-a-budget).
- Give tokens only the rights that the task needs.
- Work in a separate folder or a fresh clone.
- Switch off dangerous MCP tools: `--disable "mcp:cloudflare/delete_*"`.

## Where secrets end up

Conversations and command output are stored in `.agents/runs`. The folder is ignored by git and, on Linux and macOS, readable only by you. Everything an agent reads is also sent to the API you have configured. If a task creates a secret, such as a wallet key, it is in the report and in these files.
