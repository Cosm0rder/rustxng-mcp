mod html_entities;
mod html_unescape;

use std::env;
use std::fmt;
use std::io::{self, BufRead, BufWriter, Read, Write};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::html_unescape::html_unescape;

const DEFAULT_RUSTXNG_URL: &str = "http://127.0.0.1:29483";
const UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";

struct Config {
    rustxng_url: String,
    ssh_host: String,
}

impl Config {
    fn from_env() -> Self {
        let rustxng_url = env::var("RUSTXNG_URL")
            .unwrap_or_else(|_| DEFAULT_RUSTXNG_URL.to_string())
            .trim_end_matches('/')
            .to_string();
        let ssh_host = env::var("RUSTXNG_SSH_HOST").unwrap_or_default();
        Self {
            rustxng_url,
            ssh_host,
        }
    }
}

#[derive(Debug)]
struct AppError {
    kind: &'static str,
    message: String,
}

impl AppError {
    fn new(kind: &'static str, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "error: {}: {}", self.kind, self.message)
    }
}

#[allow(dead_code)]
struct SearchResult {
    title: String,
    url: String,
    snippet: String,
    engines: Vec<String>,
}

fn http_get(url: &str, timeout_secs: u64) -> Result<Vec<u8>, AppError> {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(timeout_secs)))
        .user_agent(UA)
        .build();
    let agent: ureq::Agent = config.into();
    let mut resp = agent
        .get(url)
        .header("User-Agent", UA)
        .call()
        .map_err(|e| AppError::new("URLError", e.to_string()))?;
    let bytes = resp
        .body_mut()
        .with_config()
        .limit(64 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| AppError::new("URLError", e.to_string()))?;
    Ok(bytes)
}

fn shlex_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".to_string();
    }
    let safe = s.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'_' | b'@' | b'%' | b'+' | b'=' | b':' | b',' | b'.' | b'/' | b'-'
            )
    });
    if safe {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\"'\"'"))
    }
}

fn ssh_get(ssh_host: &str, url: &str, timeout_secs: u64) -> Result<Vec<u8>, AppError> {
    let curl_timeout = timeout_secs.saturating_sub(5).to_string();
    let quoted_url = shlex_quote(url);

    let mut child = Command::new("ssh")
        .args([
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=10",
            ssh_host,
            "curl",
            "-s",
            "-m",
            &curl_timeout,
            &quoted_url,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| AppError::new("OSError", e.to_string()))?;

    let mut stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| AppError::new("RuntimeError", "failed to capture ssh stdout"))?;
    let mut stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| AppError::new("RuntimeError", "failed to capture ssh stderr"))?;

    let stdout_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.read_to_end(&mut buf);
        buf
    });
    let stderr_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr_pipe.read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return Err(AppError::new(
                        "TimeoutExpired",
                        format!("ssh curl timed out after {timeout_secs}s"),
                    ));
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(AppError::new("OSError", e.to_string()));
            }
        }
    };

    let stdout = stdout_handle.join().unwrap_or_default();
    let stderr = stderr_handle.join().unwrap_or_default();

    if !status.success() {
        let rc = status.code().unwrap_or(-1);
        let err_snippet: String = String::from_utf8_lossy(&stderr).chars().take(200).collect();
        return Err(AppError::new(
            "RuntimeError",
            format!("ssh curl failed rc={rc}: {err_snippet}"),
        ));
    }

    Ok(stdout)
}

fn quote_plus(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-' | b'~') {
            out.push(b as char);
        } else if b == b' ' {
            out.push('+');
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

fn py_val_to_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        other => other.to_string(),
    }
}

fn rustxng_search(cfg: &Config, query: &str, count: i64) -> Result<Vec<SearchResult>, AppError> {
    let q = format!("q={}&format=json", quote_plus(query));
    let url = format!("{}/search?{q}", cfg.rustxng_url);
    let raw = if !cfg.ssh_host.is_empty() {
        ssh_get(&cfg.ssh_host, &url, 60)?
    } else {
        http_get(&url, 30)?
    };
    let decoded = String::from_utf8_lossy(&raw);
    let data: Value = serde_json::from_str(&decoded)
        .map_err(|e| AppError::new("JSONDecodeError", e.to_string()))?;

    let arr = match data.get("results").and_then(|v| v.as_array()) {
        Some(a) => a.as_slice(),
        None => &[],
    };

    let take_len = if count >= 0 {
        (count as usize).min(arr.len())
    } else {
        arr.len().saturating_sub((-count) as usize)
    };

    let mut results = Vec::with_capacity(take_len);
    for r in &arr[..take_len] {
        let title = match r.get("title") {
            Some(v) => py_val_to_str(v),
            None => String::new(),
        };
        let url = match r.get("url") {
            Some(v) => py_val_to_str(v),
            None => String::new(),
        };
        let snippet = match r.get("content") {
            Some(Value::String(s)) => s.chars().take(400).collect(),
            _ => String::new(),
        };
        let engines = match r.get("engines").and_then(|v| v.as_array()) {
            Some(es) if !es.is_empty() => es.iter().map(py_val_to_str).collect(),
            _ => match r.get("engine") {
                Some(Value::String(e)) if !e.is_empty() => vec![e.clone()],
                _ => Vec::new(),
            },
        };
        results.push(SearchResult {
            title,
            url,
            snippet,
            engines,
        });
    }
    Ok(results)
}

