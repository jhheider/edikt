use super::*;
use edikt_core::parse as parse_expr;
use edikt_core::{Document, eval};

const SAMPLE: &str = "# services\nweb:\n  image: nginx:1.25   # pinned\n  ports:\n    - 80\n    - 443\n  replicas: 3\ndebug: false\n";

fn q(src: &str, expr: &str) -> Vec<Value> {
    eval(&parse_expr(expr).unwrap(), &parse(src).unwrap().to_value()).unwrap()
}

/// Apply a mutation program to `src` and return the resulting source.
fn edit(src: &str, expr: &str) -> String {
    let mut doc = parse(src).unwrap();
    doc.apply(&parse_expr(expr).unwrap()).unwrap();
    doc.to_source()
}

fn cedit(src: &str, expr: &str) -> String {
    let mut doc = parse(src).unwrap();
    edikt_core::apply_comment_mutation(&mut doc, &parse_expr(expr).unwrap()).unwrap();
    doc.to_source()
}

#[test]
fn block_scalar_at_eof_without_a_newline_parses() {
    // libyaml-safer panicked on these ("unexpected end of input").
    let s = |v: &str| vec![Value::Str(v.into())];
    // With no line break after it, the value ends at its last character.
    assert_eq!(q("a: |\n  t", ".a"), s("t"));
    assert_eq!(q("a: |+\n  t", ".a"), s("t"));
    assert_eq!(q("a: |-\n  t", ".a"), s("t"));
    assert_eq!(q("a: >\n  t\n  u", ".a"), s("t u"));
    assert_eq!(q("- |\n  x\n  y", ".[0]"), s("x\ny"));
    // Blank lines kept by `+` stay; only the padding's break goes.
    assert_eq!(q("a: |+\n  t\n", ".a"), s("t\n"));
    // The same text with its final newline reads as before.
    assert_eq!(q("a: |\n  t\n", ".a"), s("t\n"));
    // Round trip and edits keep the missing final newline missing.
    let src = "a: |\n  t";
    assert_eq!(parse(src).unwrap().to_source(), src);
    // A line after the scalar would add a final break to its value; strip
    // chomping keeps it "t" (#111). `+` goes the same way; `-` needs nothing.
    assert_eq!(edit(src, ".b = 1"), "a: |-\n  t\nb: 1");
    assert_eq!(edit("a: |+2 # c\n  t", ".b = 1"), "a: |2- # c\n  t\nb: 1");
    assert_eq!(edit("a: >-\n  t", ".b = 1"), "a: >-\n  t\nb: 1");
    assert_eq!(edit("- |\n  t", ". += [1]"), "- |-\n  t\n- 1");
    assert_eq!(q(&edit("- |\n  t", ". += [1]"), ".[0]"), s("t"));
    assert_eq!(edit("x: 1\na: |\n  t", ".x = 2"), "x: 2\na: |\n  t");
}

/// Query mapped over every document, concatenated (as the CLI does).
fn qall(src: &str, expr: &str) -> Vec<Value> {
    let e = parse_expr(expr).unwrap();
    parse(src)
        .unwrap()
        .to_values()
        .iter()
        .flat_map(|v| eval(&e, v).unwrap())
        .collect()
}

const STREAM: &str =
    "---\nkind: Deployment\nspec:\n  replicas: 2\n---\nkind: Service\nspec:\n  port: 80\n";

#[test]
fn has_comments_ignores_a_hash_inside_scalars() {
    // A `#` inside a scalar is data (`--strict` used to refuse converting
    // these comment-free files).
    for src in [
        "tag: \"v #1\"\n",
        "tag: 'v #1'\n",
        "\"k #1\": v\n",
        "xs: [\"a #b\", 'c #d']\n",
        "t: |\n  line\n  # not a comment\n",
        "t: &a >-\n  folded # text\n",
        "url: http://x/#frag\n",
        "---\na: \"#1\"\n---\nb: '#2'\n",
    ] {
        assert!(!parse(src).unwrap().has_comments(), "{src:?}");
    }
    // Every place a comment can live is still seen.
    for src in [
        "# banner\na: 1\n",
        "a: 1 # inline\n",
        "a:\n  # head\n  b: 1\n",
        "xs: [1, # one\n  2]\n",
        "t: | # header note\n  text\n",
        "t: |\n  text\n# after\nb: 1\n",
        "a: 1\n# foot\n",
        "a: \"x\" # after a quoted #\n",
    ] {
        assert!(parse(src).unwrap().has_comments(), "{src:?}");
    }
}

#[test]
fn multidoc_round_trip_is_identity() {
    // A no-op edit (delete a missing key) leaves every document byte-identical.
    assert_eq!(edit(STREAM, "del(.nope)"), STREAM);
    // And a stream with comments/framing survives too.
    let s = "# head\n---\nkind: A   # x\nn: 1\n---\nkind: B\n...\n";
    assert_eq!(edit(s, "del(.nope)"), s);
}

#[test]
fn multidoc_query_yields_one_result_per_document() {
    assert_eq!(
        qall(STREAM, ".kind"),
        vec![
            Value::Str("Deployment".into()),
            Value::Str("Service".into())
        ]
    );
}

#[test]
fn multidoc_edit_maps_over_all_documents() {
    // `.spec` exists in both, so the key is set/created in both (the brief's
    // "label them all" semantics).
    let out = edit(STREAM, ".spec.replicas = 5");
    assert_eq!(
        out,
        "---\nkind: Deployment\nspec:\n  replicas: 5\n---\nkind: Service\nspec:\n  port: 80\n  replicas: 5\n"
    );
}

