//! edikt frontmatter lens: **losslessly edit the metadata block at the top of
//! a Markdown file, body byte-for-byte untouched.**
//!
//! Frontmatter is structured config embedded in prose: a YAML/TOML/JSON block
//! fenced off at the very start of a document. This crate is a thin *lens*, not
//! a new parser; it splits the file into three parts,
//!
//! ```text
//!   prefix   the opening fence line (opaque)
//!   block    the metadata, parsed by edikt's existing YAML/TOML/JSON engine
//!   suffix   the closing fence plus the entire document body (opaque)
//! ```
//!
//! and wraps the parsed block in a [`Document`] whose only non-delegating method
//! is [`Document::to_source`], which re-splices `prefix + block + suffix`. Every
//! query, assignment, and conversion edikt already does inside a config file
//! works on the block; the body is never touched.
//!
//! ## Supported containers (v1)
//!
//! - **YAML** - `---` fence, closed by `---` or `...` (Pandoc).
//! - **TOML** - `+++` fence (Hugo, Zola).
//! - **Tagged** - `---yaml` / `---toml` / `---json` opening fence, closed by `---`.
//! - **JSON (bare brace)** - a `{ ... }` object at byte 0 (Hugo); the closing
//!   brace is found by string-aware matching.
//! - **Commented (PEP 723)** - a `# /// name` ... `# ///` block in a
//!   host-language file (Python for uv, shell for scriptbox), optionally after a
//!   shebang. The block is TOML once each line's `# ` prefix is stripped; the
//!   prefix is re-applied on serialize. v1 requires the canonical `# `/bare-`#`
//!   prefix and the block at the head of the file.
//!
//! Line endings (CRLF, LF, or mixed) and a leading UTF-8 byte-order mark
//! round-trip in every container; lines an edit adds take the block's
//! dominant ending, as in the inner engines.
//!
//! ```
//! use edikt_frontmatter::{Document, parse, parse_expr};
//!
//! let mut doc = parse("---\ntitle: \"Hi\"\ndraft: true\n---\nBody.\n").unwrap();
//! doc.apply(&parse_expr(".draft = false").unwrap()).unwrap();
//! assert_eq!(doc.to_source(), "---\ntitle: \"Hi\"\ndraft: false\n---\nBody.\n");
//! ```

// The edikt-core types that appear in this crate's own public API, re-exported
// so a dependent can call these methods without also taking a direct
// edikt-core dependency (jhheider/edikt#66). `parse` is aliased because this
// crate's own `parse` is the document parser.
pub use edikt_core::{
    CommentKind, Commented, Document, EditError, Expr, Feature, Step, Value, json,
    parse as parse_expr,
};

/// Capabilities reported statically for the lens. The live per-document set is
/// delegated to the inner block (see [`Document::features`]); this superset is
/// only for the CLI's output-format suggestions, and every inner container
/// (YAML/TOML/JSON) sits within it.
pub const FEATURES: &[Feature] = &[
    Feature::Comments,
    Feature::Nesting,
    Feature::Arrays,
    Feature::TypedScalars,
];

/// A parse failure: no frontmatter block, an unterminated fence, an unknown
/// language tag, or a failure parsing the block itself.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{msg}")]
pub struct ParseError {
    pub msg: String,
}

impl ParseError {
    fn new(msg: impl Into<String>) -> Self {
        ParseError { msg: msg.into() }
    }
}

/// The inner serialization of a frontmatter block.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Lang {
    Yaml,
    Toml,
    Json,
}

impl Lang {
    fn name(self) -> &'static str {
        match self {
            Lang::Yaml => "yaml",
            Lang::Toml => "toml",
            Lang::Json => "json",
        }
    }
}

/// A Markdown document viewed through its frontmatter block.
pub struct Frontmatter {
    prefix: String,
    inner: Box<dyn Document>,
    suffix: String,
    /// The block's own format: what a query renders in, since "frontmatter" is
    /// a lens, not an emittable format.
    inner_fmt: &'static str,
    /// A commented host-language block (PEP 723 `# ///`): the inner engine sees
    /// the block with its per-line `# ` prefix stripped, and [`Document::to_source`]
    /// re-applies the prefix. `false` for fenced Markdown blocks.
    commented: bool,
}