/// Exact port of `re.sub(r"(?is)<(script|style|noscript)[^>]*>.*?</\1>", " ", text)`.
fn strip_block_tags(s: &str) -> String {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    const TAGS: [(&[u8], &[u8]); 3] = [
        (b"script", b"</script>"),
        (b"style", b"</style>"),
        (b"noscript", b"</noscript>"),
    ];

    while i < len {
        let Some(rel_lt) = s[i..].find('<') else {
            out.push_str(&s[i..]);
            break;
        };
        let lt = i + rel_lt;
        out.push_str(&s[i..lt]);

        let after_lt = lt + 1;
        let mut matched_tag: Option<(&[u8], &[u8])> = None;
        for &(open, close) in &TAGS {
            if after_lt + open.len() <= len && bytes[after_lt..after_lt + open.len()].eq_ignore_ascii_case(open) {
                matched_tag = Some((open, close));
                break;
            }
        }

        if let Some((open, close)) = matched_tag {
            let after_name = after_lt + open.len();
            if let Some(rel_gt) = s[after_name..].find('>') {
                let body_start = after_name + rel_gt + 1;
                if let Some(close_pos) = find_ascii_case_insensitive(bytes, body_start, close) {
                    out.push(' ');
                    i = close_pos + close.len();
                    continue;
                }
            }
        }

        out.push('<');
        i = after_lt;
    }

    out
}

fn find_ascii_case_insensitive(haystack: &[u8], start: usize, needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(start);
    }
    if start + needle.len() > haystack.len() {
        return None;
    }
    let first_lower = needle[0].to_ascii_lowercase();
    let last_start = haystack.len() - needle.len();
    let mut p = start;
    while p <= last_start {
        if haystack[p].to_ascii_lowercase() == first_lower
            && haystack[p..p + needle.len()].eq_ignore_ascii_case(needle)
        {
            return Some(p);
        }
        p += 1;
    }
    None
}

/// Exact port of `re.sub(r"(?s)<[^>]+>", " ", text)`.
fn strip_html_tags(s: &str) -> String {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        let Some(rel_lt) = s[i..].find('<') else {
            out.push_str(&s[i..]);
            break;
        };
        let lt = i + rel_lt;
        out.push_str(&s[i..lt]);

        let after_lt = lt + 1;
        if after_lt >= len {
            out.push('<');
            break;
        }
        if bytes[after_lt] == b'>' {
            // `<>` has zero chars inside; `[^>]+` does not match.
            out.push('<');
            i = after_lt;
            continue;
        }
        if let Some(rel_gt) = s[after_lt..].find('>') {
            out.push(' ');
            i = after_lt + rel_gt + 1;
        } else {
            out.push_str(&s[lt..]);
            break;
        }
    }

    out
}

/// Exact port of `re.sub(r"[ \t]+", " ", text)`.
fn collapse_spaces_tabs(s: &str) -> String {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        if bytes[i] == b' ' || bytes[i] == b'\t' {
            out.push(' ');
            while i < len && (bytes[i] == b' ' || bytes[i] == b'\t') {
                i += 1;
            }
        } else {
            let start = i;
            while i < len && bytes[i] != b' ' && bytes[i] != b'\t' {
                i += 1;
            }
            out.push_str(&s[start..i]);
        }
    }

    out
}

fn is_py_whitespace(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\x1c'..='\x1f')
}

