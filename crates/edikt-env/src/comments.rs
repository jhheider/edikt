//! `.env` / `.properties` ↔ the uniform comment model. Extraction is line-flat:
//! own-line `#`/`!` comments attach to the next entry (head), trailing ones to
//! the last entry (foot); there are no inline comments in this format, ever
//! (the `#` in `K=a#b` is value bytes). Emission therefore *remaps* an inline
//! comment from another format onto its own line, with a warning.

use crate::parser::Dialect;
use crate::project;
use crate::syntax::{Sk, SyntaxNode};
use edikt_core::{
    CommentKind, Commented, CommentedNode, Comments, EditError, LineComment, Step, Value,
    flatten_commented, leading_banner, line_index, place_doc_comment, place_line_comment,
};
use rowan::NodeOrToken;

// --- in-place comment write-back ---------------------------------------

/// A `.env`/`.properties` comment line: `#` or `!`, after indent.
const STYLE: LineComment = LineComment {
    markers: &["#", "!"],
    delim: "# ",
};

/// Set the `kind` comment on the node at `path` (empty = document-level `.#`).
/// `.env` has head/foot only - inline is refused, a `#` in a value is data.
pub(crate) fn set_target_comment(
    root: &SyntaxNode,
    path: &[Step],
    kind: CommentKind,
    text: &str,
) -> Result<(String, Vec<String>), EditError> {
    if matches!(kind, CommentKind::Inline) {
        return Err(EditError::new(
            "`.env` has no inline comments (a `#` in a value is data); use `.#` for a head comment",
        ));
    }
    let source = edikt_syntax::to_source(root);
    if path.is_empty() {
        return Ok((
            place_doc_comment(
                &source,
                matches!(kind, CommentKind::Head),
                &STYLE,
                Some(text),
                true,
            ),
            Vec::new(),
        ));
    }
    let key = single_key(path)?;
    let (line, indent) = entry_line(root, key, &source)?;
    let out = place_line_comment(
        &source,
        line,
        matches!(kind, CommentKind::Head),
        indent,
        &STYLE,
        Some(text),
    );
    Ok((out, Vec::new()))
}

/// Delete the `kind` comment on the node at `path` (a miss is a no-op).
pub(crate) fn delete_target_comment(
    root: &SyntaxNode,
    path: &[Step],
    kind: CommentKind,
) -> Result<String, EditError> {
    if matches!(kind, CommentKind::Inline) {
        return Ok(edikt_syntax::to_source(root)); // no inline to delete
    }
    let source = edikt_syntax::to_source(root);
    if path.is_empty() {
        return Ok(place_doc_comment(
            &source,
            matches!(kind, CommentKind::Head),
            &STYLE,
            None,
            true,
        ));
    }
    let key = single_key(path)?;
    let Ok((line, indent)) = entry_line(root, key, &source) else {
        return Ok(source); // missing key -> no-op
    };
    Ok(place_line_comment(
        &source,
        line,
        matches!(kind, CommentKind::Head),
        indent,
        &STYLE,
        None,
    ))
}

/// The (line index, indent) of the entry for `key`.
fn entry_line<'s>(
    root: &SyntaxNode,
    key: &str,
    source: &'s str,
) -> Result<(usize, &'s str), EditError> {
    let entry = crate::edit::find_entry(root, key)
        .ok_or_else(|| EditError::new(format!("no key `{key}`")))?;
    let start: usize = entry.text_range().start().into();
    let indent = edikt_core::text::leading_indent(&source[start..]);
    Ok((line_index(source, start), indent))
}

/// Extract the value path down to a single key (`.env` is flat).
pub(crate) fn single_key(path: &[Step]) -> Result<&str, EditError> {
    match path {
        [Step::Field(k)] => Ok(k),
        _ => Err(EditError::new(
            "`.env` is flat: comment paths are a single `.key` or `.#`",
        )),
    }
}