#[test]
fn multidoc_edit_creates_the_parent_where_it_is_missing() {
    // The contract: `=` auto-creates in each document (jhheider/edikt#85).
    // Doc A is edited; doc B has no `.meta`, so it gains one.
    let s = "---\nkind: A\nmeta:\n  name: foo\n---\nkind: B\n";
    assert_eq!(
        edit(s, r#".meta.name = "bar""#),
        "---\nkind: A\nmeta:\n  name: bar\n---\nkind: B\nmeta:\n  name: bar\n"
    );
}

#[test]
fn multidoc_select_targets_by_content() {
    // Only the Service document is edited.
    let out = edit(STREAM, r#"select(.kind == "Service") | .spec.port = 443"#);
    assert_eq!(
        out,
        "---\nkind: Deployment\nspec:\n  replicas: 2\n---\nkind: Service\nspec:\n  port: 443\n"
    );
    // A non-matching predicate touches nothing.
    assert_eq!(
        edit(STREAM, r#"select(.kind == "Ingress") | .x = 1"#),
        STREAM
    );
}

#[test]
fn multidoc_del_maps_over_documents() {
    // `kind` exists in both; del removes it from each.
    let out = edit(STREAM, "del(.kind)");
    assert_eq!(out, "---\nspec:\n  replicas: 2\n---\nspec:\n  port: 80\n");
}

#[test]
fn anchors_do_not_cross_document_boundaries() {
    // `*x` in doc 2 references an anchor defined only in doc 1. Anchor scope
    // is per-document, so it does not resolve to 1; it composes to null
    // (each document gets a fresh anchor scope). If scopes leaked, `.b`
    // would be 1.
    assert_eq!(qall("---\na: &x 1\n---\nb: *x\n", ".b"), vec![Value::Null]);
    // Within a document, aliases still resolve normally.
    let s = "---\nx: &a 1\ny: *a\n---\nz: &b two\nw: *b\n";
    assert_eq!(qall(s, ".y"), vec![Value::Int(1)]);
    assert_eq!(qall(s, ".w"), vec![Value::Str("two".into())]);
}

#[test]
fn single_document_creates_missing_parents() {
    // No `---`: plain `=` creates the missing levels (jhheider/edikt#85);
    // a path that runs into a scalar still errors.
    assert_eq!(
        edit("a: 1\n", ".missing.deep = 2"),
        "a: 1\nmissing:\n  deep: 2\n"
    );
    let mut doc = parse("a: 1\n").unwrap();
    assert!(doc.apply(&parse_expr(".a.deep = 2").unwrap()).is_err());
}

#[test]
fn multidoc_positional_select_edits_one_document() {
    // `^d1` edits only the second document.
    assert_eq!(
        edit(STREAM, "^d1 | .spec.port = 9090"),
        "---\nkind: Deployment\nspec:\n  replicas: 2\n---\nkind: Service\nspec:\n  port: 9090\n"
    );
    // `^d0` edits only the first.
    assert_eq!(
        edit(STREAM, "^d0.spec.replicas = 9"),
        "---\nkind: Deployment\nspec:\n  replicas: 9\n---\nkind: Service\nspec:\n  port: 80\n"
    );
}

#[test]
fn multidoc_positional_select_is_strict() {
    // A named document is strict: a path `|=` can't find, or `=` can't
    // create, errors (you asked for that document specifically), unlike
    // the lenient map-over-all default. Plain `=` still creates.
    let mut doc = parse(STREAM).unwrap();
    assert!(
        doc.apply(&parse_expr("^d1 | .no.such |= 1").unwrap())
            .is_err()
    );
    assert!(
        doc.apply(&parse_expr("^d1 | .kind.such = 1").unwrap())
            .is_err()
    );
    assert_eq!(
        edit(STREAM, "^d1 | .extra.such = 1"),
        format!("{STREAM}extra:\n  such: 1\n")
    );
}

#[test]
fn multidoc_positional_out_of_range_errors() {
    let mut doc = parse(STREAM).unwrap();
    let e = doc
        .apply(&parse_expr("^d5 | .x = 1").unwrap())
        .unwrap_err()
        .to_string();
    assert!(e.contains("out of range"), "{e}");
}

#[test]
fn multidoc_update_add_assign_noop_on_missing_path() {
    // `|=` and `+=` are no-ops on documents lacking the path (lenient), not
    // errors, across a multi-document stream.
    let s = "---\nreplicas: 2\n---\nkind: Service\n";
    assert_eq!(
        edit(s, ".replicas |= . + 1"),
        "---\nreplicas: 3\n---\nkind: Service\n"
    );
    let s2 = "---\nxs:\n  - 1\n---\nkind: Service\n";
    assert_eq!(
        edit(s2, ".xs += [2]"),
        "---\nxs:\n  - 1\n  - 2\n---\nkind: Service\n"
    );
}

#[test]
fn multidoc_select_chained_edits() {
    // A left-associated pipe chain after `select` applies every stage to the
    // matching documents only.
    let s = "---\nkind: Service\nspec:\n  a: 1\n  b: 1\n---\nkind: Pod\nspec:\n  a: 1\n  b: 1\n";
    let out = edit(
        s,
        r#"select(.kind == "Service") | .spec.a = 9 | .spec.b = 8"#,
    );
    assert_eq!(
        out,
        "---\nkind: Service\nspec:\n  a: 9\n  b: 8\n---\nkind: Pod\nspec:\n  a: 1\n  b: 1\n"
    );
}

#[test]
fn multidoc_update_and_add_assign_map_over_docs() {
    // `|=` bumps replicas in the doc that has it; `+=` appends to the
    // sequence in the doc that has it. Both no-op where absent.
    let s = "---\nreplicas: 2\n---\nreplicas: 5\n";
    assert_eq!(
        edit(s, ".replicas |= . + 1"),
        "---\nreplicas: 3\n---\nreplicas: 6\n"
    );
    let s2 = "---\nxs:\n  - 1\n---\nys:\n  - 9\n";
    assert_eq!(
        edit(s2, ".xs += [2]"),
        "---\nxs:\n  - 1\n  - 2\n---\nys:\n  - 9\n"
    );
}

#[test]
fn comment_mutation_block_yaml() {
    // Head above a mapping entry.
    assert_eq!(
        cedit(
            "web:\n  image: nginx\n  replicas: 3\n",
            ".web.replicas.# = \"scale\""
        ),
        "web:\n  image: nginx\n  # scale\n  replicas: 3\n"
    );
    // Inline on a scalar value.
    assert_eq!(
        cedit("web:\n  image: nginx\n", ".web.image.#.inline = \"pinned\""),
        "web:\n  image: nginx  # pinned\n"
    );
    // Inline on a container key (the block mapping).
    assert_eq!(
        cedit("web:\n  image: nginx\n", ".web.#.inline = \"svc\""),
        "web:  # svc\n  image: nginx\n"
    );
    // Head above a block-sequence item, at the dash's indent.
    assert_eq!(
        cedit("ports:\n  - 80\n  - 443\n", ".ports[1].# = \"https\""),
        "ports:\n  - 80\n  # https\n  - 443\n"
    );
    // Editing a sibling leaves an existing inline comment untouched.
    assert_eq!(
        cedit(
            "# stack\nweb:\n  image: nginx   # keep\n  replicas: 3\n",
            ".web.replicas.# = \"count\""
        ),
        "# stack\nweb:\n  image: nginx   # keep\n  # count\n  replicas: 3\n"
    );
    // Delete, and the result re-parses byte-for-byte to the original.
    assert_eq!(cedit("a: 1\n# note\nb: 2\n", "del(.b.#)"), "a: 1\nb: 2\n");
}

#[test]
fn comment_on_flow_collection_defers_to_reflow() {
    let mut doc = parse("flags: [ssl, verify]\n").unwrap();
    let err =
        edikt_core::apply_comment_mutation(&mut doc, &parse_expr(".flags[0].# = \"x\"").unwrap())
            .unwrap_err()
            .to_string();
    assert!(err.contains("block-style expansion"), "got: {err}");
}

#[test]
fn round_trips_byte_identical() {
    assert_eq!(parse(SAMPLE).unwrap().to_source(), SAMPLE);
}

#[test]
fn queries_typed_values() {
    assert_eq!(
        q(SAMPLE, ".web.image"),
        vec![Value::Str("nginx:1.25".into())]
    );
    assert_eq!(q(SAMPLE, ".web.replicas"), vec![Value::Int(3)]);
    assert_eq!(q(SAMPLE, ".debug"), vec![Value::Bool(false)]);
    assert_eq!(
        q(SAMPLE, ".web.ports[]"),
        vec![Value::Int(80), Value::Int(443)]
    );
    assert_eq!(q(SAMPLE, ".web.ports | length"), vec![Value::Int(2)]);
    assert_eq!(q(SAMPLE, ".web.ports[-1]"), vec![Value::Int(443)]);
}

#[test]
fn set_scalar_touches_only_that_value() {
    // Change one scalar; every other byte (comments, indent, the pinned
    // comment on the same line) stays put.
    let out = edit(SAMPLE, ".web.replicas = 5");
    assert_eq!(
        out,
        "# services\nweb:\n  image: nginx:1.25   # pinned\n  ports:\n    - 80\n    - 443\n  replicas: 5\ndebug: false\n"
    );
}

#[test]
fn set_preserves_inline_comment() {
    let out = edit(SAMPLE, ".web.image = \"nginx:1.27\"");
    // The `# pinned` inline comment and its spacing survive.
    assert!(out.contains("image: nginx:1.27   # pinned"));
}

#[test]
fn set_string_that_looks_numeric_is_quoted() {
    let out = edit(SAMPLE, ".web.replicas = \"3\"");
    assert!(out.contains("replicas: \"3\""));
    // And it re-reads as a string, not an int.
    assert_eq!(q(&out, ".web.replicas"), vec![Value::Str("3".into())]);
}

#[test]
fn update_assign_sees_current() {
    let out = edit(SAMPLE, ".web.replicas |= . + 1");
    assert!(out.contains("replicas: 4"));
}

#[test]
fn append_to_block_sequence() {
    let out = edit(SAMPLE, ".web.ports += [8080]");
    assert_eq!(
        out,
        "# services\nweb:\n  image: nginx:1.25   # pinned\n  ports:\n    - 80\n    - 443\n    - 8080\n  replicas: 3\ndebug: false\n"
    );
}

#[test]
fn delete_mapping_entry() {
    let out = edit(SAMPLE, "del(.debug)");
    assert_eq!(
        out,
        "# services\nweb:\n  image: nginx:1.25   # pinned\n  ports:\n    - 80\n    - 443\n  replicas: 3\n"
    );
}

#[test]
fn delete_nested_entry_keeps_siblings() {
    let out = edit(SAMPLE, "del(.web.replicas)");
    assert_eq!(
        out,
        "# services\nweb:\n  image: nginx:1.25   # pinned\n  ports:\n    - 80\n    - 443\ndebug: false\n"
    );
}

#[test]
fn delete_sequence_item() {
    let out = edit(SAMPLE, "del(.web.ports[0])");
    assert_eq!(
        out,
        "# services\nweb:\n  image: nginx:1.25   # pinned\n  ports:\n    - 443\n  replicas: 3\ndebug: false\n"
    );
}

#[test]
fn new_leaf_key_matches_indent() {
    let out = edit(SAMPLE, ".web.user = \"nginx\"");
    assert!(out.contains("\n  user: nginx\n"));
    // Inserted inside `web`, before `debug`.
    assert!(out.contains("  replicas: 3\n  user: nginx\ndebug: false\n"));
}

#[test]
fn new_key_in_compact_sequence_item_joins_that_mapping() {
    // The new key sits at the last key's column; copying that line's
    // literal prefix (`  - `) used to start a new item instead.
    assert_eq!(
        edit("xs:\n  - a: 1\n", ".xs[0].b = 2"),
        "xs:\n  - a: 1\n    b: 2\n"
    );
    assert_eq!(
        edit("- - x\n  - k: 1\n", ".[0][1].j = 2"),
        "- - x\n  - k: 1\n    j: 2\n"
    );
}

#[test]
fn new_key_goes_before_the_blank_line_after_a_block_scalar() {
    // jhheider/edikt#90, verbatim: the blank line separating the items
    // stays between them.
    assert_eq!(
        edit(
            "npcs:\n  - id: a\n    notes: >-\n      text\n\n  - id: b\n",
            r#".npcs[0].statblock_ref = "x.yaml""#
        ),
        "npcs:\n  - id: a\n    notes: >-\n      text\n    statblock_ref: x.yaml\n\n  - id: b\n"
    );
    // Clip chomping, several blank lines, a comment after them, and a
    // plain mapping: all stay after the new key.
    assert_eq!(
        edit("a:\n  x: |\n    t\n\n\n# c\nb: 2\n", ".a.k = 2"),
        "a:\n  x: |\n    t\n  k: 2\n\n\n# c\nb: 2\n"
    );
    assert_eq!(
        edit("a:\n  x: 1\n\n  # c\nb: 2\n", ".a.k = 2"),
        "a:\n  x: 1\n  k: 2\n\n  # c\nb: 2\n"
    );
    // A block scalar nested deeper still ends its mapping.
    assert_eq!(
        edit("a:\n  m:\n    x: >\n      t\n\nb: 2\n", ".a.k = 2"),
        "a:\n  m:\n    x: >\n      t\n  k: 2\n\nb: 2\n"
    );
    // An appended item, likewise.
    assert_eq!(
        edit("xs:\n  - |-\n    t\n\nb: 2\n", ".xs += [1]"),
        "xs:\n  - |-\n    t\n  - 1\n\nb: 2\n"
    );
    // A whitespace-only line indented past the content is content.
    assert_eq!(
        edit("a:\n  x: |\n    t\n      \n\nb: 2\n", ".a.k = 2"),
        "a:\n  x: |\n    t\n      \n  k: 2\n\nb: 2\n"
    );
    // Under keep chomping the blank lines are the value's: they stay in it.
    let src = "a:\n  x: |+\n    t\n\nb: 2\n";
    let out = edit(src, ".a.k = 2");
    assert_eq!(out, "a:\n  x: |+\n    t\n\n  k: 2\nb: 2\n");
    assert_eq!(q(&out, ".a.x"), vec![Value::Str("t\n\n".into())]);
}

#[test]
fn new_root_key_at_column_zero() {
    let out = edit(SAMPLE, ".name = \"stack\"");
    assert!(out.ends_with("debug: false\nname: stack\n"));
}

#[test]
fn edit_edge_cases() {
    // Update-assign and add-assign compute over the current value.
    assert!(edit("n: 10\n", ".n |= . / 2").contains("n: 5"));
    assert!(edit("n: 1\n", ".n += 4").contains("n: 5"));
    // Piped edits both land.
    assert_eq!(edit("a: 1\nb: 2\n", ".a = 9 | .b = 8"), "a: 9\nb: 8\n");
    // Delete a missing key is a no-op; delete a nested key keeps siblings.
    assert_eq!(edit("a: 1\n", "del(.nope)"), "a: 1\n");
    assert_eq!(edit("m:\n  x: 1\n  y: 2\n", "del(.m.x)"), "m:\n  y: 2\n");
    // Index into a sequence to set an element.
    assert_eq!(
        edit("xs:\n  - 1\n  - 2\n", ".xs[1] = 9"),
        "xs:\n  - 1\n  - 9\n"
    );
    // A negative index counts from the end.
    assert_eq!(
        edit("xs:\n  - 1\n  - 2\n", ".xs[-1] = 9"),
        "xs:\n  - 1\n  - 9\n"
    );
}

#[test]
fn edit_errors_are_clean() {
    // Creating through an array index is refused, not a panic.
    let mut doc = parse("a: 1\n").unwrap();
    assert!(doc.apply(&parse_expr(".a[0] = 1").unwrap()).is_err());
    // Add-assign on a missing key errors.
    let mut doc2 = parse("a: 1\n").unwrap();
    assert!(doc2.apply(&parse_expr(".nope += 1").unwrap()).is_err());
}

#[test]
fn iterate_assignment_maps_over_elements() {
    // `.a[] |= f` maps over elements; `.a[] += x` is per-element `. + x`;
    // `.a[] = x` sets every element. Comments beside elements survive.
    assert_eq!(
        edit("a:\n  - 1\n  - 2\n", ".a[] |= . * 2"),
        "a:\n  - 2\n  - 4\n"
    );
    assert_eq!(
        edit("a:\n  - 1  # one\n  - 2\n", ".a[] += 10"),
        "a:\n  - 11  # one\n  - 12\n"
    );
    assert_eq!(edit("a:\n  - 1\n  - 2\n", ".a[] = 9"), "a:\n  - 9\n  - 9\n");
    // Object iterate fans out over a mapping's values.
    assert_eq!(
        edit("o:\n  x: 1\n  y: 2\n", ".o[] += 5"),
        "o:\n  x: 6\n  y: 7\n"
    );
    // Empty iterate is a no-op for update forms.
    assert_eq!(edit("xs: []\n", ".xs[] |= . + 1"), "xs: []\n");
}

#[test]
fn delete_missing_is_a_noop_like_the_other_formats() {
    // Regression: YAML `del` of a missing key / OOB index used to error;
    // jq semantics (and every other format) make it a silent no-op.
    assert_eq!(edit("a: 1\nb: 2\n", "del(.nope)"), "a: 1\nb: 2\n");
    assert_eq!(edit("xs:\n  - 1\n", "del(.xs[9])"), "xs:\n  - 1\n");
    assert_eq!(edit("a: 1\n", "del(.deep.miss)"), "a: 1\n");
}

#[test]
fn delete_iterate_fans_out() {
    // `del(.a[])` empties a sequence or mapping to its inline empty form,
    // jq's `del(.[]) -> []`/`{}`; comments inside the emptied region go.
    assert_eq!(edit("a:\n  - 1\n  - 2\n", "del(.a[])"), "a: []\n");
    assert_eq!(edit("o:\n  x: 1\n  y: 2\n", "del(.o[])"), "o: {}\n");
    assert_eq!(
        edit("a:\n  - 1  # one\n  - 2  # two\n", "del(.a[])"),
        "a: []\n"
    );
    assert_eq!(edit("a: [1, 2]\n", "del(.a[])"), "a: []\n");
    assert_eq!(edit("- 1\n- 2\n", "del(.[])"), "[]\n");
    // A nested iterate composes the per-item deletes; an item whose only
    // key goes is left `{}`, as in jq, not deleted with it (#111).
    assert_eq!(
        edit("a:\n  - b: 1\n  - b: 2\n", "del(.a[].b)"),
        "a:\n  - {}\n  - {}\n"
    );
    // Missing target / empty collection is a no-op.
    assert_eq!(edit("a: []\n", "del(.a[])"), "a: []\n");
    assert_eq!(edit("a: 1\n", "del(.nope[])"), "a: 1\n");
    // Multi-document: a `[]` fan-out maps over every selected document.
    assert_eq!(
        edit("a:\n  - 1\n  - 2\n---\na:\n  - 3\n", "del(.a[])"),
        "a: []\n---\na: []\n"
    );
}

#[test]
fn replaces_a_mapping_leaving_the_rest() {
    // Once refused (jhheider/edikt#83); the splice tests cover the layouts.
    assert_eq!(
        edit(SAMPLE, ".web = 1"),
        "# services\nweb: 1\ndebug: false\n"
    );
}

#[test]
fn resolves_anchors_aliases_and_merge_keys() {
    let src = "base: &b\n  timeout: 30\n  retries: 3\nprod:\n  <<: *b\n  retries: 5\n";
    // The anchored mapping is directly queryable.
    assert_eq!(q(src, ".base.timeout"), vec![Value::Int(30)]);
    // A merge key (`<<: *b`) pulls the anchor's keys into `prod`...
    assert_eq!(q(src, ".prod.timeout"), vec![Value::Int(30)]);
    // ...but an explicit key wins over the merged one.
    assert_eq!(q(src, ".prod.retries"), vec![Value::Int(5)]);
}

#[test]
fn anchors_fixture_round_trips_and_edits_surgically() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/yaml");
    let src = std::fs::read_to_string(dir.join("anchors.yaml")).unwrap();
    // Byte-identical round-trip over anchors, flow, folded scalars, comments.
    assert_eq!(parse(&src).unwrap().to_source(), src);
    // Merge-key resolution: development inherits `adapter` from &defaults.
    assert_eq!(
        q(&src, ".development.adapter"),
        vec![Value::Str("postgres".into())]
    );
    // Flow collections query.
    assert_eq!(
        q(&src, ".production.flags[0]"),
        vec![Value::Str("ssl".into())]
    );
    assert_eq!(
        q(&src, ".production.meta.owner"),
        vec![Value::Str("ops".into())]
    );
    // A surgical edit changes exactly one line.
    let out = edit(&src, ".production.pool = 50");
    let diff: Vec<_> = src
        .lines()
        .zip(out.lines())
        .filter(|(a, b)| a != b)
        .collect();
    assert_eq!(diff, vec![("  pool: 25", "  pool: 50")]);
}

#[test]
fn crlf_edits_preserve_line_endings() {
    // set: only the scalar bytes change; CRLF endings untouched.
    let src = "a: 1\r\nb: 2\r\n";
    assert_eq!(edit(src, ".a = 5"), "a: 5\r\nb: 2\r\n");
    // new key: the inserted line uses CRLF too, not a lone \n.
    assert_eq!(edit(src, ".c = 9"), "a: 1\r\nb: 2\r\nc: 9\r\n");
    // append: same.
    let seq = "xs:\r\n  - 1\r\n  - 2\r\n";
    assert_eq!(
        edit(seq, ".xs += [3]"),
        "xs:\r\n  - 1\r\n  - 2\r\n  - 3\r\n"
    );
    // Emptying a block container keeps the line's CRLF (its `\r` used to
    // go with the removed items, leaving a lone `\n`).
    assert_eq!(
        edit("a:\r\n  - 1\r\nb: 2\r\n", "del(.a[])"),
        "a: []\r\nb: 2\r\n"
    );
    assert_eq!(edit("o:\r\n  x: 1\r\n", "del(.o[])"), "o: {}\r\n");
    // A head comment's new line ends in CRLF too (it was a bare `\n`).
    assert_eq!(cedit(src, ".b.# = \"note\""), "a: 1\r\n# note\r\nb: 2\r\n");
    // Inserted lines follow the dominant ending, not a stray CRLF.
    assert_eq!(
        edit("a: 1\nb: 2\r\nc: 3\n", ".d = 4"),
        "a: 1\nb: 2\r\nc: 3\nd: 4\n"
    );
}

#[test]
fn foot_comment_on_an_unterminated_last_line() {
    // Used to glue onto the value (`a: 1# x`), which reads back as `1# x`.
    let out = cedit("a: 1", ".a.#.foot = \"x\"");
    assert_eq!(out, "a: 1\n# x");
    assert_eq!(q(&out, ".a"), vec![json!(1)]);
}

#[test]
fn bom_is_kept_out_of_the_parse_and_restored() {
    // libyaml used to report spans past the BOM that didn't fit the
    // source ("out-of-range span 0..1"), so a BOM file couldn't be read.
    let src = "\u{FEFF}a: 1\nb: 2\n";
    assert_eq!(q(src, ".a"), vec![json!(1)]);
    assert_eq!(parse(src).unwrap().to_source(), src);
    assert_eq!(edit(src, ".a = 5"), "\u{FEFF}a: 5\nb: 2\n");
    assert_eq!(cedit(src, ".a.# = \"n\""), "\u{FEFF}# n\na: 1\nb: 2\n");
}

#[test]
fn roundtrips_every_fixture() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/yaml");
    let mut count = 0;
    for entry in std::fs::read_dir(&dir).expect("fixtures/yaml directory") {
        let path = entry.unwrap().path();
        let src = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            parse(&src).unwrap().to_source(),
            src,
            "round-trip must be byte-identical: {}",
            path.display()
        );
        count += 1;
    }
    assert!(count >= 3, "expected yaml fixtures, found {count}");
}

