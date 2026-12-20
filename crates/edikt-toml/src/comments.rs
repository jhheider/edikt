//! TOML ↔ the uniform comment model, over `toml_edit`'s decor strings.
//!
//! Extraction reads comments out of decor: a key's (or table's) prefix holds
//! its head lines, a value's (or table header's) suffix holds its inline
//! comment, and the document trailing holds the foot. Inside arrays,
//! `toml_edit` stores a comment written after `elem,` in the *next* element's
//! prefix: the segment before that prefix's first newline is really the
//! previous element's inline comment, and extraction reassigns it.
//!
//! Emission builds the same `DocumentMut` the plain emitter would (identical
//! output when nothing is commented) and then sets decor where comments exist.
//! TOML holds every comment kind except one grammatical hole: comments cannot
//! exist *inside* an inline table (they are single-line by grammar), so
//! comments on values nested in arrays-of-objects hoist above their entry,
//! with a warning.

use crate::{edit, project};
use edikt_core::wrap::{wrap_comment, wrap_width};
use edikt_core::{
    CommentKind, Commented, CommentedNode, Comments, EditError, LineComment, Step, Value,
    leading_banner, line_index, place_doc_comment, place_line_comment,
    sanitize_comment_line as sanitize,
};
use toml_edit::{Array, DocumentMut, Item, Table, TableLike, Value as TomlValue};

/// A `#` comment line.
const STYLE: LineComment = LineComment {
    markers: &["#"],
    delim: "# ",
};

// --- in-place comment write-back ---------------------------------------

/// Set the `kind` comment on the node at `path` (empty = document-level `.#`)
/// to `text`, format-preserving. Head and foot comments wrap to the document's
/// width; inline never wraps.
pub(crate) fn set_node_comment(
    doc: &mut DocumentMut,
    path: &[Step],
    kind: CommentKind,
    text: &str,
) -> Result<Vec<String>, EditError> {
    let source = doc.to_string();
    if path.is_empty() {
        if matches!(kind, CommentKind::Inline) {
            return Err(EditError::new(
                "a document has no inline comment; use `.#` or `.#.foot`",
            ));
        }
        let updated = place_doc_comment(
            &source,
            matches!(kind, CommentKind::Head),
            &STYLE,
            Some(text),
            true,
        );
        *doc = updated
            .parse::<DocumentMut>()
            .map_err(|e| EditError::new(format!("internal: re-parsing comment edit: {e}")))?;
        return Ok(Vec::new());
    }
    if matches!(kind, CommentKind::Foot) {
        let updated = edit_node_foot(doc, path, Some(text))?;
        *doc = updated
            .parse::<DocumentMut>()
            .map_err(|e| EditError::new(format!("internal: re-parsing comment edit: {e}")))?;
        return Ok(Vec::new());
    }
    let width = wrap_width(&source);
    write_comment(doc, path, kind, Some((text, width)))
}

/// Delete the `kind` comment on the node at `path` (a miss is a no-op).
pub(crate) fn delete_node_comment(
    doc: &mut DocumentMut,
    path: &[Step],
    kind: CommentKind,
) -> Result<(), EditError> {
    if path.is_empty() {
        if matches!(kind, CommentKind::Inline) {
            return Ok(());
        }
        let updated = place_doc_comment(
            &doc.to_string(),
            matches!(kind, CommentKind::Head),
            &STYLE,
            None,
            true,
        );
        *doc = updated
            .parse::<DocumentMut>()
            .map_err(|e| EditError::new(format!("internal: re-parsing comment edit: {e}")))?;
        return Ok(());
    }
    if matches!(kind, CommentKind::Foot) {
        let Ok(updated) = edit_node_foot(doc, path, None) else {
            return Ok(());
        };
        *doc = updated
            .parse::<DocumentMut>()
            .map_err(|e| EditError::new(format!("internal: re-parsing comment edit: {e}")))?;
        return Ok(());
    }
    write_comment(doc, path, kind, None).map(|_| ())
}

