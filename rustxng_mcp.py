#!/usr/bin/env python3
"""rustxng-mcp: MCP stdio server exposing web search backed by a RustXNG search instance.

Tools:
  web_search(query, count)  -> ranked results (title / url / snippet / engines)
  web_fetch(url)            -> page text (plain HTTP GET, tags stripped)

Transport selection:
  - Default: direct HTTP to RUSTXNG_URL (default http://127.0.0.1:29483).
  - If RUSTXNG_SSH_HOST is set, queries go through `ssh <host> curl ...`
    against the host's own 127.0.0.1:29483 (useful when RustXNG runs on
    another host and binds only its loopback).
  web_fetch always fetches directly from the local machine.

Stdlib only. Speaks newline-delimited JSON-RPC (MCP stdio).
"""
from __future__ import annotations

import html
import json
import os
import re
import shlex
import subprocess
import sys
import urllib.parse
import urllib.request

RUSTXNG_URL = os.environ.get("RUSTXNG_URL", "http://127.0.0.1:29483").rstrip("/")
SSH_HOST = os.environ.get("RUSTXNG_SSH_HOST", "")
UA = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36"


def _http_get(url: str, timeout: int = 30) -> bytes:
    req = urllib.request.Request(url, headers={"User-Agent": UA})
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return r.read()


def _ssh_get(url: str, timeout: int = 60) -> bytes:
    # url is a loopback URL on the remote host; curl runs there.
    out = subprocess.run(
        ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10", SSH_HOST,
         "curl", "-s", "-m", str(timeout - 5), shlex.quote(url)],
        capture_output=True, timeout=timeout,
    )
    if out.returncode != 0:
        raise RuntimeError(f"ssh curl failed rc={out.returncode}: {out.stderr.decode('utf-8', 'replace')[:200]}")
    return out.stdout


def rustxng_search(query: str, count: int) -> list[dict]:
    q = urllib.parse.urlencode({"q": query, "format": "json"})
    url = f"{RUSTXNG_URL}/search?{q}"
    raw = _ssh_get(url) if SSH_HOST else _http_get(url)
    data = json.loads(raw.decode("utf-8", "replace"))
    results = []
    for r in (data.get("results") or [])[:count]:
        results.append({
            "title": r.get("title", ""),
            "url": r.get("url", ""),
            "snippet": (r.get("content") or "")[:400],
            "engines": r.get("engines") or ([r["engine"]] if r.get("engine") else []),
        })
    return results


def web_fetch(url: str) -> str:
    raw = _http_get(url, timeout=30)
    text = raw.decode("utf-8", "replace")
    text = re.sub(r"(?is)<(script|style|noscript)[^>]*>.*?</\1>", " ", text)
    text = re.sub(r"(?s)<[^>]+>", " ", text)
    text = html.unescape(text)
    text = re.sub(r"[ \t]+", " ", text)
    text = re.sub(r"\n\s*\n+", "\n", text)
    return text.strip()[:12000]


TOOLS = [
    {
        "name": "web_search",
        "description": "Search the web with the self-hosted RustXNG metasearch (160 engines). Returns ranked results with titles, URLs and snippets. Use this to gather primary sources.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "query": {"type": "string", "description": "Search query"},
                "count": {"type": "integer", "description": "Max results (default 8)", "default": 8},
            },
            "required": ["query"],
        },
    },
    {
        "name": "web_fetch",
        "description": "Fetch a web page and return its text content (tags stripped, truncated). Use after web_search to read a primary source in full.",
        "inputSchema": {
            "type": "object",
            "properties": {"url": {"type": "string", "description": "Page URL"}},
            "required": ["url"],
        },
    },
]


def handle(req: dict) -> dict | None:
    method = req.get("method", "")
    rid = req.get("id")
    if method == "initialize":
        return {"jsonrpc": "2.0", "id": rid, "result": {
            "protocolVersion": "2024-11-05",
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "rustxng-mcp", "version": "1.0.0"},
        }}
    if method in ("notifications/initialized", "notifications/cancelled"):
        return None
    if method == "ping":
        return {"jsonrpc": "2.0", "id": rid, "result": {}}
    if method == "tools/list":
        return {"jsonrpc": "2.0", "id": rid, "result": {"tools": TOOLS}}
    if method == "tools/call":
        params = req.get("params") or {}
        name = params.get("name")
        args = params.get("arguments") or {}
        try:
            if name == "web_search":
                res = rustxng_search(str(args["query"]), int(args.get("count", 8)))
                lines = [f"Search results for: {args['query']}"]
                for i, r in enumerate(res, 1):
                    lines.append(f"\n{i}. {r['title']}\n   {r['url']}\n   {r['snippet']}")
                text = "\n".join(lines) if res else "No results."
            elif name == "web_fetch":
                text = web_fetch(str(args["url"])) or "(empty page text)"
            else:
                return {"jsonrpc": "2.0", "id": rid, "error": {"code": -32602, "message": f"unknown tool {name}"}}
            return {"jsonrpc": "2.0", "id": rid, "result": {
                "content": [{"type": "text", "text": text}], "isError": False}}
        except Exception as e:  # surface as tool error, keep server alive
            return {"jsonrpc": "2.0", "id": rid, "result": {
                "content": [{"type": "text", "text": f"error: {type(e).__name__}: {e}"}], "isError": True}}
    if rid is not None:
        return {"jsonrpc": "2.0", "id": rid, "error": {"code": -32601, "message": f"method not found: {method}"}}
    return None


def main() -> None:
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            req = json.loads(line)
        except json.JSONDecodeError:
            continue
        resp = handle(req)
        if resp is not None:
            sys.stdout.write(json.dumps(resp, ensure_ascii=False) + "\n")
            sys.stdout.flush()


if __name__ == "__main__":
    main()