/// Exact port of `re.sub(r"\n\s*\n+", "\n", text)`.
fn collapse_blank_lines(s: &str) -> String {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        let Some(rel_nl) = s[i..].find('\n') else {
            out.push_str(&s[i..]);
            break;
        };
        let nl = i + rel_nl;
        out.push_str(&s[i..nl]);

        let mut last_nl: Option<usize> = None;
        for (rel, ch) in s[nl + 1..].char_indices() {
            if is_py_whitespace(ch) {
                if ch == '\n' {
                    last_nl = Some(nl + 1 + rel);
                }
            } else {
                break;
            }
        }

        out.push('\n');
        if let Some(end_nl) = last_nl {
            i = end_nl + 1;
        } else {
            i = nl + 1;
        }
    }

    out
}

fn clean_html_text(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    let text = strip_block_tags(&text);
    let text = strip_html_tags(&text);
    let text = html_unescape(&text);
    let text = collapse_spaces_tabs(&text);
    let text = collapse_blank_lines(&text);
    text.trim_matches(is_py_whitespace)
        .chars()
        .take(12000)
        .collect()
}

fn web_fetch(url: &str) -> Result<String, AppError> {
    let raw = http_get(url, 30)?;
    Ok(clean_html_text(&raw))
}

fn tools_schema() -> Value {
    json!([
        {
            "name": "web_search",
            "description": "Search the web with the self-hosted RustXNG metasearch (160 engines). Returns ranked results with titles, URLs and snippets. Use this to gather primary sources.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "Search query"},
                    "count": {"type": "integer", "description": "Max results (default 8)", "default": 8}
                },
                "required": ["query"]
            }
        },
        {
            "name": "web_fetch",
            "description": "Fetch a web page and return its text content (tags stripped, truncated). Use after web_search to read a primary source in full.",
            "inputSchema": {
                "type": "object",
                "properties": {"url": {"type": "string", "description": "Page URL"}},
                "required": ["url"]
            }
        }
    ])
}

fn parse_count(v: Option<&Value>) -> Result<i64, AppError> {
    match v {
        None => Ok(8),
        Some(Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                Ok(i)
            } else if let Some(u) = n.as_u64() {
                Ok(u.min(i64::MAX as u64) as i64)
            } else if let Some(f) = n.as_f64() {
                Ok(f as i64)
            } else {
                Err(AppError::new("ValueError", format!("invalid count: {n}")))
            }
        }
        Some(Value::String(s)) => s
            .trim()
            .parse::<i64>()
            .map_err(|_| AppError::new("ValueError", format!("invalid literal for int(): '{s}'"))),
        Some(Value::Bool(b)) => Ok(if *b { 1 } else { 0 }),
        Some(other) => Err(AppError::new(
            "TypeError",
            format!("int() argument must be a string or a number, not {other}"),
        )),
    }
}

fn handle(cfg: &Config, req: &Value) -> Option<Value> {
    let obj = req.as_object()?;
    let method = obj.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let rid = obj.get("id").cloned().unwrap_or(Value::Null);

    match method {
        "initialize" => Some(json!({
            "jsonrpc": "2.0",
            "id": rid,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "rustxng-mcp", "version": "1.0.0"}
            }
        })),
        "notifications/initialized" | "notifications/cancelled" => None,
        "ping" => Some(json!({
            "jsonrpc": "2.0",
            "id": rid,
            "result": {}
        })),
        "tools/list" => Some(json!({
            "jsonrpc": "2.0",
            "id": rid,
            "result": {"tools": tools_schema()}
        })),
        "tools/call" => {
            let params = obj.get("params").and_then(|v| v.as_object());
            let name_val = params.and_then(|p| p.get("name"));
            let name_opt = name_val.and_then(|v| v.as_str());
            let args = params
                .and_then(|p| p.get("arguments"))
                .and_then(|v| v.as_object());

            let result: Result<String, AppError> = match name_opt {
                Some("web_search") => (|| {
                    let query_val = args
                        .and_then(|a| a.get("query"))
                        .ok_or_else(|| AppError::new("KeyError", "'query'"))?;
                    let query_str = py_val_to_str(query_val);
                    let count = parse_count(args.and_then(|a| a.get("count")))?;
                    let res = rustxng_search(cfg, &query_str, count)?;
                    if res.is_empty() {
                        Ok("No results.".to_string())
                    } else {
                        let mut lines = Vec::with_capacity(res.len() + 1);
                        lines.push(format!("Search results for: {query_str}"));
                        for (i, r) in res.iter().enumerate() {
                            lines.push(format!(
                                "\n{}. {}\n   {}\n   {}",
                                i + 1,
                                r.title,
                                r.url,
                                r.snippet
                            ));
                        }
                        Ok(lines.join("\n"))
                    }
                })(),
                Some("web_fetch") => (|| {
                    let url_val = args
                        .and_then(|a| a.get("url"))
                        .ok_or_else(|| AppError::new("KeyError", "'url'"))?;
                    let url_str = py_val_to_str(url_val);
                    let fetched = web_fetch(&url_str)?;
                    if fetched.is_empty() {
                        Ok("(empty page text)".to_string())
                    } else {
                        Ok(fetched)
                    }
                })(),
                _ => {
                    let display_name = match name_val {
                        Some(v) => py_val_to_str(v),
                        None => "None".to_string(),
                    };
                    return Some(json!({
                        "jsonrpc": "2.0",
                        "id": rid,
                        "error": {"code": -32602, "message": format!("unknown tool {display_name}")}
                    }));
                }
            };

            match result {
                Ok(text) => Some(json!({
                    "jsonrpc": "2.0",
                    "id": rid,
                    "result": {
                        "content": [{"type": "text", "text": text}],
                        "isError": false
                    }
                })),
                Err(e) => Some(json!({
                    "jsonrpc": "2.0",
                    "id": rid,
                    "result": {
                        "content": [{"type": "text", "text": e.to_string()}],
                        "isError": true
                    }
                })),
            }
        }
        _ => {
            if !rid.is_null() {
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": rid,
                    "error": {"code": -32601, "message": format!("method not found: {method}")}
                }))
            } else {
                None
            }
        }
    }
}