/// Edit a node-level `foot` comment by temporarily tagging the node's decor
/// suffix with a sentinel to locate its exact line in the serialized document,
/// then splicing with `place_line_comment`.
fn edit_node_foot(
    doc: &mut DocumentMut,
    path: &[Step],
    text: Option<&str>,
) -> Result<String, EditError> {
    const SENTINEL: &str = " # __EDIKT_FOOT_SENTINEL_7F3A__";
    let mut probe = doc.clone();
    let target_decor = node_suffix_decor(&mut probe, path)?;
    target_decor.set_suffix(SENTINEL);
    let probed = probe.to_string();
    let pos = probed
        .find(SENTINEL)
        .ok_or_else(|| EditError::new("cannot place a foot comment on this TOML node"))?;
    let line = line_index(&probed, pos);
    let source = doc.to_string();
    Ok(place_line_comment(&source, line, false, "", &STYLE, text))
}

fn node_suffix_decor<'a>(
    doc: &'a mut DocumentMut,
    path: &[Step],
) -> Result<&'a mut toml_edit::Decor, EditError> {
    if let [parent @ .., Step::Field(key), Step::Index(n)] = path {
        let current = walk(doc.as_table_mut(), parent)?;
        let t = element(current, key, *n)?;
        return Ok(t.decor_mut());
    }
    let Some((Step::Field(key), parent)) = path.split_last() else {
        return Err(EditError::new("TOML comment paths are object keys"));
    };
    let current = walk(doc.as_table_mut(), parent)?;
    let item = current
        .get_mut(key)
        .ok_or_else(|| EditError::new(format!("no key `{key}`")))?;
    match item {
        Item::Value(v) => Ok(v.decor_mut()),
        Item::Table(t) if !t.is_implicit() && !t.is_dotted() => Ok(t.decor_mut()),
        Item::ArrayOfTables(_) => Err(EditError::new(format!(
            "`{key}` is an array of tables; comment one of its elements (`.{key}[0].#.foot`)"
        ))),
        _ => Err(EditError::new(format!(
            "`{}` has no header line to place a foot comment below",
            show(path)
        ))),
    }
}

/// Shared navigation + decor write. `set` is `Some((text, width))` to set/wrap,
/// or `None` to clear.
fn write_comment(
    doc: &mut DocumentMut,
    path: &[Step],
    kind: CommentKind,
    set: Option<(&str, usize)>,
) -> Result<Vec<String>, EditError> {
    // TOML keys sit at column 0 (even inside a table); indent = 0.
    let block = |existing: &str| match set {
        Some((text, width)) => rebuild_head(existing, &wrap_comment(text, width, 0, 2)),
        None => rebuild_head(existing, &[]),
    };
    let inline = || match set {
        Some((text, _)) => format!(" # {}", sanitize(text)),
        None => String::new(),
    };
    // An array-of-tables element (`.items[1].#`): its `[[items]]` header's
    // decor, as for a `[table]`.
    if let [parent @ .., Step::Field(key), Step::Index(n)] = path {
        let current = walk(doc.as_table_mut(), parent)?;
        let t = element(current, key, *n)?;
        match kind {
            CommentKind::Head => {
                let existing = decor_prefix(t.decor());
                t.decor_mut().set_prefix(block(&existing));
            }
            _ => t.decor_mut().set_suffix(inline()),
        }
        return Ok(Vec::new());
    }
    let Some((Step::Field(key), parent)) = path.split_last() else {
        return Err(EditError::new("TOML comment paths are object keys"));
    };
    let current = walk(doc.as_table_mut(), parent)?;
    let item = current
        .get(key)
        .ok_or_else(|| EditError::new(format!("no key `{key}`")))?;
    if item.is_array_of_tables() {
        // Its key is written inside each `[[key]]` header, where a comment
        // can't go: the comments belong to the elements.
        return Err(EditError::new(format!(
            "`{key}` is an array of tables, with no header of its own; comment \
             one of its elements (`.{key}[0].#`)"
        )));
    }
    // An inline table is a value: its comments sit on its key and after it.
    if item.is_table() {
        let t = current.get_mut(key).unwrap().as_table_mut().unwrap();
        return table_comment(t, path, kind, &block, &inline).map(|()| Vec::new());
    }
    match kind {
        CommentKind::Head => set_key_head(current, key, &block),
        _ => set_value_inline(current, key, inline()),
    }
    Ok(Vec::new())
}

