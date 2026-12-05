# rustxng-mcp Parity Verification (`VERIFY.md`)

Date: 2026-12-06  
Reference (Python): `~/tools/rustxng-mcp/rustxng_mcp.py` (`~/homebrew/bin/python3`, Python 3.15.2)  
Port (Rust): `~/tools/rustxng-mcp-rs/target/release/rustxng-mcp` (`rustc 1.100.1`, `ureq 3.6.0`, `serde_json 1.0.154`)

## Summary

**Result: ALL PASS (100% JSON & behavioral parity)**

All MCP stdio JSON-RPC messages, tool schemas, request headers (`User-Agent`), URL encoding, HTML cleaning/entity unescaping, `RUSTXNG_URL` / `RUSTXNG_SSH_HOST` transport selection, and error envelopes matched between the Python reference and the Rust binary.

## Verification Matrix

| # | Test Case | Transport / Target | Equivalence Result | Notes |
|---|---|---|---|---|
| 1 | `initialize` | stdio | **EXACT MATCH** | `jsonrpc`, `id`, `protocolVersion: "2024-11-05"`, `capabilities: {"tools": {}}`, `serverInfo: {"name": "rustxng-mcp", "version": "1.0.0"}` |
| 2 | `notifications/initialized`, `notifications/cancelled` | stdio | **EXACT MATCH** | Both emit no response |
| 3 | `ping` | stdio | **EXACT MATCH** | `{"jsonrpc": "2.0", "id": ..., "result": {}}` |
| 4 | `tools/list` | stdio | **EXACT MATCH** | Both `web_search` and `web_fetch` descriptions, `inputSchema`, `properties`, `required`, `default` match deeply |
| 5 | Unknown tool / unknown method / invalid JSON line | stdio | **EXACT MATCH** | `-32602` (`unknown tool no_such_tool`), `-32601` (`method not found: no_such_method`), notification silent, malformed JSON skipped while server stays alive |
| 6 | Deterministic mock HTTP (`web_search`, `web_fetch`, empty, 404) | `RUSTXNG_URL=http://127.0.0.1:<port>/` | **EXACT MATCH** | Verified identical URL query encoding (`/search?q=%E6%97%A5%E6%9C%AC%E8%AA%9E+test%261&format=json`), identical Chrome 131 `User-Agent`, identical 400-char UTF-8 snippet truncation, identical `No results.`, identical HTML `<script>`/`<style>`/`<noscript>` & tag stripping, HTML5 entity unescaping, 12,000-char truncation, `(empty page text)`, and `isError: true` envelope on HTTP 404 |
| 7 | Live `web_search` (direct HTTP) | `http://127.0.0.1:29483` (`query="rust programming language"`, `count=3`) | **EXACT MATCH** | Identical JSON response and formatted result text (`Search results for: rust programming language\n\n1. Rust (programming language ) - Wikipedia...`) |
| 8 | Live `web_search` (SSH transport) | `RUSTXNG_SSH_HOST=muse-vm` (`query="rust programming language"`, `count=3`) | **EXACT MATCH** | Verified `ssh -o BatchMode=yes -o ConnectTimeout=10 muse-vm curl -s -m 55 <quoted_url>`; identical JSON envelope and formatted result text |
| 9 | Live `web_fetch` (real HTTPS URL) | `https://example.com/` | **EXACT MATCH** | Identical JSON response and stripped text: `"Example Domain This domain is for use in documentation examples without needing permission. This is not a service; avoid relying on it for testing and monitoring purposes."` |

## Unit Tests

`cargo test` passed 5/5 unit tests (`test_shlex_quote`, `test_quote_plus`, `test_html_cleaning`, `test_html_unescape_edge_cases`, `test_handle_protocol`).