fn main() {
    let cfg = Config::from_env();
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());

    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if let Some(resp) = handle(&cfg, &req) {
            if serde_json::to_writer(&mut out, &resp).is_ok() {
                let _ = out.write_all(b"\n");
                let _ = out.flush();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_shlex_quote() {
        assert_eq!(shlex_quote(""), "''");
        assert_eq!(shlex_quote("simple-url_1.2/a:b"), "simple-url_1.2/a:b");
        assert_eq!(
            shlex_quote("http://127.0.0.1:29483/search?q=hello+world&format=json"),
            "'http://127.0.0.1:29483/search?q=hello+world&format=json'"
        );
        assert_eq!(shlex_quote("a'b"), "'a'\"'\"'b'");
    }

    #[test]
    fn test_quote_plus() {
        assert_eq!(quote_plus("rust lang"), "rust+lang");
        assert_eq!(quote_plus("日本語 test&1"), "%E6%97%A5%E6%9C%AC%E8%AA%9E+test%261");
        assert_eq!(quote_plus("a_b-c.d~e"), "a_b-c.d~e");
    }

    #[test]
    fn test_html_cleaning() {
        let sample = b"<html><head><STYLE>body{color:red}</style><script type='text/javascript'>var x = 1 < 2;</SCRIPT></head><body><h1>Hello &amp; &#x41; &#66; &nbsp;&mdash;</h1><p>  foo\t\tbar  </p>\n\n  \n<noscript>nojs</noscript><p>baz</p></body></html>";
        let cleaned = clean_html_text(sample);
        assert_eq!(cleaned, "Hello & A B \u{00a0}\u{2014} foo bar \n baz");
    }

    #[test]
    fn test_html_unescape_edge_cases() {
        assert_eq!(html_unescape("&amp;&lt;&gt;&quot;"), "&<>\"");
        assert_eq!(html_unescape("&#0;&#x80;&#x110000;"), "\u{FFFD}\u{20ac}\u{FFFD}");
        assert_eq!(html_unescape("&notit;"), "\u{00ac}it;");
        assert_eq!(html_unescape("&unknown;"), "&unknown;");
        assert_eq!(html_unescape("&#x; & ;"), "&#x; & ;");
    }

    #[test]
    fn test_handle_protocol() {
        let cfg = Config {
            rustxng_url: DEFAULT_RUSTXNG_URL.to_string(),
            ssh_host: String::new(),
        };
        let init = handle(&cfg, &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize"})).unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(init["result"]["serverInfo"]["name"], "rustxng-mcp");

        assert!(handle(&cfg, &json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).is_none());

        let ping = handle(&cfg, &json!({"jsonrpc": "2.0", "id": 2, "method": "ping"})).unwrap();
        assert_eq!(ping, json!({"jsonrpc": "2.0", "id": 2, "result": {}}));

        let tools = handle(&cfg, &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"})).unwrap();
        assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 2);

        let unknown_tool = handle(
            &cfg,
            &json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "nope"}}),
        )
        .unwrap();
        assert_eq!(unknown_tool["error"]["code"], -32602);

        let unknown_method = handle(&cfg, &json!({"jsonrpc": "2.0", "id": 5, "method": "foo"})).unwrap();
        assert_eq!(unknown_method["error"]["code"], -32601);
    }
}