#[test]
fn append_after_block_scalar_item() {
    // The last item is a block literal; its span starts at the content, not
    // the dash. Appending must still work (derive the dash from the seq mark).
    let src = "items:\n  - |\n    literal\n  - plain\n";
    let out = edit(src, ".items += [\"x\"]");
    assert_eq!(out, "items:\n  - |\n    literal\n  - plain\n  - x\n");
}

/// Set the string at `path` in `src` and return the new source, checking
/// that it reads back as that string.
fn set_block(src: &str, path: &str, value: &str) -> String {
    let expr = parse_expr(path).unwrap();
    let steps = expr.as_path().unwrap();
    let value = Value::Str(value.into());
    let mut doc = parse(src).unwrap();
    doc.set(0, steps, &value, edit::Strictness::Strict).unwrap();
    let out = doc.to_source();
    assert_eq!(q(&out, path), vec![value], "{out:?}");
    out
}

#[test]
fn block_scalar_set_keeps_its_style() {
    // jhheider/edikt#89: a `>-` prose field, and the blank line after it,
    // stay as they were around the new text.
    assert_eq!(
        set_block(
            "npcs:\n  - id: a\n    fate: >-\n      old text\n      wraps\n\n  - id: b\n",
            ".npcs[0].fate",
            "new text"
        ),
        "npcs:\n  - id: a\n    fate: >-\n      new text\n\n  - id: b\n"
    );
    // Literal lines go in as lines, at the scalar's own indent.
    assert_eq!(
        set_block("x: |\n    old\nother: 1\n", ".x", "a\nb\n"),
        "x: |\n    a\n    b\nother: 1\n"
    );
    // Folded text isn't reflowed: a long line stays one line, and a line
    // break is written as the blank line `>` spells it with.
    let long = "word ".repeat(30);
    let long = long.trim_end();
    assert_eq!(
        set_block("x: >\n  old\ny: 1\n", ".x", &format!("{long}\n")),
        format!("x: >\n  {long}\ny: 1\n")
    );
    assert_eq!(
        set_block("x: >\n  old\ny: 1\n", ".x", "a\nb\n\nc\n"),
        "x: >\n  a\n\n  b\n\n\n  c\ny: 1\n"
    );
    // Next to a more-indented line, `>` keeps line breaks as they are.
    assert_eq!(
        set_block("x: >\n  old\ny: 1\n", ".x", "a\n  code\nb\n"),
        "x: >\n  a\n    code\n  b\ny: 1\n"
    );
    // Header comment, anchor, and tag stay; aliases follow the new text.
    assert_eq!(
        set_block("x: &a !!str |  # c\n  old\ny: *a\n", ".x", "q\n"),
        "x: &a !!str |  # c\n  q\ny: *a\n"
    );
    // `|=` over the current text keeps the chomping it already fits.
    assert_eq!(
        edit("x: |\n  t\ny: 1\n", r#".x |= . + "more\n""#),
        "x: |\n  t\n  more\ny: 1\n"
    );
    // CRLF files get CRLF lines.
    assert_eq!(
        set_block("x: >-\r\n  old\r\n\r\ny: 1\r\n", ".x", "a\nb"),
        "x: >-\r\n  a\r\n\r\n  b\r\n\r\ny: 1\r\n"
    );
}

/// The content lines of the block scalar `key: >...` in `out`, `\r`
/// stripped: every line after the header up to the next line at the key's
/// indent or less.
fn block_lines<'a>(out: &'a str, key: &str) -> Vec<&'a str> {
    let mut lines = out.lines();
    let header = lines
        .by_ref()
        .find(|l| l.trim_start().starts_with(&format!("{key}: >")))
        .unwrap_or_else(|| panic!("no `{key}: >` in {out:?}"));
    let indent = header.len() - header.trim_start().len();
    lines
        .map(|l| l.trim_end_matches('\r'))
        .take_while(|l| l.trim().is_empty() || l.len() - l.trim_start().len() > indent)
        .collect()
}

