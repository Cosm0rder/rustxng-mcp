# rustxng-mcp

An MCP (Model Context Protocol) stdio server that exposes web search and web
fetch tools backed by a [RustXNG](https://github.com/cammisuli/RustXNG)
metasearch instance.

- `web_search(query, count)` — ranked results (title / url / snippet / engines)
- `web_fetch(url)` — page text (plain HTTP GET, tags stripped)

Pure Python 3 standard library. No dependencies. Speaks newline-delimited
JSON-RPC over stdio, as used by MCP hosts such as opencode, Claude Code, and
Antigravity.

## Requirements

- Python 3.10+
- A reachable RustXNG instance (default `http://127.0.0.1:29483`)

## Configuration

| Environment variable | Default | Purpose |
|---|---|---|
| `RUSTXNG_URL` | `http://127.0.0.1:29483` | Base URL of the RustXNG instance |
| `RUSTXNG_SSH_HOST` | *(unset)* | If set, search queries are tunneled through `ssh <host>` and executed against that host's own loopback RustXNG (useful when RustXNG binds only its loopback on a remote host) |

## Usage

```sh
python3 rustxng_mcp.py
```

Example MCP host configuration (opencode):

```json
{
  "mcp": {
    "rustxng": {
      "type": "local",
      "command": ["python3", "/path/to/rustxng_mcp.py"],
      "enabled": true
    }
  }
}
```

## License

MIT — see [LICENSE](LICENSE).

## Rust port

A drop-in Rust port lives in  (single binary, same stdio protocol,
tool schemas and environment variables). Measured ~14x faster startup and
~10x lower idle memory — see ; parity notes in
.