/// Parse `src` as a frontmatter-bearing document: split off the block, parse it
/// with the matching engine, keep the rest opaque.
pub fn parse(src: &str) -> Result<Frontmatter, ParseError> {
    // A byte-order mark sits before the fence: detect past it, and keep it as
    // the first byte of the opaque prefix so it round-trips.
    let (bom, src) = edikt_core::text::split_bom(src);
    let with_bom = |prefix: &str| edikt_core::text::with_bom(bom, prefix.to_string());
    // A commented host-language block (`# /// name` ... `# ///`) is detected
    // first, so a shebang-led script isn't mistaken for a fence-less document.
    // Its inner is always TOML, once de-commented.
    if let Some(c) = detect_commented(src)? {
        let inner =
            Box::new(edikt_toml::parse(&c.block).map_err(|e| ParseError::new(e.to_string()))?);
        return Ok(Frontmatter {
            prefix: with_bom(c.prefix),
            inner,
            suffix: c.suffix.to_string(),
            inner_fmt: Lang::Toml.name(),
            commented: true,
        });
    }

    let Split {
        prefix,
        block,
        suffix,
        lang,
    } = split(src)?;
    let inner: Box<dyn Document> = match lang {
        Lang::Yaml => {
            Box::new(edikt_yaml::parse(block).map_err(|e| ParseError::new(e.to_string()))?)
        }
        Lang::Toml => {
            Box::new(edikt_toml::parse(block).map_err(|e| ParseError::new(e.to_string()))?)
        }
        Lang::Json => {
            Box::new(edikt_jsonc::parse(block).map_err(|e| ParseError::new(e.to_string()))?)
        }
    };
    Ok(Frontmatter {
        prefix: with_bom(prefix),
        inner,
        suffix: suffix.to_string(),
        inner_fmt: lang.name(),
        commented: false,
    })
}

impl Document for Frontmatter {
    fn to_source(&self) -> String {
        // The only non-delegating method: re-splice the edited (or untouched)
        // block between the opaque prefix and suffix. This is the whole moat -
        // the body's bytes are the `suffix` we captured verbatim at parse time.
        // A commented block is re-prefixed line by line first.
        let body = self.inner.to_source();
        let block = if self.commented {
            recomment(&body)
        } else {
            body
        };
        format!("{}{}{}", self.prefix, block, self.suffix)
    }
    fn to_value(&self) -> Value {
        self.inner.to_value()
    }
    fn features(&self) -> &'static [Feature] {
        self.inner.features()
    }
    fn apply(&mut self, expr: &Expr) -> Result<Vec<String>, EditError> {
        self.inner.apply(expr)
    }
    fn has_comments(&self) -> bool {
        self.inner.has_comments()
    }
    fn to_commented(&self) -> Option<Commented> {
        self.inner.to_commented()
    }
    fn source_slice(&self, path: &[Step]) -> Vec<String> {
        self.inner.source_slice(path)
    }
    fn set_comment(
        &mut self,
        path: &[Step],
        kind: CommentKind,
        text: &str,
    ) -> Result<Vec<String>, EditError> {
        self.inner.set_comment(path, kind, text)
    }
    fn delete_comment(&mut self, path: &[Step], kind: CommentKind) -> Result<(), EditError> {
        self.inner.delete_comment(path, kind)
    }
    fn set_comment_in_doc(
        &mut self,
        doc: usize,
        path: &[Step],
        kind: CommentKind,
        text: &str,
    ) -> Result<Vec<String>, EditError> {
        self.inner.set_comment_in_doc(doc, path, kind, text)
    }
    fn delete_comment_in_doc(
        &mut self,
        doc: usize,
        path: &[Step],
        kind: CommentKind,
    ) -> Result<(), EditError> {
        self.inner.delete_comment_in_doc(doc, path, kind)
    }
    fn inner_format(&self) -> Option<&'static str> {
        Some(self.inner_fmt)
    }
}

struct Split<'a> {
    prefix: &'a str,
    block: &'a str,
    suffix: &'a str,
    lang: Lang,
}

const YAML_CLOSE: &[&str] = &["---", "..."];
const TOML_CLOSE: &[&str] = &["+++"];
const DASH_CLOSE: &[&str] = &["---"];