/// A text line `width` chars long at `indent`, filled to the brim: any
/// next word would have overrun it.
fn brim(indent: usize, width: usize) -> String {
    format!("{}{} b", " ".repeat(indent), "a".repeat(width - indent - 2))
}

/// `x: <header>` holding a value filled to `width` (at indent 2), then `y`.
fn filled(header: &str, width: usize, nl: &str) -> String {
    format!("x: {header}{nl}{}{nl}  c{nl}y: 1{nl}", brim(2, width))
}

/// `n` copies of `word`, `per` to a line, each line at `indent`.
fn words(word: &str, n: usize, per: usize, indent: &str) -> String {
    let all = vec![word; n];
    all.chunks(per)
        .map(|c| format!("{indent}{}", c.join(" ")))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn folded_scalar_refolds_to_the_file_width() {
    // jhheider/edikt#108: prose in a `>-` field filled to 100 columns (as
    // the-drowning-coast's registries are) is folded back to that width.
    let old = "npcs:\n  - id: a\n    fate: >-\n      \
        Decided at his table, the evening after the warehouse burns. He offers the PCs three things:\n      \
        join him (and he sends them south), leave the city, or die. Refused, he fights, and he usually\n      \
        dies in his courtyard.\n\n  - id: b\n";
    let width = old.lines().map(|l| l.chars().count()).max().unwrap();
    assert_eq!(width, 100);
    let new = "Told the truth about the smuggler, with proof, he can stand down: he goes to \
        ground, or hands himself to the captain. Every branch ends his story in Book 1 and puts \
        the PCs on the south road; he never flees to the lowlands.";
    assert_eq!(
        set_block(old, ".npcs[0].fate", new),
        "npcs:\n  - id: a\n    fate: >-\n      \
        Told the truth about the smuggler, with proof, he can stand down: he goes to ground, or hands\n      \
        himself to the captain. Every branch ends his story in Book 1 and puts the PCs on the south\n      \
        road; he never flees to the lowlands.\n\n  - id: b\n"
    );

    // Exact, at 40 (the least width folded at): 38 chars past the indent.
    let nato = "alpha bravo charlie delta echo foxtrot golf hotel india juliet";
    assert_eq!(
        set_block(&filled(">-", 40, "\n"), ".x", nato),
        "x: >-\n  alpha bravo charlie delta echo foxtrot\n  golf hotel india juliet\ny: 1\n"
    );
    // A word longer than the width gets a line of its own, unsplit.
    let long = "z".repeat(50);
    assert_eq!(
        set_block(&filled(">", 40, "\n"), ".x", &format!("a {long} b c\n")),
        format!("x: >\n  a\n  {long}\n  b c\ny: 1\n")
    );
    // Width is in chars, not bytes.
    let e = "é".repeat(10);
    assert_eq!(
        set_block(&filled(">-", 40, "\n"), ".x", &[e.as_str(); 4].join(" ")),
        format!("x: >-\n  {e} {e} {e}\n  {e}\ny: 1\n")
    );
    // A run of spaces, a tab, and a space at an end are never break points.
    let (a, b) = ("a".repeat(30), "b".repeat(10));
    assert_eq!(
        set_block(
            &filled(">-", 40, "\n"),
            ".x",
            &format!("{a}  {b} ccccc\tddddd e ")
        ),
        format!("x: >-\n  {a}  {b}\n  ccccc\tddddd e \ny: 1\n")
    );
    // Paragraphs fold one by one; a more-indented line, and the breaks
    // around it, are written as they are.
    let code = "  a long code line that runs past the width of forty";
    assert_eq!(
        set_block(
            &filled(">", 40, "\n"),
            ".x",
            &format!("alpha bravo charlie delta echo foxtrot golf\n\nhotel\n{code}\nindia\n")
        ),
        format!(
            "x: >\n  alpha bravo charlie delta echo foxtrot\n  golf\n\n\n  hotel\n  {code}\n  india\ny: 1\n"
        )
    );
    // CRLF files get CRLF lines.
    assert_eq!(
        set_block(&filled(">-", 40, "\r\n"), ".x", nato),
        "x: >-\r\n  alpha bravo charlie delta echo foxtrot\r\n  golf hotel india juliet\r\ny: 1\r\n"
    );
}

#[test]
fn folded_scalar_width_is_file_wide() {
    // A short value that wraps, in a file of prose filled to 100 columns,
    // folds at 100, not at its own few columns.
    let src = format!("a: >-\n{}\n  c\nb: >-\n  old\n  text\n", brim(2, 100));
    let out = set_block(&src, ".b", &words("word", 40, 40, ""));
    assert_eq!(
        out,
        format!(
            "a: >-\n{}\n  c\nb: >-\n{}\n",
            brim(2, 100),
            words("word", 40, 19, "  ")
        )
    );
    // When the file's evidence isn't filled prose (one sentence per line
    // in `a`), the value's own filling (60) is the width.
    let src = format!(
        "a: >\n  Short sentence.\n  A much longer sentence that runs past the first one here.\n\
         b: >-\n{}\n  c\n",
        brim(2, 60)
    );
    assert_eq!(
        set_block(&src, ".b", &words("word", 40, 40, "")),
        format!(
            "a: >\n  Short sentence.\n  A much longer sentence that runs past the first one here.\n\
             b: >-\n{}\n",
            words("word", 40, 11, "  ")
        )
    );
    // A value that was one line stays one line, whatever the file's width.
    let src = format!("a: >-\n{}\n  c\nb: >-\n  old\n", brim(2, 100));
    let long = words("word", 40, 40, "");
    assert_eq!(
        set_block(&src, ".b", &long),
        format!("a: >-\n{}\n  c\nb: >-\n  {long}\n", brim(2, 100))
    );
}

#[test]
fn folded_scalar_without_filled_evidence_is_not_refolded() {
    let long = words("word", 40, 40, "");
    for old in [
        // One line, or one line per paragraph, or lines kept apart by a
        // more-indented one: it never wrapped.
        "x: >-\n  aaa\ny: 1\n",
        "x: >-\n  aaa\n\n  bbb\ny: 1\n",
        "x: >-\n  aaa\n    code\n  bbb\ny: 1\n",
        // One sentence per line: the second sentence's first word had
        // room on the first line, so the text wasn't filled to a width.
        "x: >-\n  The first sentence is short.\n  The second sentence is a good deal longer than it.\ny: 1\n",
        // Wrapped by hand with room to spare.
        "x: >-\n  Some text broken early\n  on purpose, then carried on for a good long while more.\ny: 1\n",
        // Filled, but narrower than 40: too thin to go on (jhheider/edikt#89's
        // `old` / `text`).
        "x: >-\n  old\n  text\ny: 1\n",
        "x: >-\n  aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa b\n  c\ny: 1\n",
    ] {
        assert_eq!(
            set_block(old, ".x", &long),
            format!("x: >-\n  {long}\ny: 1\n"),
            "{old:?}"
        );
    }
    // A literal scalar is never folded, however well filled.
    assert_eq!(
        set_block(&filled("|-", 60, "\n"), ".x", &long),
        format!("x: |-\n  {long}\ny: 1\n")
    );
}

#[test]
fn folded_scalar_refold_reads_back() {
    // Every folded spelling reads back as exactly the assigned string
    // (`set_block` checks), stays a folded block, and keeps each line of
    // text within the width unless it has no break point.
    let values = [
        "one two three four five six seven eight nine ten",
        "  leading spaces then words and more words",
        "trailing spaces after words   ",
        "double  spaces  between  every  word  here",
        "tabs\tbetween words\tand\t more \twords",
        " a b c d e f g h i j k l m n o p q r s t u v w x y z ",
        "ünïcödé wörds ïn ä rüw thät ärë wïdër ïn bytës",
        "averyveryverylongwordthatcannotbesplitbyanymeansatallreally and short ones",
        "para one is here\n\npara two is here\n",
        "text line\n  more indented line with words\n\tand a tab one\nback to text\n",
        "x\n\n\n\ny z w v u t s\n\n",
        "# not a comment: - [not] {flow} & * ! | > ' \" % @ `",
        "---\n...\n--- a b c",
        "word",
        "",
        "\n",
    ];
    let mut folded = 0;
    for width in 40..=64 {
        for header in [">", ">-", ">+"] {
            let old = filled(header, width, "\n");
            for value in values {
                let value = [value; 3].join(" ");
                let out = set_block(&old, ".x", &value);
                assert!(out.starts_with("x: >"), "{out:?}");
                let lines = block_lines(&out, "x");
                folded += usize::from(lines.iter().filter(|l| !l.is_empty()).count() > 3);
                for line in lines {
                    let text = &line[2.min(line.len())..];
                    let breakable = text.char_indices().any(|(i, c)| {
                        c == ' '
                            && i > 0
                            && !text[..i].ends_with([' ', '\t'])
                            && !text[i + 1..].is_empty()
                            && !text[i + 1..].starts_with([' ', '\t'])
                    });
                    assert!(
                        line.chars().count() <= width
                            || !breakable
                            || text.starts_with([' ', '\t']),
                        "{line:?} over {width} in {out:?}"
                    );
                }
            }
        }
    }
    assert!(folded > 400, "only {folded} folded");
}

#[test]
fn block_scalar_chomping_follows_the_value() {
    // Chomping stays while it fits the value's trailing line breaks, and
    // changes to the one that does when it doesn't.
    assert_eq!(
        set_block("x: |\n  old\ny: 1\n", ".x", "new"),
        "x: |-\n  new\ny: 1\n"
    );
    assert_eq!(
        set_block("x: |-  # c\n  old\n\ny: 1\n", ".x", "new\n"),
        "x: |  # c\n  new\n\ny: 1\n"
    );
    assert_eq!(
        set_block("x: >2-\n  old\ny: 1\n", ".x", "new\n"),
        "x: >2\n  new\ny: 1\n"
    );
    // A value turned `+` owns the blank lines after it.
    assert_eq!(
        set_block("x: |-\n  old\n\n\ny: 1\n", ".x", "a\n\n"),
        "x: |+\n  a\n\ny: 1\n"
    );
    // A `+` value turned `-` leaves the blank lines after it, now
    // separators.
    assert_eq!(
        set_block("x: |+\n  old\n\n\ny: 1\n", ".x", "a"),
        "x: |-\n  a\n\n\ny: 1\n"
    );
    // Empty values, and only line breaks.
    assert_eq!(set_block("x: |\n  old\ny: 1\n", ".x", ""), "x: |\ny: 1\n");
    assert_eq!(
        set_block("x: |\n  old\ny: 1\n", ".x", "\n\n"),
        "x: |+\n\n\ny: 1\n"
    );
    // A block with no content yet takes the file's indent.
    assert_eq!(
        set_block("x: |\n\ny: 1\n", ".x", "t\n"),
        "x: |\n  t\n\ny: 1\n"
    );
}

#[test]
fn block_scalar_indentation_indicator() {
    // Text starting with a space or tab needs an indentation indicator;
    // one the header already has is kept.
    assert_eq!(
        set_block("x: |\n  old\ny: 1\n", ".x", " lead\n"),
        "x: |2\n   lead\ny: 1\n"
    );
    assert_eq!(
        set_block("x: |\n  old\ny: 1\n", ".x", "\ttab\n"),
        "x: |2\n  \ttab\ny: 1\n"
    );
    assert_eq!(
        set_block("x: |4\n      old\ny: 1\n", ".x", " lead\n"),
        "x: |4\n     lead\ny: 1\n"
    );
    // Counted from the dash of a sequence item, anchor or not.
    assert_eq!(
        set_block("- &a |\n  old\n- *a\n", ".[0]", " lead\n"),
        "- &a |2\n   lead\n- *a\n"
    );
    assert_eq!(
        set_block("- - x\n  - |\n    old\n", ".[0][1]", " lead"),
        "- - x\n  - |2-\n     lead\n"
    );
    assert_eq!(set_block("--- |\n  old\n", ".", " q\n"), "--- |2\n   q\n");
}

#[test]
fn block_scalar_replaced_by_another_type() {
    // A string no block scalar can hold goes double-quoted.
    assert_eq!(
        set_block("x: |\n  old\n\ny: 1\n", ".x", "bad\u{1}"),
        "x: \"bad\\x01\"\n\ny: 1\n"
    );
    // So does one whose indentation indicator can't be worked out (no
    // dash on the item's line), or whose block doesn't read back as
    // written (an explicit `?` key indents from its `?`, not the `:`).
    assert_eq!(
        set_block("-\n  |\n    old\n", ".[0]", " lead\n"),
        "-\n  \" lead\\n\"\n"
    );
    assert_eq!(
        set_block("? a\n: |2\n    old\n", ".a", "new\n"),
        "? a\n: \"new\\n\"\n"
    );
    // A non-string replaces the block on its key line: the anchor and
    // comment stay, a core tag that no longer fits goes.
    assert_eq!(
        edit("x: &a !!str |  # c\n  old\n\ny: 1\n", ".x = 5"),
        "x: &a 5  # c\n\ny: 1\n"
    );
    assert_eq!(
        edit("x: |  # c\n  old\n\ny: 1\n", ".x = [1, 2]"),
        "x:  # c\n  - 1\n  - 2\n\ny: 1\n"
    );
    assert_eq!(edit("- >\n  old\n- b\n", ".[0] = null"), "- null\n- b\n");
    // Deleting a block scalar entry works.
    assert_eq!(
        edit("x: |\n  line1\n  line2\nother: 1\n", "del(.x)"),
        "other: 1\n"
    );
}

#[test]
fn unrelated_edit_preserves_scalar_spelling() {
    // `True` is core-schema bool, but editing a *different* key must not
    // re-spell it; to_source returns spliced bytes, not a re-emit.
    let src = "e: True\no: 1\n";
    let out = edit(src, ".o = 2");
    assert_eq!(out, "e: True\no: 2\n");
}

#[test]
fn deleting_shadow_key_reexposes_merged_value() {
    // prod.b is an explicit override of base.b (merged via `<<`). Deleting the
    // physical override lets the merged value show through again.
    let src = "base: &b\n  a: 1\n  b: 2\nprod:\n  <<: *b\n  b: 3\n";
    assert_eq!(q(src, ".prod.b"), vec![Value::Int(3)]);
    let out = edit(src, "del(.prod.b)");
    assert_eq!(out, "base: &b\n  a: 1\n  b: 2\nprod:\n  <<: *b\n");
    // With the override gone, the merged value (2) is what remains.
    assert_eq!(q(&out, ".prod.b"), vec![Value::Int(2)]);
}

#[test]
fn setting_merged_key_creates_physical_override() {
    // `.prod.a` exists only via the merge; setting it inserts a real key.
    let src = "base: &b\n  a: 1\nprod:\n  <<: *b\n";
    let out = edit(src, ".prod.a = 9");
    assert_eq!(out, "base: &b\n  a: 1\nprod:\n  <<: *b\n  a: 9\n");
    assert_eq!(q(&out, ".prod.a"), vec![Value::Int(9)]);
}

#[test]
fn source_slice_block_dedents_and_flow_is_verbatim() {
    let doc = parse(SAMPLE).unwrap();
    let slice = |p: &str| doc.source_slice(parse_expr(p).unwrap().as_path().unwrap());
    // A block mapping is returned dedented to the margin (valid standalone
    // YAML), with its inline comment intact.
    assert_eq!(
        slice(".web"),
        vec!["image: nginx:1.25   # pinned\nports:\n  - 80\n  - 443\nreplicas: 3"]
    );
    // A block sequence, dedented.
    assert_eq!(slice(".web.ports"), vec!["- 80\n- 443"]);
    // A scalar is its exact bytes.
    assert_eq!(slice(".web.image"), vec!["nginx:1.25"]);
    // Iterate yields one slice per element.
    assert_eq!(slice(".web.ports[]"), vec!["80", "443"]);
}

#[test]
fn source_slice_flow_collection_is_verbatim() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/yaml");
    let src = std::fs::read_to_string(dir.join("anchors.yaml")).unwrap();
    let doc = parse(&src).unwrap();
    let slice = |p: &str| doc.source_slice(parse_expr(p).unwrap().as_path().unwrap());
    // A flow sequence/mapping comes back verbatim (already self-contained).
    assert_eq!(slice(".production.flags"), vec!["[ssl, verify, fast]"]);
    assert_eq!(slice(".production.meta"), vec!["{ owner: ops, tier: 1 }"]);
}

