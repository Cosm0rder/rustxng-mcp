use crate::html_entities::HTML5_ENTITIES;

fn invalid_charref(num: u32) -> Option<char> {
    match num {
        0x00 => Some('\u{FFFD}'),
        0x0d => Some('\r'),
        0x80 => Some('\u{20ac}'),
        0x81 => Some('\u{0081}'),
        0x82 => Some('\u{201a}'),
        0x83 => Some('\u{0192}'),
        0x84 => Some('\u{201e}'),
        0x85 => Some('\u{2026}'),
        0x86 => Some('\u{2020}'),
        0x87 => Some('\u{2021}'),
        0x88 => Some('\u{02c6}'),
        0x89 => Some('\u{2030}'),
        0x8a => Some('\u{0160}'),
        0x8b => Some('\u{2039}'),
        0x8c => Some('\u{0152}'),
        0x8d => Some('\u{008d}'),
        0x8e => Some('\u{017d}'),
        0x8f => Some('\u{008f}'),
        0x90 => Some('\u{0090}'),
        0x91 => Some('\u{2018}'),
        0x92 => Some('\u{2019}'),
        0x93 => Some('\u{201c}'),
        0x94 => Some('\u{201d}'),
        0x95 => Some('\u{2022}'),
        0x96 => Some('\u{2013}'),
        0x97 => Some('\u{2014}'),
        0x98 => Some('\u{02dc}'),
        0x99 => Some('\u{2122}'),
        0x9a => Some('\u{0161}'),
        0x9b => Some('\u{203a}'),
        0x9c => Some('\u{0153}'),
        0x9d => Some('\u{009d}'),
        0x9e => Some('\u{017e}'),
        0x9f => Some('\u{0178}'),
        _ => None,
    }
}

fn is_invalid_codepoint(num: u32) -> bool {
    matches!(
        num,
        0x0001..=0x0008
            | 0x000B
            | 0x000E..=0x001F
            | 0x007F..=0x009F
            | 0xFDD0..=0xFDEF
    ) || (num & 0xFFFF) >= 0xFFFE
}

fn push_numeric_charref(out: &mut String, num: u32) {
    if let Some(ch) = invalid_charref(num) {
        out.push(ch);
        return;
    }
    if (0xD800..=0xDFFF).contains(&num) || num > 0x10FFFF {
        out.push('\u{FFFD}');
        return;
    }
    if is_invalid_codepoint(num) {
        return;
    }
    if let Some(ch) = char::from_u32(num) {
        out.push(ch);
    }
}

fn lookup_entity(name: &str) -> Option<&'static str> {
    HTML5_ENTITIES
        .binary_search_by_key(&name, |&(k, _)| k)
        .ok()
        .map(|idx| HTML5_ENTITIES[idx].1)
}

fn is_named_char(c: char) -> bool {
    !matches!(c, '\t' | '\n' | '\x0c' | ' ' | '<' | '&' | '#' | ';')
}

/// Exact port of Python's `html.unescape(s)`.
pub fn html_unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        if bytes[i] != b'&' {
            let next = s[i..].find('&').map(|p| i + p).unwrap_or(len);
            out.push_str(&s[i..next]);
            i = next;
            continue;
        }

        let after_amp = i + 1;
        if after_amp >= len {
            out.push('&');
            break;
        }

        if bytes[after_amp] == b'#' {
            // Numeric decimal: #[0-9]+;?
            let mut j = after_amp + 1;
            if j < len && bytes[j].is_ascii_digit() {
                let mut num: u32 = 0;
                while j < len && bytes[j].is_ascii_digit() {
                    num = num
                        .saturating_mul(10)
                        .saturating_add((bytes[j] - b'0') as u32);
                    j += 1;
                }
                if j < len && bytes[j] == b';' {
                    j += 1;
                }
                push_numeric_charref(&mut out, num);
                i = j;
                continue;
            }
            // Numeric hex: #[xX][0-9a-fA-F]+;?
            if j < len && matches!(bytes[j], b'x' | b'X') {
                let hex_start = j + 1;
                let mut k = hex_start;
                if k < len && bytes[k].is_ascii_hexdigit() {
                    let mut num: u32 = 0;
                    while k < len && bytes[k].is_ascii_hexdigit() {
                        let d = match bytes[k] {
                            b'0'..=b'9' => (bytes[k] - b'0') as u32,
                            b'a'..=b'f' => (bytes[k] - b'a' + 10) as u32,
                            b'A'..=b'F' => (bytes[k] - b'A' + 10) as u32,
                            _ => unreachable!(),
                        };
                        num = num.saturating_mul(16).saturating_add(d);
                        k += 1;
                    }
                    if k < len && bytes[k] == b';' {
                        k += 1;
                    }
                    push_numeric_charref(&mut out, num);
                    i = k;
                    continue;
                }
            }
            out.push('&');
            i = after_amp;
            continue;
        }

        // Named charref: [^\t\n\f <&#;]{1,32};?
        let mut char_count = 0usize;
        let mut end = after_amp;
        for (rel_idx, ch) in s[after_amp..].char_indices() {
            if char_count < 32 && is_named_char(ch) {
                char_count += 1;
                end = after_amp + rel_idx + ch.len_utf8();
            } else {
                break;
            }
        }
        if char_count == 0 {
            out.push('&');
            i = after_amp;
            continue;
        }
        if end < len && bytes[end] == b';' {
            end += 1;
        }
        let name = &s[after_amp..end];
        if let Some(val) = lookup_entity(name) {
            out.push_str(val);
        } else {
            // Find the longest matching prefix of length >= 2 chars (Python: range(len(s)-1, 1, -1))
            let mut matched = false;
            let mut char_bounds: Vec<usize> = name.char_indices().map(|(idx, _)| idx).collect();
            // char_bounds[k] is the byte offset of the k-th char (0-based).
            // Prefix of k chars is &name[..char_bounds[k]] for k in (2..char_bounds.len()).rev()
            if char_bounds.len() > 2 {
                // Ensure we test prefixes from length (char_len - 1) down to 2
                for k in (2..char_bounds.len()).rev() {
                    let byte_end = char_bounds[k];
                    if let Some(val) = lookup_entity(&name[..byte_end]) {
                        out.push_str(val);
                        out.push_str(&name[byte_end..]);
                        matched = true;
                        break;
                    }
                }
            }
            let _ = &mut char_bounds;
            if !matched {
                out.push('&');
                out.push_str(name);
            }
        }
        i = end;
    }

    out
}
