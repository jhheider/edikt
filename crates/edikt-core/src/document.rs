//! The format-agnostic document seam.

use crate::{CommentKind, Commented, EditError, Expr, Feature, Step, Value};

/// A parsed config document.
///
/// Each format module implements this over its own lossless CST. It is the
/// interface the CLI drives, uniform across every format: serialize
/// losslessly, project to the [`Value`] model for querying/conversion, report
/// the format's [`Feature`] set, and apply mutations and comment edits in
/// place. A format usually implements [`Document::apply`] by handing its
/// [`crate::Mutable`] primitives to [`crate::apply_mutation`].
pub trait Document {
    /// Serialize the document: byte-identical for an unedited one (the
    /// round-trip invariant), and only the edited bytes differ after an edit.
    fn to_source(&self) -> String;

    /// Project to the value model for querying and conversion. Trivia (comments,
    /// layout) is dropped; this is the data-model view, not the source view.
    fn to_value(&self) -> Value;

    /// Project to one value **per top-level document**. Only YAML has a
    /// multi-document stream (`---`-separated); every other format is a single
    /// document, so the default is `[to_value()]`. The CLI evaluates a query
    /// against each in turn and concatenates the results, so `.kind` over a
    /// multi-doc stream yields one result per document.
    fn to_values(&self) -> Vec<Value> {
        vec![self.to_value()]
    }

    /// The format's capabilities.
    fn features(&self) -> &'static [Feature];

    /// Apply a mutation expression (assignment / `del`) in place,
    /// format-preserving. Query expressions should be evaluated against
    /// [`Document::to_value`] instead; use [`Expr::is_mutation`] to choose.
    /// Returns any non-fatal warnings (e.g. a multi-document `select` predicate
    /// that could not be evaluated against some document, so that document was
    /// skipped) for the CLI to surface; an empty vec on a clean edit.
    fn apply(&mut self, expr: &Expr) -> Result<Vec<String>, EditError>;

    /// Whether the source contains any comments; used to warn on conversion,
    /// which drops them.
    fn has_comments(&self) -> bool;

    /// Project to the comment-annotated value model ([`Commented`]) so
    /// conversion can carry comments across formats. Shape and order must match
    /// [`Document::to_value`] exactly (same keys, same merge/resolution rules) -
    /// the CLI pairs the two projections by position. `None` means the format
    /// doesn't extract comments; conversion then falls back to the plain value
    /// path and warns that comments were dropped.
    fn to_commented(&self) -> Option<Commented> {
        None
    }

    /// One comment-annotated projection **per top-level document** (the comment
    /// analogue of [`Document::to_values`]). Only YAML has multiple; the default
    /// is the single [`Document::to_commented`], so a comment query maps over
    /// every document of a multi-document stream.
    fn to_commented_all(&self) -> Vec<Commented> {
        self.to_commented().into_iter().collect()
    }

    /// The **original source text** of each node selected by `path`, in document
    /// order (aligned 1:1 with [`crate::eval`]'s results for the same path). This
    /// is the format-preserving "get": a structural query returns the exact bytes
    /// - comments, indentation, quoting - rather than a re-serialized value.
    ///
    /// The default returns empty, meaning "this format doesn't source-slice";
    /// the caller then falls back to emitting the value in the target format,
    /// as it does for any result count that doesn't match the evaluator's.
    /// Formats whose structural values have their own text override it: JSONC
    /// and YAML (a node's span), and TOML (a table's body plus its sub-table
    /// sections, each header re-rooted to the selected table).
    fn source_slice(&self, path: &[Step]) -> Vec<String> {
        let _ = path;
        Vec::new()
    }

    /// The name of the format a query should default its output to, when this
    /// document's own format isn't itself emittable. A lens (frontmatter) is not
    /// an output format, so a query over it renders in the underlying block's
    /// format (`"yaml"`/`"toml"`/`"json"`) instead. `None` (the default) means
    /// "my own format is the natural output": the ordinary case.
    fn inner_format(&self) -> Option<&'static str> {
        None
    }

    /// Set the `kind` comment on the node at `path` to `text` (raw, unwrapped),
    /// format-preserving: only that comment's bytes change, or one comment line
    /// is inserted. Multi-line head/foot text is wrapped to the document's
    /// envelope by the implementation. Returns any warnings (a layout that had
    /// to expand to hold the comment, or a kind remapped to one the format
    /// supports). The default rejects; comment editing is added per format.
    fn set_comment(
        &mut self,
        path: &[Step],
        kind: CommentKind,
        text: &str,
    ) -> Result<Vec<String>, EditError> {
        let _ = (path, kind, text);
        Err(EditError::new(
            "editing comments (`#`) isn't supported for this format yet",
        ))
    }

    /// Delete the `kind` comment on the node at `path` (a miss is a no-op).
    /// The default rejects; added per format alongside [`Document::set_comment`].
    fn delete_comment(&mut self, path: &[Step], kind: CommentKind) -> Result<(), EditError> {
        let _ = (path, kind);
        Err(EditError::new(
            "deleting comments (`#`) isn't supported for this format yet",
        ))
    }

    /// Set the `kind` comment at `path`, scoped to a **single document** of a
    /// multi-document stream (used by bulk `comments |= f`, where each new
    /// comment derives from that comment's own text and so must not leak across
    /// documents). Single-document formats have one document, so the default
    /// ignores `doc` and sets it the ordinary way.
    fn set_comment_in_doc(
        &mut self,
        doc: usize,
        path: &[Step],
        kind: CommentKind,
        text: &str,
    ) -> Result<Vec<String>, EditError> {
        let _ = doc;
        self.set_comment(path, kind, text)
    }

    /// Delete the `kind` comment at `path`, scoped to a **single document** of
    /// a multi-document stream. Single-document formats ignore `doc` and call
    /// [`Document::delete_comment`].
    fn delete_comment_in_doc(
        &mut self,
        doc: usize,
        path: &[Step],
        kind: CommentKind,
    ) -> Result<(), EditError> {
        let _ = doc;
        self.delete_comment(path, kind)
    }
}

/// Check a `^dN` selector against a stream of `count` documents. `^dN` names one
/// document by position, so it is strict: an index past the end is an error,
/// not a no-op.
pub fn check_doc_index(idx: usize, count: usize) -> Result<(), EditError> {
    if idx < count {
        return Ok(());
    }
    Err(EditError::new(format!(
        "document `^d{idx}` is out of range ({count} document{})",
        if count == 1 { "" } else { "s" }
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal document that overrides only the required methods, so the
    /// trait defaults (no comment extraction, no source slices, comment editing
    /// rejected) are exercised.
    struct Bare;
    impl Document for Bare {
        fn to_source(&self) -> String {
            String::new()
        }
        fn to_value(&self) -> Value {
            Value::Null
        }
        fn features(&self) -> &'static [Feature] {
            &[]
        }
        fn apply(&mut self, _expr: &Expr) -> Result<Vec<String>, EditError> {
            Ok(Vec::new())
        }
        fn has_comments(&self) -> bool {
            false
        }
    }

    #[test]
    fn trait_defaults() {
        let mut d = Bare;
        assert!(d.to_commented().is_none());
        assert!(d.source_slice(&[]).is_empty());
        assert!(d.set_comment(&[], CommentKind::Head, "x").is_err());
        assert!(d.delete_comment(&[], CommentKind::Head).is_err());
    }
}