// --- comment model (extraction + commented emit) -----------------------

#[test]
fn extracts_comments_by_kind() {
    let doc = parse(SAMPLE).unwrap();
    let c = doc.to_commented().unwrap();
    assert_eq!(c.to_value(), doc.to_value(), "shapes must match");
    let edikt_core::CommentedNode::Object(top) = &c.node else {
        panic!("expected object");
    };
    // `# services` is the banner above the first key.
    assert_eq!(top[0].0, "web");
    assert_eq!(top[0].1.comments.head, vec!["services"]);
    let edikt_core::CommentedNode::Object(web) = &top[0].1.node else {
        panic!("expected mapping");
    };
    // `image: nginx:1.25   # pinned`
    assert_eq!(web[0].1.comments.inline.as_deref(), Some("pinned"));
}

#[test]
fn extracts_container_entry_inline_and_item_comments() {
    let src = "web: # svc\n  # first port\n  ports:\n    - 80 # http\n    - 443\n";
    let c = parse(src).unwrap().to_commented().unwrap();
    let edikt_core::CommentedNode::Object(top) = &c.node else {
        panic!("expected object");
    };
    // Inline on a key whose value is a container.
    assert_eq!(top[0].1.comments.inline.as_deref(), Some("svc"));
    let edikt_core::CommentedNode::Object(web) = &top[0].1.node else {
        panic!("expected mapping");
    };
    assert_eq!(web[0].1.comments.head, vec!["first port"]);
    let edikt_core::CommentedNode::Array(ports) = &web[0].1.node else {
        panic!("expected sequence");
    };
    assert_eq!(ports[0].comments.inline.as_deref(), Some("http"));
}