// --- extraction ---------------------------------------------------------

/// Project the whole document to the commented value model.
pub(crate) fn to_commented(root: &SyntaxNode, dialect: Dialect) -> Commented {
    let source = edikt_syntax::to_source(root);
    let has_entries = root.children().any(|n| n.kind() == Sk::Entry);
    // Only separate a leading banner when entries follow it; a comment-only
    // `.env` keeps its existing document-foot convention.
    let doc_head = if has_entries {
        leading_banner(&source, &STYLE)
    } else {
        Vec::new()
    };
    let mut skip_banner = doc_head.len();

    let mut entries: Vec<(String, Commented)> = Vec::new();
    let mut pending: Vec<String> = Vec::new();

    for elem in root.children_with_tokens() {
        match elem {
            NodeOrToken::Node(n) if n.kind() == Sk::Entry => {
                entries.push((
                    project::entry_key(&n),
                    Commented {
                        comments: Comments {
                            head: std::mem::take(&mut pending),
                            inline: None,
                            foot: Vec::new(),
                        },
                        node: CommentedNode::Scalar(Value::Str(project::entry_value(&n, dialect))),
                    },
                ));
            }
            NodeOrToken::Token(t) if t.kind() == Sk::Comment => {
                if skip_banner > 0 {
                    skip_banner -= 1;
                } else {
                    pending.push(STYLE.strip_marker(t.text()));
                }
            }
            _ => {}
        }
    }

    let mut comments = Comments {
        head: doc_head,
        ..Comments::default()
    };
    if !pending.is_empty() {
        match entries.last_mut() {
            Some((_, e)) => e.comments.foot.extend(pending),
            None => comments.foot = pending,
        }
    }
    Commented {
        comments,
        node: CommentedNode::Object(entries),
    }
}

// --- emission -----------------------------------------------------------

/// Emit a commented value as a flat `.env`: every leaf becomes a `key=value`
/// line (nesting flattened to dotted keys), head/foot comments as `# ` lines.
/// An inline comment can't exist here, so it moves to a head line of its own -
/// with a warning, since that is a remap, not a placement.
pub fn emit_commented(c: &Commented) -> Result<(String, Vec<String>), EditError> {
    emit_commented_with(c, Dialect::Punctuated)
}

/// As [`emit_commented`], writing the separator `dialect` spells.
///
/// An envspaced target must emit `key value`; emitting `key=value` would
/// produce a document that no longer parses as the format it was asked for.
pub fn emit_commented_with(
    c: &Commented,
    dialect: Dialect,
) -> Result<(String, Vec<String>), EditError> {
    if !matches!(c.node, CommentedNode::Object(_)) {
        return Err(EditError::new("env output requires a top-level object"));
    }
    let flat = flatten_commented(c);
    let flattened = flat.iter().any(|e| e.key.contains('.'));
    let mut remapped_inline = false;
    let mut out = String::new();
    for e in &flat {
        for l in &e.comments.head {
            STYLE.push_line(&mut out, "", l);
        }
        if let Some(inline) = &e.comments.inline {
            remapped_inline = true;
            STYLE.push_line(&mut out, "", inline);
        }
        // Refuse what would read back as something else, as `set` does.
        crate::edit::check_key(&e.key, dialect)?;
        crate::edit::check_value(&e.value, dialect)?;
        let sep = match dialect {
            Dialect::Punctuated | Dialect::Properties => "=",
            Dialect::Spaced => " ",
        };
        out.push_str(&format!("{}{sep}{}\n", e.key, e.value));
        for l in &e.comments.foot {
            STYLE.push_line(&mut out, "", l);
        }
    }

    let mut warnings = Vec::new();
    if flattened {
        warnings.push("nested/array values were flattened to dotted keys".to_string());
    }
    if remapped_inline {
        warnings.push("inline comments moved to their own line (env has none)".to_string());
    }
    Ok((out, warnings))
}
