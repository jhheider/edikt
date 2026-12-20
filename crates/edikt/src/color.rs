//! Minimal ANSI colorization for JSON/JSONC output and unified diffs.

/// Colorize a JSON/JSONC string with balanced ANSI escape codes.
///
/// Object keys are cyan, string values green, booleans/null/non-finite magenta,
/// numbers yellow, and structural punctuation and comments dim gray.
pub fn colorize_json(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 4);
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        match b {
            // Whitespace: verbatim.
            b' ' | b'\t' | b'\r' | b'\n' => {
                out.push(b as char);
                i += 1;
            }
            // JSONC line comment `//...`
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'/' => {
                let start = i;
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                push_ansi(&mut out, "90", &s[start..i]);
            }
            // JSONC block comment `/*...*/`
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                let start = i;
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                if i + 1 < bytes.len() {
                    i += 2;
                } else {
                    i = bytes.len();
                }
                push_ansi(&mut out, "90", &s[start..i]);
            }
            // Quoted string (double or single for JSON5).
            b'"' | b'\'' => {
                let quote = b;
                let start = i;
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i = (i + 2).min(bytes.len());
                    } else if bytes[i] == quote {
                        i += 1;
                        break;
                    } else {
                        i += 1;
                    }
                }
                // Keys are followed (past whitespace/comments) by `:`.
                let code = if next_significant_is_colon(bytes, i) {
                    "36" // cyan for keys
                } else {
                    "32" // green for string values
                };
                push_ansi(&mut out, code, &s[start..i]);
            }
            // Structural punctuation.
            b'{' | b'[' | b'}' | b']' | b',' | b':' => {
                push_ansi(&mut out, "90", &s[i..i + 1]);
                i += 1;
            }
            // Numbers (including JSON5 `-Infinity`/`+Infinity`/`NaN` edge).
            b'0'..=b'9' | b'.' | b'-' | b'+' => {
                if let Some(end) = scan_non_finite(s, i) {
                    push_ansi(&mut out, "35", &s[i..end]);
                    i = end;
                } else {
                    let start = i;
                    i += 1;
                    while i < bytes.len()
                        && matches!(
                            bytes[i],
                            b'0'..=b'9'
                                | b'.'
                                | b'e'
                                | b'E'
                                | b'+'
                                | b'-'
                                | b'x'
                                | b'X'
                                | b'a'..=b'f'
                                | b'A'..=b'F'
                        )
                    {
                        i += 1;
                    }
                    push_ansi(&mut out, "33", &s[start..i]);
                }
            }
            // Keywords (`true`, `false`, `null`, `Infinity`, `NaN`) or JSON5 bare keys.
            _ if b.is_ascii_alphabetic() || b == b'_' || b == b'$' => {
                let start = i;
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'$')
                {
                    i += 1;
                }
                let word = &s[start..i];
                if matches!(word, "true" | "false" | "null" | "Infinity" | "NaN") {
                    push_ansi(&mut out, "35", word);
                } else if next_significant_is_colon(bytes, i) {
                    push_ansi(&mut out, "36", word);
                } else {
                    out.push_str(word);
                }
            }
            // Any other UTF-8 character verbatim.
            _ => {
                let ch = s[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }

    out
}

/// Colorize a unified diff string with balanced ANSI escape codes.
pub fn colorize_diff(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + s.len() / 8);
    for chunk in s.split_inclusive('\n') {
        let (line, eol) = match chunk.strip_suffix('\n') {
            Some(l) => (l, "\n"),
            None => (chunk, ""),
        };
        if line.starts_with("---") || line.starts_with("+++") {
            push_ansi(&mut out, "1", line);
        } else if line.starts_with("@@") {
            push_ansi(&mut out, "36", line);
        } else if line.starts_with('+') {
            push_ansi(&mut out, "32", line);
        } else if line.starts_with('-') {
            push_ansi(&mut out, "31", line);
        } else {
            out.push_str(line);
        }
        out.push_str(eol);
    }
    out
}

fn push_ansi(out: &mut String, code: &str, text: &str) {
    out.push_str("\x1b[");
    out.push_str(code);
    out.push('m');
    out.push_str(text);
    out.push_str("\x1b[0m");
}

fn scan_non_finite(s: &str, i: usize) -> Option<usize> {
    let rest = &s[i..];
    for lit in ["-Infinity", "+Infinity", "Infinity", "NaN"] {
        if rest.starts_with(lit) {
            let end = i + lit.len();
            if end == s.len() || !s.as_bytes()[end].is_ascii_alphanumeric() {
                return Some(end);
            }
        }
    }
    None
}

fn next_significant_is_colon(bytes: &[u8], mut i: usize) -> bool {
    while i < bytes.len() {
        match bytes[i] {
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'/' => {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = if i + 1 < bytes.len() {
                    i + 2
                } else {
                    bytes.len()
                };
            }
            b':' => return true,
            _ => return false,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip_ansi(s: &str) -> String {
        let mut out = String::new();
        let mut chars = s.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                for ch in chars.by_ref() {
                    if ch == 'm' {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    #[test]
    fn colorize_json_preserves_text_and_balances_resets() {
        let input = "{\n  // note\n  \"key\": \"val\\\"true\",\n  \"n\": -1.5e+2,\n  \"b\": true,\n  \"z\": null,\n  \"inf\": -Infinity\n}\n";
        let colored = colorize_json(input);
        assert_eq!(strip_ansi(&colored), input);
        let opens = colored.matches("\x1b[").count();
        let closes = colored.matches("\x1b[0m").count();
        assert_eq!(
            opens,
            closes * 2,
            "every open code must have a matching reset"
        );
        assert!(colored.contains("\x1b[36m\"key\"\x1b[0m"));
        assert!(colored.contains("\x1b[32m\"val\\\"true\"\x1b[0m"));
        assert!(colored.contains("\x1b[33m-1.5e+2\x1b[0m"));
        assert!(colored.contains("\x1b[35mtrue\x1b[0m"));
        assert!(colored.contains("\x1b[35mnull\x1b[0m"));
        assert!(colored.contains("\x1b[35m-Infinity\x1b[0m"));
        assert!(colored.contains("\x1b[90m// note\x1b[0m"));
    }

    #[test]
    fn colorize_json_leaves_plain_text_uncorrupted() {
        let input = "hello true false null 123";
        // Not valid JSON, but keywords are balanced and plain words stay clean.
        let colored = colorize_json(input);
        assert_eq!(strip_ansi(&colored), input);
        assert!(colored.starts_with("hello "));
        let opens = colored.matches("\x1b[").count();
        let closes = colored.matches("\x1b[0m").count();
        assert_eq!(opens, closes * 2);
    }

    #[test]
    fn colorize_diff_marks_headers_hunks_and_changes() {
        let d = "--- a/f\n+++ b/f\n@@ -1,2 +1,2 @@\n-old\n+new\n ctx\n";
        let c = colorize_diff(d);
        assert_eq!(strip_ansi(&c), d);
        assert!(c.contains("\x1b[1m--- a/f\x1b[0m"));
        assert!(c.contains("\x1b[36m@@ -1,2 +1,2 @@\x1b[0m"));
        assert!(c.contains("\x1b[31m-old\x1b[0m"));
        assert!(c.contains("\x1b[32m+new\x1b[0m"));
    }
}