/// Locate the frontmatter block at the very start of `src`.
fn split(src: &str) -> Result<Split<'_>, ParseError> {
    // Bare-brace JSON (Hugo): the first non-whitespace byte is `{`, and the
    // block is the object itself, body following its matching `}`.
    if src.trim_start().starts_with('{') {
        let start = src.len() - src.trim_start().len();
        let end = match_braces(src, start)
            .ok_or_else(|| ParseError::new("unterminated JSON frontmatter (no matching `}`)"))?;
        return Ok(Split {
            prefix: &src[..start],
            block: &src[start..=end],
            suffix: &src[end + 1..],
            lang: Lang::Json,
        });
    }

    // Fenced: the first line is the opening fence.
    let Some(first_end) = src.find('\n').map(|i| i + 1) else {
        return Err(ParseError::new(
            "no frontmatter block at the start of the document",
        ));
    };
    let opener = src[..first_end].trim_end();
    let (close, lang): (&[&str], Lang) = if opener == "---" {
        (YAML_CLOSE, Lang::Yaml)
    } else if opener == "+++" {
        (TOML_CLOSE, Lang::Toml)
    } else if let Some(tag) = opener.strip_prefix("---") {
        match tag.trim() {
            "yaml" | "yml" => (YAML_CLOSE, Lang::Yaml),
            "toml" => (DASH_CLOSE, Lang::Toml),
            "json" | "json5" | "jsonc" => (DASH_CLOSE, Lang::Json),
            other => {
                return Err(ParseError::new(format!(
                    "unsupported frontmatter language tag `{other}` \
                     (expected yaml, toml, or json)"
                )));
            }
        }
    } else {
        return Err(ParseError::new(
            "no frontmatter block at the start of the document",
        ));
    };

    // Scan the lines after the opener for the closing fence.
    let mut offset = first_end;
    while offset < src.len() {
        let line_end = src[offset..]
            .find('\n')
            .map(|i| offset + i + 1)
            .unwrap_or(src.len());
        if close.contains(&src[offset..line_end].trim_end()) {
            return Ok(Split {
                prefix: &src[..first_end],
                block: &src[first_end..offset],
                suffix: &src[offset..],
                lang,
            });
        }
        offset = line_end;
    }
    Err(ParseError::new(format!(
        "unterminated frontmatter (opened with `{opener}`, no closing fence)"
    )))
}

/// A de-commented host-language block plus the opaque bytes around it.
struct CommentedBlock<'a> {
    prefix: &'a str,
    /// The block with each line's `# ` / `#` prefix removed: clean TOML.
    block: String,
    suffix: &'a str,
}