/// A key's head comment: the lines above its `key = value` line (its leaf
/// decor prefix, written before the first key of a dotted path).
fn set_key_head(parent: &mut dyn TableLike, key: &str, block: &dyn Fn(&str) -> String) {
    let existing = parent
        .key(key)
        .and_then(|k| k.leaf_decor().prefix())
        .and_then(|r| r.as_str())
        .unwrap_or("")
        .to_string();
    if let Some(mut k) = parent.key_mut(key) {
        k.leaf_decor_mut().set_prefix(block(&existing));
    }
}

/// A value's inline comment: its decor suffix, after the value on its line.
fn set_value_inline(parent: &mut dyn TableLike, key: &str, suffix: String) {
    if let Some(v) = parent.get_mut(key).and_then(Item::as_value_mut) {
        v.decor_mut().set_suffix(suffix);
    }
}

/// A comment on the table `t` at `path`. A `[table]` keeps it on its header
/// line. `toml_edit` prints no decor for a table without a header, so the
/// other kinds must not write there (the comment would vanish, exit 0):
/// a dotted table (`a.b = 1` / `a.c = 2`) is its keys' lines, so its head
/// goes above the first of them and its inline comment on its only line (a
/// table over several lines is refused); an implicit table (named only by
/// headers under it, `[a.b]` with no `[a]`) has no line at all, so it is
/// refused, naming a table that has one.
fn table_comment(
    t: &mut Table,
    path: &[Step],
    kind: CommentKind,
    block: &dyn Fn(&str) -> String,
    inline: &dyn Fn() -> String,
) -> Result<(), EditError> {
    let shown = show(path);
    if t.is_dotted() {
        let mut leaves = Vec::new();
        dotted_leaves(t, &mut Vec::new(), &mut leaves);
        let target = match (kind, leaves.as_slice()) {
            (CommentKind::Head, [first, ..]) | (_, [first]) => first,
            (CommentKind::Head, []) | (_, []) => {
                return Err(EditError::new(format!(
                    "`{shown}` is a dotted table with no `key = value` line of its own to comment"
                )));
            }
            (_, [first, ..]) => {
                return Err(EditError::new(format!(
                    "`{shown}` is a dotted table written over {} lines, so an inline comment \
                     has no one line to go on; comment one of them (`{shown}.{}.#.inline`)",
                    leaves.len(),
                    first.join(".")
                )));
            }
        };
        let (last, parents) = target.split_last().expect("a leaf has a key");
        let mut owner: &mut Table = t;
        for k in parents {
            owner = owner
                .get_mut(k)
                .and_then(Item::as_table_mut)
                .expect("the leaf path was just read from this table");
        }
        match kind {
            CommentKind::Head => set_key_head(owner, last, block),
            _ => set_value_inline(owner, last, inline()),
        }
        return Ok(());
    }
    if t.is_implicit() && t.get_values().is_empty() {
        let child = t
            .iter()
            .find(|(_, i)| i.is_table() || i.is_array_of_tables())
            .map(|(k, _)| format!(" (`{shown}.{k}.#`)"))
            .unwrap_or_default();
        return Err(EditError::new(format!(
            "`{shown}` has no line of its own (only the headers under it name it); \
             comment one of those instead{child}"
        )));
    }
    match kind {
        CommentKind::Head => {
            let existing = decor_prefix(t.decor());
            t.decor_mut().set_prefix(block(&existing));
        }
        _ => t.decor_mut().set_suffix(inline()),
    }
    Ok(())
}

