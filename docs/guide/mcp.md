# MCP servers

MCP servers give agents tools for other services. List them in `.agents/mcp.json`:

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
      "headers": { "Authorization": "Bearer ${EXAMPLE_TOKEN}" }
    }
  }
}
```

`${NAME}` takes a value from the environment or `.env`, `${NAME:-default}` has a fallback. Check the result with `npx doordie --list`: it connects to every server and shows the number of tools, or why a server can't be used.

## Sign in with the browser

If a server wants a sign-in, do it once before you leave the agents alone:

```sh
npx doordie --login linear
```

The browser opens, you sign in, and the tokens are kept in `.agents/auth`. They renew themselves. `--logout linear` deletes them.

**In a container or over SSH**, open the printed address on your own computer. At the end the browser shows a page that does not load. Copy its address and paste it into the terminal.

Without a terminal, `doordie` never waits for a sign-in. It reports the server as not usable and goes on.

### Servers that need a registered app

Most servers register `doordie` by themselves. For the others, register an app with the redirect address `http://localhost:8976/callback` and add it to the server:

```json
"oauth": {
  "clientId": "...",
  "clientSecret": "${APP_SECRET}",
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
