//! edikt core.
//!
//! Home of the [`Value`] model, the [`Feature`] capability enum, and the
//! expression language (lexer, [`parse`], evaluator). The evaluator is built and
//! tested here against a plain in-memory [`Value`] so the language is correct
//! independent of any format-preserving CST; the format modules wire the same
//! AST to their CSTs.
//!
//! The format-agnostic seams live here too: the [`Document`] trait every format
//! implements, the mutation driver ([`apply_mutation`] over a format's
//! `Mutable` primitives), comment editing ([`apply_comment_mutation`]), and the
//! data-model helpers conversion shares ([`convert`]). There is no conversion
//! trait; each format crate exports its own `emit` functions.

mod ast;
mod builtins;
mod comment;
mod comment_edit;
pub mod convert;
mod document;
mod error;
mod eval;
mod feature;
mod index;
mod lexer;
#[macro_use]
mod macros;
mod mutate;
mod parser;
mod paths;
mod strings;
pub mod text;
mod value;
pub mod wrap;

pub use ast::{BinOp, Expr, Step, render_path};
pub use comment::{CommentKind, Commented, CommentedNode, Comments, FlatEntry, flatten_commented};
pub use comment_edit::{apply_comment_mutation, line_index, split_comment_target};
// Cross-crate plumbing for the format crates, not advertised as stable API.
#[doc(hidden)]
pub use comment_edit::{
    LineComment, leading_banner, place_doc_comment, place_line_comment, sanitize_comment_line,
};
pub use document::{Document, check_doc_index};
pub use error::EditError;
pub use eval::{
    EvalError, eval, eval_with_comments, eval_with_vars, expand_delete_paths, expand_iter_paths,
};
pub use feature::Feature;
pub use index::{normalize_index, resolve_index};
pub use mutate::apply_mutation;
#[doc(hidden)]
pub use mutate::{Mutable, MutationKind, add_values, assign, diff_grows};
pub use parser::{ParseError, hyphen_hint_for_unknown_function, parse};
pub use paths::{eval_paths, lower_mutation, path_expr_target};
pub use value::Value;