/// The `key = value` lines of the dotted table `t`, as key paths relative to
/// it, in the order `toml_edit` writes them. Also the leaf order a dotted-key
/// replacement decorates in (#120).
pub(crate) fn dotted_leaves(t: &Table, prefix: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    for (k, item) in t.iter() {
        prefix.push(k.to_string());
        match item {
            Item::Value(_) => out.push(prefix.clone()),
            Item::Table(sub) if sub.is_dotted() => dotted_leaves(sub, prefix, out),
            _ => {}
        }
        prefix.pop();
    }
}

/// `path` as the user would write it (`.a.b[1]`).
fn show(path: &[Step]) -> String {
    path.iter()
        .map(|s| match s {
            Step::Field(k) => format!(".{k}"),
            Step::Index(n) => format!("[{n}]"),
            _ => String::new(),
        })
        .collect()
}

/// The table `steps` lead to from `root`: object keys, each optionally
/// followed by an index into an array of tables (`.items[1].id`). An inline
/// table is not walked into: TOML allows no comment inside one.
fn walk<'a>(
    mut current: &'a mut dyn TableLike,
    steps: &[Step],
) -> Result<&'a mut dyn TableLike, EditError> {
    let mut i = 0;
    while i < steps.len() {
        let Step::Field(k) = &steps[i] else {
            return Err(EditError::new("TOML comment paths are object keys"));
        };
        if let Some(Step::Index(n)) = steps.get(i + 1) {
            current = element(current, k, *n)?;
            i += 2;
        } else {
            if matches!(current.get(k), Some(Item::Value(TomlValue::InlineTable(_)))) {
                return Err(EditError::new(format!(
                    "`{}` is an inline table, which holds no comments (TOML keeps it \
                     on one line); comment `{0}` itself",
                    show(&steps[..=i])
                )));
            }
            current = current
                .get_mut(k)
                .and_then(|i| i.as_table_like_mut())
                .ok_or_else(|| EditError::new(format!("no table `{k}`")))?;
            i += 1;
        }
    }
    Ok(current)
}

/// Element `n` (negative counts from the end) of the array of tables at
/// `parent[key]`.
fn element<'a>(
    parent: &'a mut dyn TableLike,
    key: &str,
    n: i64,
) -> Result<&'a mut Table, EditError> {
    let aot = parent
        .get_mut(key)
        .ok_or_else(|| EditError::new(format!("no key `{key}`")))?
        .as_array_of_tables_mut()
        .ok_or_else(|| {
            EditError::new(format!(
                "`{key}` is not an array of tables; TOML comment paths index only `[[{key}]]` elements"
            ))
        })?;
    let len = aot.len();
    edikt_core::resolve_index(n, len)
        .and_then(|at| aot.get_mut(at))
        .ok_or_else(|| EditError::new(format!("`{key}[{n}]` is out of range (length {len})")))
}

fn decor_prefix(decor: &toml_edit::Decor) -> String {
    decor
        .prefix()
        .and_then(|r| r.as_str())
        .unwrap_or("")
        .to_string()
}

/// Rebuild a decor prefix with `wrapped` as its comment block: keep the leading
/// blank lines and the trailing indent (before the key/header), drop the old
/// comment lines. Empty `wrapped` clears the comment while preserving spacing.
fn rebuild_head(existing: &str, wrapped: &[String]) -> String {
    let end_indent: String = existing
        .rsplit('\n')
        .next()
        .filter(|s| s.chars().all(|c| c == ' ' || c == '\t'))
        .unwrap_or("")
        .to_string();
    let mut out = String::new();
    // Preserve leading blank lines up to the first comment / content line.
    for line in existing.split_inclusive('\n') {
        if line.ends_with('\n') && line.trim().is_empty() {
            out.push_str(line);
        } else {
            break;
        }
    }
    for w in wrapped {
        out.push_str(&format!("{end_indent}# {w}\n"));
    }
    out.push_str(&end_indent);
    out
}

