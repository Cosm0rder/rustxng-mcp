# rustxng-mcp Benchmark (`BENCH.md`)

Date: 2026-12-06  
Host: macOS (Apple Silicon)  
Python: `~/homebrew/bin/python3` (Python 3.15.2) executing `~/tools/rustxng-mcp/rustxng_mcp.py`  
Rust: `~/tools/rustxng-mcp-rs/target/release/rustxng-mcp` (`rustc 1.100.1`, release profile with `opt-level = 3`, `lto = "thin"`, `strip = true`, binary size 3.8 MiB)

## Methodology

1. **Startup → `initialize` latency**: After 1 warm-up run, spawned each server 10 times via `subprocess.Popen`, immediately wrote a JSON-RPC `initialize` request to stdin, flushed, and measured wall-clock elapsed time (`time.perf_counter()`) until the complete `initialize` response line was read from stdout. Reported median, min, and max across the 10 runs.
2. **Resident RSS**: Kept each server process alive over stdio, waited 100 ms after response completion, and queried resident set size via `ps -o rss= -p <pid>` (in KiB) in two states:
   - **Idle (after `initialize`)**: Typical steady state while waiting for tool calls.
   - **Post-`web_fetch` (`https://example.com/`)**: After initializing TLS and performing one HTTPS fetch.

## Results

| Metric | Python (`rustxng_mcp.py`) | Rust (`rustxng-mcp`) | Improvement |
|---|---:|---:|---:|
| Startup → `initialize` median (10 runs) | **34.50 ms** | **2.43 ms** | **14.20x faster** (-93.0%) |
| Startup → `initialize` min / max | 33.18 ms / 36.38 ms | 2.04 ms / 2.83 ms | — |
| Resident RSS (idle after `initialize`) | **25,184 KiB (24.59 MiB)** | **2,496 KiB (2.44 MiB)** | **10.09x lower** (-90.1%) |
| Resident RSS (after HTTPS `web_fetch`) | **31,072 KiB (30.34 MiB)** | **14,944 KiB (14.59 MiB)** | **2.08x lower** (-51.9%) |

## Raw Startup Timings (ms, 10 runs)

- **Python**: `[36.38, 34.55, 35.22, 33.18, 34.19, 34.68, 33.78, 34.56, 34.04, 34.45]`
- **Rust**: `[2.42, 2.04, 2.44, 2.51, 2.44, 2.36, 2.34, 2.23, 2.57, 2.83]`
