//! Project a `.env` / `.properties` CST onto the [`Value`] model: a flat object
//! of string entries.

use crate::parser::Dialect;
use crate::syntax::{Sk, SyntaxNode};
use edikt_core::Value;

pub(crate) fn to_value(root: &SyntaxNode, dialect: Dialect) -> Value {
    let pairs = root
        .children()
        .filter(|n| n.kind() == Sk::Entry)
        .map(|entry| (entry_key(&entry), Value::Str(entry_value(&entry, dialect))))
        .collect();
    Value::Object(pairs)
}

pub(crate) fn entry_key(entry: &SyntaxNode) -> String {
    entry
        .children_with_tokens()
        .filter_map(|e| e.into_token())
        .find(|t| t.kind() == Sk::Key)
        .map(|t| t.text().to_string())
        .unwrap_or_default()
}

pub(crate) fn entry_value(entry: &SyntaxNode, dialect: Dialect) -> String {
    let raw = entry
        .children()
        .find(|n| n.kind() == Sk::Value)
        .map(|v| v.text().to_string())
        .unwrap_or_default();
    if dialect != Dialect::Properties {
        return raw;
    }
    strip_continuations(&raw)
}

/// Strip Java `.properties` backslash line continuations (both `\\\n` and
/// `\\\r\n`) plus leading horizontal whitespace on continuation lines. An even
/// run of backslashes before a newline is escaped backslashes, not a
/// continuation.
fn strip_continuations(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'\\' {
                i += 1;
            }
            let count = i - start;
            if count % 2 == 1 {
                let eol_len = if i + 1 < bytes.len() && bytes[i] == b'\r' && bytes[i + 1] == b'\n' {
                    2
                } else if i < bytes.len() && bytes[i] == b'\n' {
                    1
                } else {
                    0
                };
                if eol_len > 0 {
                    // Keep all preceding escaped backslash pairs; drop the
                    // single continuation backslash, the line ending, and
                    // leading horizontal whitespace on the next line.
                    out.push_str(&raw[start..i - 1]);
                    i += eol_len;
                    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | 0x0c) {
                        i += 1;
                    }
                    continue;
                }
            }
            out.push_str(&raw[start..i]);
        } else {
            let ch = raw[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}