/// Detect a commented host-language frontmatter block (PEP 723: `# /// name`
/// ... `# ///`) at the start or mid-file (after an optional shebang, module
/// docstring, comments, or preamble). Returns `Ok(None)` when there is no such
/// opener (so the caller falls through to fenced detection), and an error when
/// an opener is found but the block is malformed or unterminated.
///
/// Skips lines inside triple-quoted strings (`"""` / `'''`) so a docstring
/// mentioning `# /// script` is never mistaken for an opener. Requires the
/// canonical `# ` / bare-`#` line prefix inside the block body and a valid
/// block name (`[A-Za-z0-9_-]+`).
fn detect_commented(src: &str) -> Result<Option<CommentedBlock<'_>>, ParseError> {
    // If the document itself opens with a Markdown/Hugo frontmatter fence,
    // don't scan into the prose body looking for `# ///`.
    let first_non_empty = src.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let ft = first_non_empty.trim_start();
    if ft.starts_with("---") || ft.starts_with("+++") || ft.starts_with('{') {
        return Ok(None);
    }

    let mut offset = 0;
    let mut in_triple: Option<&str> = None;
    let mut found: Option<(usize, &str)> = None;

    while offset < src.len() {
        let line_end = src[offset..]
            .find('\n')
            .map(|i| offset + i + 1)
            .unwrap_or(src.len());
        let (content, _term) = edikt_core::text::split_ending(&src[offset..line_end]);

        if let Some(delim) = in_triple {
            if content.contains(delim) {
                in_triple = None;
            }
            offset = line_end;
            continue;
        }

        // Check for column-0 `# /// <name>` opener (PEP 723).
        if let Some(rest) = content.strip_prefix("# /// ") {
            let name = rest.trim_end();
            if !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            {
                found = Some((line_end, name));
                break;
            }
        }

        // Track entering (and not closing on the same line) a triple-quoted string.
        for delim in ["\"\"\"", "'''"] {
            let count = content.matches(delim).count();
            if count % 2 == 1 {
                in_triple = Some(delim);
                break;
            }
        }

        offset = line_end;
    }

    let Some((opener_end, name)) = found else {
        return Ok(None);
    };

    let mut offset = opener_end;
    let mut block = String::new();
    while offset < src.len() {
        let line_end = src[offset..]
            .find('\n')
            .map(|i| offset + i + 1)
            .unwrap_or(src.len());
        let line = &src[offset..line_end];
        let (content, term) = edikt_core::text::split_ending(line);
        if content.trim_end() == "# ///" {
            return Ok(Some(CommentedBlock {
                prefix: &src[..opener_end],
                block,
                suffix: &src[offset..],
            }));
        }
        // De-comment the body line: bare `#` is a blank line, `# x` yields `x`.
        if content == "#" {
            // blank line, contributes only its terminator
        } else if let Some(payload) = content.strip_prefix("# ") {
            block.push_str(payload);
        } else {
            return Err(ParseError::new(format!(
                "malformed commented frontmatter: line is not `# ...` or `#`: `{content}`"
            )));
        }
        block.push_str(term);
        offset = line_end;
    }
    Err(ParseError::new(format!(
        "unterminated commented frontmatter (opened with `# /// {name}`, no `# ///` close)"
    )))
}

/// Re-apply the canonical comment prefix to each line of an edited block: a
/// non-empty line becomes `# <line>`, an empty line becomes bare `#`. The
/// inverse of the de-comment in [`detect_commented`], so an unedited block
/// round-trips byte-for-byte.
fn recomment(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + s.len() / 4 + 8);
    for line in s.split_inclusive('\n') {
        let (content, term) = edikt_core::text::split_ending(line);
        if content.is_empty() {
            out.push('#');
        } else {
            out.push_str("# ");
            out.push_str(content);
        }
        out.push_str(term);
    }
    out
}