#[test]
fn extracts_trailing_foot_and_comment_only_doc() {
    let c = parse("a: 1\n# the end\n").unwrap().to_commented().unwrap();
    assert_eq!(c.comments.foot, vec!["the end"]);
    // A comment-only document keeps its comments (as the null's head).
    let c2 = parse("# just a comment\n").unwrap().to_commented().unwrap();
    assert_eq!(c2.comments.head, vec!["just a comment"]);
}

#[test]
fn commented_emit_places_all_kinds() {
    let c = parse(SAMPLE).unwrap().to_commented().unwrap();
    let (out, warnings) = emit_commented(&c).unwrap();
    assert!(warnings.is_empty());
    // (Sequence items sit at their key's indent; libyaml's block style,
    // same as the plain emitter.)
    assert_eq!(
        out,
        "# services\nweb:\n  image: nginx:1.25 # pinned\n  ports:\n  - 80\n  - 443\n  replicas: 3\ndebug: false\n"
    );
    // The emitted YAML re-parses with the same comments and values.
    let again = parse(&out).unwrap().to_commented().unwrap();
    assert_eq!(again, c);
}

#[test]
fn commented_emit_matches_plain_emit_without_comments() {
    let value = parse(SAMPLE).unwrap().to_value();
    let (plain, _) = emit(&value).unwrap();
    let (commented, _) = emit_commented(&edikt_core::Commented::from_value(&value)).unwrap();
    assert_eq!(plain, commented, "no comments -> byte-identical to today");
}