// --- extraction ---------------------------------------------------------

/// Project the whole document to the commented value model.
pub(crate) fn to_commented(doc: &DocumentMut) -> Commented {
    let banner = leading_banner(&doc.to_string(), &STYLE);
    let mut root = Commented {
        comments: Comments {
            head: banner.clone(),
            ..Comments::default()
        },
        node: table_node(doc.as_table()),
    };
    if !banner.is_empty()
        && let CommentedNode::Object(entries) = &mut root.node
        && let Some((_, first)) = entries.first_mut()
        && first.comments.head.starts_with(&banner)
    {
        first.comments.head.drain(0..banner.len());
    }
    let trailing = own_line_comments(raw(doc.trailing().as_str()));
    if !trailing.is_empty() {
        root.attach_trailing_foot(trailing);
    }
    root
}

fn table_node(t: &dyn TableLike) -> CommentedNode {
    let mut entries = Vec::new();
    for (k, item) in t.iter() {
        let mut c = item_commented(item);
        if let Some((key, _)) = t.get_key_value(k) {
            let mut head =
                own_line_comments(raw(key.leaf_decor().prefix().and_then(|r| r.as_str())));
            head.append(&mut c.comments.head);
            c.comments.head = head;
        }
        entries.push((k.to_string(), c));
    }
    CommentedNode::Object(entries)
}

fn item_commented(item: &Item) -> Commented {
    match item {
        Item::None => Commented::scalar(Value::Null),
        Item::Value(v) => {
            let mut c = toml_value_commented(v);
            if let Some(text) = same_line_comment(raw(v.decor().suffix().and_then(|r| r.as_str())))
            {
                c.comments.inline = Some(text);
            }
            c
        }
        Item::Table(t) => decorated_table(t),
        Item::ArrayOfTables(aot) => Commented {
            comments: Comments::default(),
            node: CommentedNode::Array(aot.iter().map(decorated_table).collect()),
        },
    }
}

/// A `[table]` (or one `[[table]]` occurrence) with its header decor attached.
fn decorated_table(t: &Table) -> Commented {
    Commented {
        comments: Comments {
            head: own_line_comments(raw(t.decor().prefix().and_then(|r| r.as_str()))),
            inline: same_line_comment(raw(t.decor().suffix().and_then(|r| r.as_str()))),
            foot: Vec::new(),
        },
        node: table_node(t),
    }
}

fn toml_value_commented(v: &TomlValue) -> Commented {
    match v {
        TomlValue::Array(a) => {
            let mut items: Vec<Commented> = Vec::new();
            for e in a.iter() {
                let (same_line, lines) =
                    split_prefix(raw(e.decor().prefix().and_then(|r| r.as_str())));
                if let Some(text) = same_line
                    && let Some(prev) = items.last_mut()
                {
                    prev.comments.inline = Some(text);
                }
                let mut c = toml_value_commented(e);
                let mut head = lines;
                head.append(&mut c.comments.head);
                c.comments.head = head;
                items.push(c);
            }
            // Text between the last element and `]`.
            let (same_line, lines) = split_prefix(raw(a.trailing().as_str()));
            let mut comments = Comments::default();
            match items.last_mut() {
                Some(last) => {
                    if let Some(text) = same_line {
                        last.comments.inline = Some(text);
                    }
                    last.comments.foot.extend(lines);
                }
                None => comments.foot = lines,
            }
            Commented {
                comments,
                node: CommentedNode::Array(items),
            }
        }
        // Comments cannot occur inside an inline table (single-line grammar).
        TomlValue::InlineTable(t) => Commented {
            comments: Comments::default(),
            node: CommentedNode::Object(
                t.iter()
                    .map(|(k, v)| (k.to_string(), toml_value_commented(v)))
                    .collect(),
            ),
        },
        scalar => Commented::scalar(project::toml_value_to_value(scalar)),
    }
}

