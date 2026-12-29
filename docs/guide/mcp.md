# MCP servers

MCP servers give agents tools for other services. Add one by its address, or by the command that starts it:

```sh
npx doordie mcp add linear --url mcp.linear.app/mcp
npx doordie mcp add example --url example.com/mcp --header "Authorization=Bearer {env:EXAMPLE_TOKEN}"
npx doordie mcp add files npx -y @modelcontextprotocol/server-filesystem .
npx doordie mcp add time --env TZ=UTC uvx mcp-server-time
```

An address without `http://` or `https://` means `https://`. `--header` and `--env` can be repeated and come before the command. `npx doordie mcp remove linear` removes a server and its sign-in.

Check the result with `npx doordie --list`: it connects to every server and shows the number of tools, or why a server can't be used.

::: warning
Runs work in Docker, and the standard image has neither `npx` nor `uvx`. [Build an image that has them](./safety#programs-for-mcp-servers). Servers with an address work at once.
:::

## The file

The servers are in `.agents/mcp.json`, which you can also edit yourself:

```json
{
  "mcpServers": {
    "files": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "."]
    },
    "linear": {
      "url": "https://mcp.linear.app/mcp"
    },
    "example": {
      "url": "https://example.com/mcp",
      "headers": { "Authorization": "Bearer {env:EXAMPLE_TOKEN}" }
    }
  }
}
```

`{env:NAME}` takes a value from the environment or `.env`, `{env:NAME:-default}` has a fallback. The form `${NAME}` works too, but not on the command line: there your shell would replace it and put the secret itself into the file.

## Sign in with the browser

A run asks by itself when a server wants a sign-in, even one that the evaluator has just added, so there is nothing to prepare. It shows the link and waits up to five minutes. In the terminal, the request stays at the end and other output waits; press Enter to open the page. In the [browser](./start#in-the-browser), the request is at the top. This works in Docker as well.

If you want to leave at once, sign in before:

```sh
npx doordie --login linear
```

The browser opens, you sign in, and the tokens are kept in `.agents/auth`. They renew themselves. `--logout linear` deletes them.

If nobody signs in, the agents go on without the server. The web client then has a button to try again, and a resumed run asks again.

**Over SSH**, open the printed address on your own computer. At the end the browser shows a page that does not load. Copy its address and paste it into the terminal.

Without a terminal and an open page, `doordie` never waits for a sign-in. It reports the server as not usable and goes on. `--login` also helps a run that is at work already.

### Servers that need a registered app

Most servers register `doordie` by themselves. For the others, register an app with the redirect address `http://localhost:8976/callback` and add it to the server:

```json
"oauth": {
  "clientId": "...",
  "clientSecret": "{env:APP_SECRET}",
  "callbackPort": 8976,
  "scopes": "read write"
}
```

Every field is optional. `authServerMetadataUrl` replaces the discovery, and `"oauth": false` switches the sign-in off.

## Fields

| Field | Meaning |
| --- | --- |
| `command`, `args`, `env`, `cwd` | Start a server on this computer (stdio) |
| `url`, `headers` | Use a server over Streamable HTTP |
| `tools` | Only these tools, with `*` as a wildcard |
| `disabledTools` | All but these tools |
| `disabled` | `true` switches the server off |
| `timeout` | Seconds a call may take, 600 by default |
| `oauth` | See above |

Every tool definition takes up context in each request. If a server has many tools, allow only the useful ones.

## Protocol versions

`doordie` speaks revision 2026-07-28 and falls back to the older revisions that begin with `initialize`. The HTTP+SSE transport of 2024 is not supported.