#[test]
fn compose_fixture_comments_survive_extraction_and_emit() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/yaml");
    let src = std::fs::read_to_string(dir.join("compose.yaml")).unwrap();
    let doc = parse(&src).unwrap();
    let c = doc.to_commented().unwrap();
    assert_eq!(c.to_value(), doc.to_value(), "shapes must match");
    assert!(c.has_comments());
    let (out, _) = emit_commented(&c).unwrap();
    // The emitted YAML re-reads to the same value and keeps the comments.
    assert_eq!(parse(&out).unwrap().to_value(), doc.to_value());
    assert!(parse(&out).unwrap().to_commented().unwrap().has_comments());
}

#[test]
fn emits_yaml_round_trippable_through_value() {
    let value = parse(SAMPLE).unwrap().to_value();
    let (yaml, warnings) = emit(&value).unwrap();
    assert!(warnings.is_empty());
    assert_eq!(parse(&yaml).unwrap().to_value(), value);
}

#[test]
fn has_comments_detected() {
    assert!(parse(SAMPLE).unwrap().has_comments());
    assert!(!parse("a: 1\n").unwrap().has_comments());
}

#[test]
fn empty_document_is_null() {
    assert_eq!(parse("").unwrap().to_value(), Value::Null);
    assert_eq!(parse("# just a comment\n").unwrap().to_value(), Value::Null);
}

#[test]
fn queries_compose_fixture() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/yaml");
    let src = std::fs::read_to_string(dir.join("compose.yaml")).unwrap();
    // Fixture round-trips byte-identically.
    assert_eq!(parse(&src).unwrap().to_source(), src);
    assert_eq!(
        q(&src, ".services.web.image"),
        vec![Value::Str("nginx:1.25".into())]
    );
    assert_eq!(
        q(&src, ".services | keys"),
        vec![Value::Array(vec![
            Value::Str("db".into()),
            Value::Str("web".into()),
        ])]
    );
}

// --- emit: null / float / nested collections ---------------------------

#[test]
fn emit_covers_null_float_and_nested_collections() {
    let value = Value::Object(vec![
        ("nothing".into(), Value::Null),
        ("ratio".into(), Value::Float(1.5)),
        (
            "list".into(),
            Value::Array(vec![Value::Null, Value::Int(1)]),
        ),
    ]);
    let (yaml, warnings) = emit(&value).unwrap();
    assert!(warnings.is_empty());
    // Round-trips through the value model.
    assert_eq!(parse(&yaml).unwrap().to_value(), value);
    // Null emits plain; a float keeps its decimal point.
    assert!(yaml.contains("nothing: null"), "got: {yaml}");
    assert!(yaml.contains("ratio: 1.5"), "got: {yaml}");
}

// --- edit: error and edge paths ----------------------------------------

#[test]
fn edit_error_paths_are_clean() {
    let e = |src: &str, expr: &str| {
        let mut d = parse(src).unwrap();
        d.apply(&parse_expr(expr).unwrap()).unwrap_err().to_string()
    };
    // A bare query isn't a mutation.
    assert!(e("a: 1\n", ".a").contains("expected an assignment"));
    // `del` with the wrong arity, and `del` of the whole document.
    assert!(e("a: 1\n", "del(.a; .b)").contains("one path"));
    assert!(e("a: 1\n", "del(.)").contains("whole document"));
    // A Field into a scalar or a non-mapping, and an out-of-range index,
    // report "path not found". Creating an array element under a missing
    // key, or through an iterate, is refused outright; a comment step is
    // not a value path.
    assert!(e("a: 1\n", ".a.child = 1").contains("path not found"));
    assert!(e("a: 1\n", ".m[0].x = 1").contains("cannot create array elements"));
    assert!(e("xs:\n  - 1\n", ".xs.name = 1").contains("path not found"));
    assert!(e("xs:\n  - 1\n", ".xs[5] = 9").contains("path not found"));
    assert!(e("a: 1\n", ".xs[] = 1").contains("cannot create through `[]`"));
    assert!(e("a: 1\n", ".a.# = \"x\"").contains("path not found"));
    // Growing a multi-line flow collection would reflow it: refused.
    assert!(e("xs: [1,\n  2]\n", ".xs += [3]").contains("multi-line flow"));
}

#[test]
fn a_wrapped_scalar_is_replaced_whole() {
    // Every line of the old value belongs to it, so the whole span goes and
    // nothing around it moves.
    let set = |src: &str, expr: &str| {
        let mut d = parse(src).unwrap();
        d.apply(&parse_expr(expr).unwrap()).unwrap();
        d.to_source()
    };
    let seq = "s:\n  - one\n    two\n  - three\n";
    assert_eq!(set(seq, ".s[0] = \"x\""), "s:\n  - x\n  - three\n");
    assert_eq!(
        set(seq, ".s[0] = {\"run\": \"a\"}"),
        "s:\n  - run: a\n  - three\n"
    );
    // Rewriting the list goes element by element, through the same path.
    assert_eq!(set(seq, ".s = [\"x\"]"), "s:\n  - x\n");
    assert_eq!(
        set("k: one\n  two # c\nn: 1\n", ".k = \"x\""),
        "k: x # c\nn: 1\n"
    );
    assert_eq!(
        set("k: \"a\n  b\"\nn: 1\n", ".k = \"c\""),
        "k: \"c\"\nn: 1\n"
    );
    assert_eq!(set("k: 'a\n  b'\n", ".k = [1]"), "k:\n  - 1\n");
    assert_eq!(set("k:\n  one\n  two\n", ".k = \"x\""), "k:\n  x\n");
    assert_eq!(set("[one\n two, three]\n", ".[0] = \"x\""), "[x, three]\n");
    assert_eq!(
        set("k: one\r\n  two\r\nn: 1\r\n", ".k = [\"x\"]"),
        "k:\r\n  - x\r\nn: 1\r\n"
    );
}

#[test]
fn append_to_aliased_sequence_is_refused() {
    // An alias resolves to a `Value::Array` held in a *scalar* node, so `+=`
    // can't splice into it as a block sequence; refuse rather than reflow.
    let src = "base: &b\n  - 1\n  - 2\nprod: *b\n";
    let mut d = parse(src).unwrap();
    let err = d
        .apply(&parse_expr(".prod += [3]").unwrap())
        .unwrap_err()
        .to_string();
    assert!(err.contains("needs a sequence"), "got: {err}");
}

#[test]
fn edits_without_trailing_newline() {
    // New key: a fresh line is started before the added entry; the file's
    // lack of a trailing newline is preserved.
    assert_eq!(edit("a: 1", ".b = 2"), "a: 1\nb: 2");
    // Append: the inserted item leads with a newline and drops the trailer,
    // so the no-trailing-newline shape survives.
    assert_eq!(edit("xs:\n  - 1", ".xs += [2]"), "xs:\n  - 1\n  - 2");
}

#[test]
fn delete_empty_collections_and_mismatched_paths() {
    // Deleting an entry whose value is an empty flow collection (block_end
    // over an empty sequence / mapping).
    assert_eq!(edit("xs: []\nother: 1\n", "del(.xs)"), "other: 1\n");
    assert_eq!(edit("foo: {}\nother: 1\n", "del(.foo)"), "other: 1\n");
    // A path shape that can't address a deletable node (field of a
    // sequence) is a silent no-op.
    assert_eq!(edit("xs:\n  - 1\n", "del(.xs.name)"), "xs:\n  - 1\n");
}

#[test]
fn source_slice_index_iterate_and_comment_steps() {
    let doc = parse(SAMPLE).unwrap();
    let slice = |p: &str| doc.source_slice(parse_expr(p).unwrap().as_path().unwrap());
    // A specific (and negative) index selects one element's exact bytes.
    assert_eq!(slice(".web.ports[0]"), vec!["80"]);
    assert_eq!(slice(".web.ports[-1]"), vec!["443"]);
    // Iterating a mapping yields one slice per value (a scalar is its exact
    // bytes (the inline comment is trivia outside the scalar's span)).
    assert_eq!(slice(".web[]"), vec!["nginx:1.25", "- 80\n- 443", "3"]);
    // Iterating a scalar, or a trailing comment step, resolves nothing.
    assert_eq!(slice(".web.image[]"), Vec::<String>::new());
    assert_eq!(slice(".web.image.#"), Vec::<String>::new());
}