fn raw(s: Option<&str>) -> &str {
    s.unwrap_or("")
}

/// Every `# ...` line in a decor string, delimiter-stripped and trimmed.
fn own_line_comments(text: &str) -> Vec<String> {
    text.lines().filter_map(|l| STYLE.comment_text(l)).collect()
}

/// A `# ...` comment with no newline before it (i.e. trailing on the same line).
fn same_line_comment(text: &str) -> Option<String> {
    let first = text.split('\n').next().unwrap_or("");
    STYLE.comment_text(first)
}

/// Split a decor prefix into (comment on the previous element's line, own-line
/// comment lines that follow).
fn split_prefix(text: &str) -> (Option<String>, Vec<String>) {
    match text.split_once('\n') {
        Some((first, rest)) => (same_line_comment(first), own_line_comments(rest)),
        None => (same_line_comment(text), Vec::new()),
    }
}

// --- emission -----------------------------------------------------------

/// Emit a commented value as TOML: top-level (and nested) objects become
/// `[table]`s, exactly as the plain emitter shapes them, with comments set via
/// decor. Returns the text and any warnings.
pub fn emit_commented(c: &Commented) -> Result<(String, Vec<String>), EditError> {
    let CommentedNode::Object(entries) = &c.node else {
        return Err(EditError::new(
            "TOML output requires a table (top-level object)",
        ));
    };
    let mut displaced = false;
    let mut doc = DocumentMut::new();
    let mut pending = c.comments.head.clone();
    build_table_body(doc.as_table_mut(), entries, &mut pending, &mut displaced)?;

    // Whatever is still pending (the last entry's foot), plus the root's own
    // trailers, ends the document.
    let mut trail = pending;
    trail.extend(c.comments.inline.clone());
    trail.extend(c.comments.foot.iter().cloned());
    if !trail.is_empty() {
        doc.set_trailing(STYLE.block(&trail, ""));
    }

    let mut warnings = Vec::new();
    if displaced {
        warnings.push(
            "comments inside inline values were moved above their entry (TOML allows none there)"
                .to_string(),
        );
    }
    Ok((doc.to_string(), warnings))
}

/// Fill `table` from commented entries. Values are attached first and tables
/// after, matching TOML's render order (root key-values precede `[table]`
/// headers), so pending foot comments land on the item that actually renders
/// next. `pending` carries foot lines forward across entries.
fn build_table_body(
    table: &mut Table,
    entries: &[(String, Commented)],
    pending: &mut Vec<String>,
    displaced: &mut bool,
) -> Result<(), EditError> {
    // Pass 1: plain values (rendered before any table header).
    for (k, v) in entries {
        if matches!(v.node, CommentedNode::Object(_)) {
            continue;
        }
        let (tv, mut hoisted) = build_value(v, displaced)?;
        table.insert(k, Item::Value(tv));
        let mut head = std::mem::take(pending);
        head.append(&mut hoisted);
        head.extend(v.comments.head.iter().cloned());
        if !head.is_empty()
            && let Some(mut key) = table.key_mut(k)
        {
            key.leaf_decor_mut().set_prefix(STYLE.block(&head, ""));
        }
        if let Some(inline) = &v.comments.inline
            && let Some(val) = table.get_mut(k).and_then(|i| i.as_value_mut())
        {
            val.decor_mut()
                .set_suffix(format!(" # {}", sanitize(inline)));
        }
        pending.extend(v.comments.foot.iter().cloned());
    }
    // Pass 2: nested objects, as [tables].
    for (k, v) in entries {
        let CommentedNode::Object(inner) = &v.node else {
            continue;
        };
        let mut sub = Table::new();
        build_table_body(&mut sub, inner, pending, displaced)?;
        table.insert(k, Item::Table(sub));
        let sub = table.get_mut(k).and_then(|i| i.as_table_mut()).unwrap();
        let mut head = std::mem::take(pending);
        head.extend(v.comments.head.iter().cloned());
        if !head.is_empty() {
            // Keep the default leading newline a fresh table renders with.
            let default = sub
                .decor()
                .prefix()
                .and_then(|r| r.as_str())
                .unwrap_or("")
                .to_string();
            sub.decor_mut()
                .set_prefix(format!("{default}{}", STYLE.block(&head, "")));
        }
        if let Some(inline) = &v.comments.inline {
            sub.decor_mut()
                .set_suffix(format!(" # {}", sanitize(inline)));
        }
        *pending = v.comments.foot.clone();
    }
    Ok(())
}