/// Byte index of the `}` matching the `{` at `start`, honoring JSON strings and
/// escapes. Only ASCII bytes are inspected, so the index is always a valid char
/// boundary.
fn match_braces(src: &str, start: usize) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut depth = 0usize;
    let mut in_str = false;
    let mut escaped = false;
    for (i, &b) in bytes.iter().enumerate().skip(start) {
        if in_str {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
        } else {
            match b {
                b'"' => in_str = true,
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use edikt_core::parse as parse_expr;

    fn src_of(input: &str, expr: &str) -> String {
        let mut doc = parse(input).expect("parse frontmatter");
        doc.apply(&parse_expr(expr).unwrap()).expect("apply");
        doc.to_source()
    }

    fn query(input: &str, path: &str) -> Vec<Value> {
        let doc = parse(input).expect("parse frontmatter");
        edikt_core::eval(&parse_expr(path).unwrap(), &doc.to_value()).unwrap()
    }

    const YAML_DOC: &str = "---\ntitle: Hello\nstatus: Drafted\n---\n# Body\n\nProse here.\n";

    #[test]
    fn round_trips_untouched() {
        let doc = parse(YAML_DOC).unwrap();
        assert_eq!(doc.to_source(), YAML_DOC, "unedited round-trip is identity");
    }

    #[test]
    fn edits_only_the_block_body_survives() {
        let out = src_of(YAML_DOC, r#".status = "Shipped""#);
        assert_eq!(
            out,
            "---\ntitle: Hello\nstatus: Shipped\n---\n# Body\n\nProse here.\n"
        );
        // The body after the closing fence is byte-for-byte intact.
        assert!(out.ends_with("# Body\n\nProse here.\n"));
    }

    #[test]
    fn queries_the_block() {
        assert_eq!(query(YAML_DOC, ".title"), vec![Value::Str("Hello".into())]);
    }

    #[test]
    fn toml_fence() {
        let doc = "+++\ntitle = \"T\"\n+++\nbody\n";
        assert_eq!(
            src_of(doc, r#".title = "U""#),
            "+++\ntitle = \"U\"\n+++\nbody\n"
        );
    }

    #[test]
    fn tagged_json_fence() {
        let doc = "---json\n{\"a\": 1}\n---\nbody\n";
        assert_eq!(query(doc, ".a"), vec![Value::Int(1)]);
        assert_eq!(src_of(doc, ".a = 2"), "---json\n{\"a\": 2}\n---\nbody\n");
    }

    #[test]
    fn yaml_closed_by_dots() {
        let doc = "---\nk: 1\n...\nbody\n";
        let out = src_of(doc, ".k = 2");
        assert_eq!(out, "---\nk: 2\n...\nbody\n", "`...` close is preserved");
    }

    #[test]
    fn bare_brace_json() {
        let doc = "{\n  \"title\": \"Hugo\"\n}\n\nBody text.\n";
        assert_eq!(query(doc, ".title"), vec![Value::Str("Hugo".into())]);
        let out = src_of(doc, r#".title = "Edited""#);
        assert_eq!(out, "{\n  \"title\": \"Edited\"\n}\n\nBody text.\n");
    }

    #[test]
    fn bare_brace_ignores_braces_in_strings() {
        // A `}` inside a string value must not end the block early.
        let doc = "{\"re\": \"a}b\", \"n\": 1}\nbody\n";
        let d = parse(doc).unwrap();
        assert_eq!(d.to_source(), doc);
        assert_eq!(query(doc, ".n"), vec![Value::Int(1)]);
    }

    #[test]
    fn crlf_body_preserved() {
        let doc = "---\r\ntitle: X\r\n---\r\nbody\r\n";
        let out = src_of(doc, r#".title = "Y""#);
        assert!(
            out.ends_with("---\r\nbody\r\n"),
            "CRLF body intact: {out:?}"
        );
    }

    #[test]
    fn crlf_toml_blocks_keep_crlf_on_edit() {
        // The inner TOML engine used to write the whole block back LF.
        let md = "+++\r\na = 1\r\n+++\r\nbody\r\n";
        assert_eq!(src_of(md, ".a = 2"), "+++\r\na = 2\r\n+++\r\nbody\r\n");
        assert_eq!(
            src_of(md, ".b = 2"),
            "+++\r\na = 1\r\nb = 2\r\n+++\r\nbody\r\n"
        );
        let py = "# /// script\r\n# a = 1\r\n# ///\r\nprint(1)\r\n";
        assert_eq!(
            src_of(py, ".t.k = 2"),
            "# /// script\r\n# a = 1\r\n#\r\n# [t]\r\n# k = 2\r\n# ///\r\nprint(1)\r\n"
        );
    }

    #[test]
    fn a_bom_before_the_fence_survives() {
        // The BOM hid the opening fence ("no frontmatter block").
        let md = "\u{FEFF}---\ntitle: X\n---\nbody\n";
        assert_eq!(parse(md).unwrap().to_source(), md);
        assert_eq!(query(md, ".title"), vec![Value::Str("X".into())]);
        assert_eq!(
            src_of(md, r#".title = "Z""#),
            "\u{FEFF}---\ntitle: Z\n---\nbody\n"
        );
    }

    #[test]
    fn no_frontmatter_errors() {
        let e = parse("# Just a heading\n\nno block here\n").err().unwrap();
        assert!(e.to_string().contains("no frontmatter block"), "{e}");
    }

    #[test]
    fn unterminated_errors() {
        let e = parse("---\ntitle: X\n").err().unwrap();
        assert!(e.to_string().contains("unterminated"), "{e}");
    }

    #[test]
    fn unknown_tag_errors() {
        let e = parse("---xml\n<a/>\n---\n").err().unwrap();
        assert!(
            e.to_string()
                .contains("unsupported frontmatter language tag"),
            "{e}"
        );
    }

    #[test]
    fn document_methods_delegate_to_the_block() {
        let doc = parse(YAML_DOC).unwrap();
        // features/has_comments/source_slice all delegate to the inner block.
        assert!(doc.features().contains(&Feature::Comments));
        let with_comment = "---\ntitle: X  # note\n---\nbody\n";
        assert!(parse(with_comment).unwrap().has_comments());
        assert!(!parse(YAML_DOC).unwrap().has_comments());
        // A structural source slice comes from the block, in its own syntax.
        let slices = doc.source_slice(&[Step::Field("title".into())]);
        assert_eq!(slices, vec!["Hello".to_string()]);
        // to_commented delegates too.
        assert!(doc.to_commented().is_some());
    }

    #[test]
    fn bare_brace_handles_escaped_quote() {
        // An escaped quote inside a JSON string must not end the string early.
        let doc = "{\"s\": \"a\\\"}b\", \"n\": 1}\nbody\n";
        let d = parse(doc).unwrap();
        assert_eq!(d.to_source(), doc);
        assert_eq!(query(doc, ".n"), vec![Value::Int(1)]);
    }

    #[test]
    fn roundtrips_every_fixture() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/markdown");
        let mut count = 0;
        for entry in std::fs::read_dir(&dir).expect("fixtures/markdown directory") {
            let path = entry.unwrap().path();
            // `.py` holds PEP 723 blocks, which the CLI reads with `-t markdown`.
            if !matches!(path.extension().and_then(|e| e.to_str()), Some("md" | "py")) {
                continue;
            }
            let src = std::fs::read_to_string(&path).unwrap();
            assert_eq!(
                parse(&src).unwrap().to_source(),
                src,
                "round-trip must be byte-identical: {}",
                path.display()
            );
            count += 1;
        }
        assert!(count >= 3, "expected markdown fixtures, found {count}");
    }

    #[test]
    fn mid_document_rule_is_not_a_fence() {
        // A `---` inside the body (a horizontal rule) must not be mistaken for
        // the closing fence; only the first one after the opener closes it.
        let doc = "---\nk: 1\n---\n\nBefore rule.\n\n---\n\nAfter rule.\n";
        let out = src_of(doc, ".k = 2");
        assert_eq!(
            out,
            "---\nk: 2\n---\n\nBefore rule.\n\n---\n\nAfter rule.\n"
        );
    }

    const PEP723: &str = "#!/usr/bin/env -S uv run\n# /// script\n# requires-python = \">=3.11\"\n# dependencies = [\n#   \"requests\",\n# ]\n# ///\n\nimport requests\n";

    #[test]
    fn commented_round_trips_untouched() {
        let doc = parse(PEP723).unwrap();
        assert_eq!(doc.to_source(), PEP723, "de-comment/re-comment is identity");
    }

    #[test]
    fn commented_queries_the_block() {
        assert_eq!(
            query(PEP723, r#".["requires-python"]"#),
            vec![Value::Str(">=3.11".into())]
        );
    }

    #[test]
    fn commented_edits_reapply_prefix_body_survives() {
        let out = src_of(PEP723, r#".["requires-python"] = ">=3.12""#);
        assert!(
            out.contains("# requires-python = \">=3.12\""),
            "prefix re-applied: {out}"
        );
        // Shebang, the other block lines, and the Python body are all intact.
        assert!(out.starts_with("#!/usr/bin/env -S uv run\n# /// script\n"));
        assert!(out.ends_with("# ///\n\nimport requests\n"));
        assert!(out.contains("#   \"requests\","), "array line kept: {out}");
    }

    #[test]
    fn reports_inner_format() {
        // A query renders in the block's own format, so the lens must name it.
        assert_eq!(parse(YAML_DOC).unwrap().inner_format(), Some("yaml"));
        assert_eq!(parse(PEP723).unwrap().inner_format(), Some("toml"));
        assert_eq!(
            parse("+++\nx = 1\n+++\n").unwrap().inner_format(),
            Some("toml")
        );
        assert_eq!(
            parse("---json\n{\"a\":1}\n---\n").unwrap().inner_format(),
            Some("json")
        );
    }

    #[test]
    fn commented_without_shebang() {
        let doc = "# /// script\n# x = 1\n# ///\nbody\n";
        assert_eq!(
            src_of(doc, ".x = 2"),
            "# /// script\n# x = 2\n# ///\nbody\n"
        );
    }

    #[test]
    fn commented_blank_line_round_trips() {
        // A bare `#` blank line inside the block survives an edit elsewhere.
        let doc = "# /// script\n# a = 1\n#\n# b = 2\n# ///\n";
        let out = src_of(doc, ".a = 9");
        assert_eq!(out, "# /// script\n# a = 9\n#\n# b = 2\n# ///\n");
    }

    #[test]
    fn commented_unterminated_errors() {
        let e = parse("# /// script\n# x = 1\n").err().unwrap();
        assert!(e.to_string().contains("unterminated commented"), "{e}");
    }

    #[test]
    fn commented_malformed_line_errors() {
        let e = parse("# /// script\nnot a comment\n# ///\n").err().unwrap();
        assert!(e.to_string().contains("malformed commented"), "{e}");
    }

    #[test]
    fn bare_triple_slash_is_not_an_opener() {
        // `# ///` with no name is a closer shape; on its own it is not
        // frontmatter, and detection falls through to the fenced path.
        let e = parse("# ///\n# x = 1\n").err().unwrap();
        assert!(e.to_string().contains("no frontmatter block"), "{e}");
    }

    #[test]
    fn preserves_block_comments_on_edit() {
        // A YAML comment inside the block survives an unrelated edit (the inner
        // engine's job; the lens must not disturb it).
        let doc = "---\ntitle: X  # keep me\nn: 1\n---\nbody\n";
        let out = src_of(doc, ".n = 2");
        assert!(out.contains("# keep me"), "block comment kept: {out}");
    }

    #[test]
    fn commented_midfile_after_docstring_and_ignores_fake_opener_in_docstring() {
        let script = "#!/usr/bin/env -S uv run\n\"\"\"Example script.\n\n# /// script\nfake = true\n# ///\n\"\"\"\n# /// script\n# requires-python = \">=3.11\"\n# dependencies = [\"httpx\"]\n# ///\n\nimport httpx\n";
        let doc = parse(script).unwrap();
        assert_eq!(doc.to_source(), script);
        assert_eq!(
            query(script, r#".["requires-python"]"#),
            vec![Value::Str(">=3.11".into())]
        );
        let out = src_of(script, r#".["requires-python"] = ">=3.13""#);
        assert!(out.contains("fake = true"), "docstring untouched: {out}");
        assert!(
            out.contains("# requires-python = \">=3.13\""),
            "real block edited: {out}"
        );
        assert!(out.ends_with("# ///\n\nimport httpx\n"));
    }

    #[test]
    fn markdown_body_with_pep723_example_uses_markdown_frontmatter() {
        let md = "---\ntitle: Guide\n---\n\n```python\n# /// script\n# x = 1\n# ///\n```\n";
        let doc = parse(md).unwrap();
        assert_eq!(doc.inner_format(), Some("yaml"));
        assert_eq!(query(md, ".title"), vec![Value::Str("Guide".into())]);
    }

    #[test]
    fn hugo_bare_brace_handles_braces_inside_strings() {
        let src = "{\"title\": \"a { } b\", \"n\": 1}\n\nBody text with {braces}.\n";
        let doc = parse(src).unwrap();
        assert_eq!(doc.to_source(), src);
        let out = src_of(src, ".n = 2");
        assert!(out.contains("\"n\": 2"), "{out}");
        assert!(out.ends_with("\n\nBody text with {braces}.\n"));
    }

    #[test]
    fn bom_crlf_midfile_pep723_and_comment_edit() {
        let src = "\u{FEFF}# preamble\r\n# /// script\r\n# x = 1\r\n# ///\r\nprint(1)\r\n";
        let mut doc = parse(src).unwrap();
        assert_eq!(doc.to_source(), src);
        edikt_core::apply_comment_mutation(&mut doc, &parse_expr(r#".x.# = "pin""#).unwrap())
            .unwrap();
        let out = doc.to_source();
        assert!(out.starts_with("\u{FEFF}# preamble\r\n# /// script\r\n"));
        assert!(out.contains("# # pin\r\n# x = 1\r\n"), "{out:?}");
        assert!(out.ends_with("# ///\r\nprint(1)\r\n"));
    }
}