// --- comments: error paths, delete edges, extraction, emit -------------

#[test]
fn comment_edit_error_paths() {
    let cerr = |src: &str, expr: &str| {
        let mut d = parse(src).unwrap();
        edikt_core::apply_comment_mutation(&mut d, &parse_expr(expr).unwrap())
            .unwrap_err()
            .to_string()
    };
    // Document-level (`.#`) banner and foot editing.
    let with_banner = {
        let mut d = parse("a: 1\n").unwrap();
        edikt_core::apply_comment_mutation(&mut d, &parse_expr(".# = \"banner\"").unwrap())
            .unwrap();
        d.to_source()
    };
    assert_eq!(with_banner, "# banner\n\na: 1\n");
    assert_eq!(
        edikt_core::eval_with_comments(
            &parse_expr(".#").unwrap(),
            &parse(&with_banner).unwrap().to_commented().unwrap()
        )
        .unwrap(),
        vec![Value::Str("banner".into())]
    );
    let with_foot = {
        let mut d = parse("a: 1\n").unwrap();
        edikt_core::apply_comment_mutation(&mut d, &parse_expr(".#.foot = \"eof\"").unwrap())
            .unwrap();
        d.to_source()
    };
    assert_eq!(with_foot, "a: 1\n# eof\n");
    assert!(cerr("a: 1\n", ".#.inline = \"x\"").contains("no inline comment"));
    // A field comment whose container isn't a mapping.
    assert!(cerr("a: 1\n", ".a.b.# = \"x\"").contains("not a mapping key"));
    // An index comment whose container isn't a sequence.
    assert!(
        cerr("a:\n  x: 1\n", ".a[0].# = \"x\"").contains("not a sequence element"),
        "container-not-sequence"
    );
    // A sequence index out of range.
    assert!(cerr("ports:\n  - 80\n", ".ports[5].# = \"x\"").contains("out of range"));
    // A comment on an iterate step (neither a key nor an element).
    assert!(
        cerr("ports:\n  - 80\n", ".ports[].# = \"x\"")
            .contains("mapping keys or sequence elements")
    );
    // A comment path that doesn't resolve through an intermediate.
    assert!(cerr("a: 1\n", ".a.b.c.# = \"x\"").contains("does not resolve to a node"));
}

#[test]
fn comment_delete_edge_paths() {
    // Deleting a comment on a missing path is a silent no-op.
    assert_eq!(cedit("a: 1\n", "del(.nope.#)"), "a: 1\n");
    // Deleting an inline comment keeps the value; result re-parses clean.
    assert_eq!(
        cedit(
            "web:\n  image: nginx  # pinned\n",
            "del(.web.image.#.inline)"
        ),
        "web:\n  image: nginx\n"
    );
    // Deleting a comment on a flow-collection element is a no-op (no own
    // line to drop a comment from).
    assert_eq!(
        cedit("flags: [ssl, verify]\n", "del(.flags[0].#)"),
        "flags: [ssl, verify]\n"
    );
}

#[test]
fn comment_inline_set_preserves_crlf() {
    // Setting an inline comment on a CRLF line keeps the `\r` with the tail.
    assert_eq!(
        cedit("a: 1\r\nb: 2\r\n", ".a.#.inline = \"note\""),
        "a: 1  # note\r\nb: 2\r\n"
    );
}

#[test]
fn comment_set_descends_through_sequence_index() {
    // The comment target's parent path runs through a sequence index.
    assert_eq!(
        cedit(
            "items:\n  - name: web\n    port: 80\n",
            ".items[0].name.# = \"note\""
        ),
        "items:\n  # note\n  - name: web\n    port: 80\n"
    );
}

#[test]
fn scalar_root_comments_extract_and_emit() {
    // A bare-scalar document carries its head/inline on the scalar itself.
    let c = parse("# lead\n42  # yep\n")
        .unwrap()
        .to_commented()
        .unwrap();
    assert_eq!(c.comments.head, vec!["lead"]);
    assert_eq!(c.comments.inline.as_deref(), Some("yep"));
    assert_eq!(c.to_value(), Value::Int(42));
    // ...and they re-emit around the scalar.
    let (out, _) = emit_commented(&c).unwrap();
    assert_eq!(out, "# lead\n42 # yep\n");
}

#[test]
fn document_foot_emits() {
    let c = parse("a: 1\n# the end\n").unwrap().to_commented().unwrap();
    assert_eq!(c.comments.foot, vec!["the end"]);
    let (out, _) = emit_commented(&c).unwrap();
    assert_eq!(out, "a: 1\n# the end\n");
}

#[test]
fn commented_resolves_merge_keys() {
    let src = "base: &b\n  a: 1\n  b: 2\nprod:\n  <<: *b\n  b: 3\n";
    let c = parse(src).unwrap().to_commented().unwrap();
    // The commented projection matches the value projection (`<<` resolved).
    assert_eq!(c.to_value(), parse(src).unwrap().to_value());
    let edikt_core::CommentedNode::Object(top) = &c.node else {
        panic!("expected object");
    };
    let (_, prod) = top.iter().find(|(k, _)| k == "prod").unwrap();
    let edikt_core::CommentedNode::Object(pentries) = &prod.node else {
        panic!("expected mapping");
    };
    // `a` is merged in (no physical `a` under prod); `b` is the override.
    assert!(pentries.iter().any(|(k, _)| k == "a"));
    assert_eq!(
        pentries
            .iter()
            .find(|(k, _)| k == "b")
            .map(|(_, v)| v.to_value()),
        Some(Value::Int(3))
    );
}

#[test]
fn commented_emit_places_item_inline_and_head() {
    // A scalar item's inline stays on its line; an own-line comment above a
    // later item becomes that item's head.
    let src = "ports:\n  - 80 # http\n  # note\n  - 443\n";
    let c = parse(src).unwrap().to_commented().unwrap();
    let (out, _) = emit_commented(&c).unwrap();
    assert_eq!(out, "ports:\n- 80 # http\n# note\n- 443\n");
}

#[test]
fn commented_emit_places_nested_foot_and_container_item_inline() {
    use edikt_core::{Commented, CommentedNode, Comments};
    // A foot comment on a mapping entry's value lands after that entry.
    let entry_with_foot = {
        let mut cc = Commented::scalar(Value::Int(1));
        cc.comments.foot = vec!["after a".into()];
        cc
    };
    let c = Commented {
        comments: Comments::default(),
        node: CommentedNode::Object(vec![
            ("a".into(), entry_with_foot),
            ("b".into(), Commented::scalar(Value::Int(2))),
        ]),
    };
    let (out, _) = emit_commented(&c).unwrap();
    assert_eq!(out, "a: 1\n# after a\nb: 2\n");

    // A foot on a scalar sequence item lands after that item.
    let item0 = {
        let mut cc = Commented::scalar(Value::Int(1));
        cc.comments.foot = vec!["mid".into()];
        cc
    };
    let seq = Commented {
        comments: Comments::default(),
        node: CommentedNode::Array(vec![item0, Commented::scalar(Value::Int(2))]),
    };
    let c2 = Commented {
        comments: Comments::default(),
        node: CommentedNode::Object(vec![("xs".into(), seq)]),
    };
    let (out2, _) = emit_commented(&c2).unwrap();
    assert_eq!(out2, "xs:\n- 1\n# mid\n- 2\n");

    // An inline on a *container* sequence item has no own line to trail, so
    // it joins the head above the item.
    let obj_item = {
        let mut cc = Commented {
            comments: Comments::default(),
            node: CommentedNode::Object(vec![(
                "name".into(),
                Commented::scalar(Value::Str("web".into())),
            )]),
        };
        cc.comments.inline = Some("primary".into());
        cc
    };
    let c3 = Commented {
        comments: Comments::default(),
        node: CommentedNode::Object(vec![(
            "servers".into(),
            Commented {
                comments: Comments::default(),
                node: CommentedNode::Array(vec![obj_item]),
            },
        )]),
    };
    let (out3, _) = emit_commented(&c3).unwrap();
    assert_eq!(out3, "servers:\n# primary\n- name: web\n");
}

#[test]
fn commented_emit_places_container_key_inline() {
    // An inline comment on a key whose value opens on the next line hangs
    // after the key (the plan's non-same-line branch).
    let src = "web: # svc\n  image: nginx\n";
    let c = parse(src).unwrap().to_commented().unwrap();
    let (out, _) = emit_commented(&c).unwrap();
    assert_eq!(out, "web: # svc\n  image: nginx\n");
}