/// A commented value (scalar, array, or object-in-value position) to a
/// `TomlValue`. Objects here become inline tables (mirroring the plain
/// emitter); comments inside them cannot be placed and hoist upward.
fn build_value(c: &Commented, displaced: &mut bool) -> Result<(TomlValue, Vec<String>), EditError> {
    match &c.node {
        CommentedNode::Scalar(v) => Ok((edit::value_to_toml(v)?, Vec::new())),
        CommentedNode::Object(entries) => {
            // The node's own comments stay with the caller; only the interior
            // ones (inside the inline table) have no legal home and hoist.
            let mut hoisted = Vec::new();
            for (_, v) in entries {
                collect_comments(v, &mut hoisted);
            }
            if !hoisted.is_empty() {
                *displaced = true;
            }
            Ok((edit::value_to_toml(&c.to_value())?, hoisted))
        }
        CommentedNode::Array(items) => {
            let mut built = Vec::new();
            let mut any_comments = false;
            for item in items {
                let (tv, mut hoisted) = build_value(item, displaced)?;
                let mut head = std::mem::take(&mut hoisted);
                head.extend(item.comments.head.iter().cloned());
                any_comments |= !head.is_empty()
                    || item.comments.inline.is_some()
                    || !item.comments.foot.is_empty();
                built.push((tv, head, item.comments.clone()));
            }
            let mut arr = Array::new();
            for (tv, _, _) in &built {
                arr.push(tv.clone());
            }
            if any_comments {
                // Multi-line form: each element on its own line so head lines
                // fit above it and an inline comment fits after the comma
                // (which lives in the *next* element's prefix, or in the
                // array's trailing for the last element).
                let mut carry = String::new(); // inline+foot of the previous element
                for (i, (_, head, comments)) in built.iter().enumerate() {
                    let mut prefix = std::mem::take(&mut carry);
                    for l in head {
                        prefix.push_str("\n  # ");
                        prefix.push_str(&sanitize(l));
                    }
                    prefix.push_str("\n  ");
                    if let Some(v) = arr.get_mut(i) {
                        v.decor_mut().set_prefix(prefix);
                        v.decor_mut().set_suffix("");
                    }
                    if let Some(inline) = &comments.inline {
                        carry.push_str(&format!(" # {}", sanitize(inline)));
                    }
                    for l in &comments.foot {
                        carry.push_str("\n  # ");
                        carry.push_str(&sanitize(l));
                    }
                }
                arr.set_trailing(format!("{carry}\n"));
                arr.set_trailing_comma(true);
            }
            Ok((TomlValue::Array(arr), Vec::new()))
        }
    }
}

/// Gather every comment in a subtree, in document order (for hoisting out of
/// positions TOML's grammar cannot comment).
fn collect_comments(c: &Commented, out: &mut Vec<String>) {
    out.extend(c.comments.head.iter().cloned());
    out.extend(c.comments.inline.clone());
    match &c.node {
        CommentedNode::Scalar(_) => {}
        CommentedNode::Array(items) => items.iter().for_each(|i| collect_comments(i, out)),
        CommentedNode::Object(entries) => {
            entries.iter().for_each(|(_, v)| collect_comments(v, out));
        }
    }
    out.extend(c.comments.foot.iter().cloned());
}
