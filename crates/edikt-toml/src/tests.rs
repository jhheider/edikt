use super::*;
use edikt_core::eval;
use edikt_core::parse as parse_expr;

const SAMPLE: &str = "# package\n[package]\nname = \"edikt\"\nversion = \"0.1.0\"   # semver\n\n[dependencies]\nrowan = \"0.16\"\n";

fn q(src: &str, expr: &str) -> Vec<Value> {
    eval(&parse_expr(expr).unwrap(), &parse(src).unwrap().to_value()).unwrap()
}

fn edit_src(src: &str, expr: &str) -> String {
    let mut doc = parse(src).unwrap();
    apply(&mut doc, &parse_expr(expr).unwrap()).unwrap();
    doc.to_source()
}

/// Apply a comment mutation through the Document write methods.
fn cedit(src: &str, expr: &str) -> String {
    let mut doc = parse(src).unwrap();
    edikt_core::apply_comment_mutation(&mut doc, &parse_expr(expr).unwrap()).unwrap();
    doc.to_source()
}

#[test]
fn value_editing_paths() {
    // += and |= arithmetic; a pipe of edits; del - the apply arms.
    assert!(edit_src("n = 1\n", ".n += 4").contains("n = 5"));
    assert!(edit_src("n = 10\n", ".n |= . / 2").contains("n = 5"));
    assert_eq!(
        edit_src("a = 1\nb = 2\n", ".a = 9 | .b = 8"),
        "a = 9\nb = 8\n"
    );
    assert!(!edit_src("a = 1\nb = 2\n", "del(.a)").contains("a ="));
    // Setting an array and a nested object (inline table).
    assert!(edit_src("xs = []\n", ".xs = [1, 2, 3]").contains("xs = [1, 2, 3]"));
    let obj = edit_src("t = 0\n", r#".t = {"x": 1, "y": true}"#);
    assert!(
        obj.contains("x = 1") && obj.contains("y = true"),
        "got: {obj}"
    );
}

#[test]
fn null_value_is_rejected() {
    // TOML has no null; setting one is a clean error, not a panic.
    let mut doc = parse("a = 1\n").unwrap();
    let err = apply(&mut doc, &parse_expr(".a = null").unwrap())
        .unwrap_err()
        .to_string();
    assert!(err.contains("null"), "got: {err}");
}

#[test]
fn emit_shapes_tables_and_arrays() {
    // A top-level scalar stays a key; a nested object becomes a `[table]`;
    // an array of objects emits as an inline array of tables (and round-trips).
    let value = Value::Object(vec![
        ("name".into(), Value::Str("edikt".into())),
        (
            "server".into(),
            Value::Object(vec![("port".into(), Value::Int(8080))]),
        ),
        (
            "bin".into(),
            Value::Array(vec![
                Value::Object(vec![("name".into(), Value::Str("a".into()))]),
                Value::Object(vec![("name".into(), Value::Str("b".into()))]),
            ]),
        ),
    ]);
    let (out, warnings) = emit(&value).unwrap();
    assert!(warnings.is_empty());
    assert!(out.contains("name = \"edikt\""));
    assert!(
        out.contains("[server]") && out.contains("port = 8080"),
        "got: {out}"
    );
    assert!(out.contains("bin = [{"), "got: {out}");
    // Re-reading yields the same value.
    assert_eq!(parse(&out).unwrap().to_value(), value);
    // A non-object top level can't be a TOML document.
    assert!(emit(&Value::Int(1)).is_err());
}

#[test]
fn comment_mutation_set_edit_delete() {
    // Set a head comment above a value; surrounding bytes untouched.
    assert_eq!(
        cedit(
            "# banner\n[a]\nx = 1  # inline x\ny = 2\n",
            ".a.y.# = \"note\""
        ),
        "# banner\n[a]\nx = 1  # inline x\n# note\ny = 2\n"
    );
    // Set an inline comment on a value.
    assert_eq!(
        cedit("[s]\nport = 8080\n", ".s.port.#.inline = \"listen\""),
        "[s]\nport = 8080 # listen\n"
    );
    // Set a head comment on a table header.
    assert_eq!(
        cedit("[a]\nx = 1\n", ".a.# = \"the a table\""),
        "# the a table\n[a]\nx = 1\n"
    );
    // Edit an existing comment via `|=`, then read it back.
    let edited = cedit("# old\nk = 1\n", ".k.# |= ascii_upcase");
    assert_eq!(edited, "# OLD\nk = 1\n");
    // Delete a comment, keeping the value and layout.
    assert_eq!(cedit("# drop\nk = 1\n", "del(.k.#)"), "k = 1\n");
}

#[test]
fn comment_wraps_to_the_envelope() {
    // Longest line is short, so head wraps at the 80 floor.
    let long = "this is a fairly long explanatory comment that should wrap to the file width envelope and not run off forever";
    let out = cedit("k = 1\n", &format!(".k.# = \"{long}\""));
    for line in out.lines().filter(|l| l.starts_with("# ")) {
        assert!(line.chars().count() <= 80, "line too wide: {line:?}");
    }
    // And it re-reads (unwrapped) as the same text.
    let commented = parse(&out).unwrap().to_commented().unwrap();
    let path = parse_expr(".k.#").unwrap();
    assert_eq!(
        commented.resolve_comment(path.as_path().unwrap()),
        vec![Value::Str(long.into())]
    );
}

#[test]
fn roundtrips_byte_identically() {
    for src in [SAMPLE, "", "a = 1\n", "[t]\nx = true\n[t.nested]\ny = 2\n"] {
        assert_eq!(parse(src).unwrap().to_source(), src, "round-trip: {src:?}");
    }
}

#[test]
fn projects_tables_and_scalars() {
    assert_eq!(q(SAMPLE, ".package.name"), vec![Value::Str("edikt".into())]);
    assert_eq!(
        q(SAMPLE, ".package.version"),
        vec![Value::Str("0.1.0".into())]
    );
    assert_eq!(
        q(SAMPLE, ".dependencies.rowan"),
        vec![Value::Str("0.16".into())]
    );
}

#[test]
fn set_preserves_layout_and_comments() {
    let out = edit_src(SAMPLE, r#".package.version = "0.2.0""#);
    assert!(out.contains("version = \"0.2.0\"   # semver"), "got: {out}");
    assert!(out.contains("# package"));
    assert!(out.contains("name = \"edikt\""));
}

#[test]
fn typed_scalars_and_update() {
    let src = "[server]\nport = 8080\ndebug = false\n";
    assert_eq!(
        q(src, ".server.port"),
        vec![Value::Int(8080)],
        "TOML integers stay typed"
    );
    assert!(edit_src(src, ".server.port |= . + 1").contains("port = 8081"));
    assert!(edit_src(src, ".server.debug = true").contains("debug = true"));
}

#[test]
fn set_creates_missing_parent_tables() {
    // The whole reason: `.features.x = [...]` on a Cargo.toml with no
    // `[features]` section should create it, jq-style, not error.
    let out = edit_src(SAMPLE, r#".features.subscripts = ["dep:bar"]"#);
    assert!(out.contains("[features]"), "got:\n{out}");
    assert!(out.contains("subscripts = [\"dep:bar\"]"), "got:\n{out}");
    // Untouched regions survive byte-for-byte, comments included.
    assert!(out.starts_with("# package\n[package]\nname = \"edikt\""));
    assert!(out.contains("version = \"0.1.0\"   # semver"));
}

#[test]
fn vivified_table_follows_dotted_siblings() {
    // A Cargo.toml `[package]` written with dotted keys gains a dotted
    // line beside them, not a `[package.rust-version]` sub-table.
    let src = "[package]\nname = \"x\"\nedition.workspace = true\n\n[dependencies]\nfoo = \"1\"\n";
    assert_eq!(
        edit_src(src, r#".package."rust-version".workspace = true"#),
        "[package]\nname = \"x\"\nedition.workspace = true\nrust-version.workspace = true\n\n[dependencies]\nfoo = \"1\"\n"
    );
    // Deeper creates stay dotted all the way down, under or beside one.
    assert!(edit_src(src, ".package.a.b.c = 1").contains("\na.b.c = 1\n"));
    assert!(edit_src(src, ".package.edition.x.y = 1").contains("\nedition.x.y = 1\n"));
    // No dotted precedent in that table: today's `[a.b]` header.
    assert!(edit_src(src, ".dependencies.bar.v = 1").ends_with("\n[dependencies.bar]\nv = 1\n"));
}

#[test]
fn object_over_scalar_follows_dotted_siblings() {
    // jhheider/edikt#120: `version = "0.1.0"` given `{workspace: true}`
    // becomes `version.workspace = true` at its own position, in the form
    // its dotted siblings use, not an inline table.
    let src = "[package]\nname = \"x\"\nversion = \"0.1.0\"\nedition.workspace = true\n";
    assert_eq!(
        edit_src(src, ".package.version = {workspace: true}"),
        "[package]\nname = \"x\"\nversion.workspace = true\nedition.workspace = true\n"
    );
    // The old value's decor (spacing, an inline comment) carries to the line.
    let commented = "[package]\nversion = \"0.1.0\"   # semver\nedition.workspace = true\n";
    assert_eq!(
        edit_src(commented, ".package.version = {workspace: true}"),
        "[package]\nversion.workspace = true   # semver\nedition.workspace = true\n"
    );
    // No dotted precedent in that table: today's inline table stays.
    let plain = "[package]\nname = \"x\"\nversion = \"0.1.0\"\n";
    assert_eq!(
        edit_src(plain, ".package.version = {workspace: true}"),
        "[package]\nname = \"x\"\nversion = { workspace = true }\n"
    );
    // The comments above the key survive: the head opens the new first line
    // (a dotted parent key's own decor is never printed), the inline comment
    // rides the value.
    let headed = "[package]\n# pin\nversion = \"0.1.0\" # old\nedition.workspace = true\n";
    assert_eq!(
        edit_src(headed, ".package.version = {workspace: true}"),
        "[package]\n# pin\nversion.workspace = true # old\nedition.workspace = true\n"
    );
    // Several keys: both lines at the old value's position, the head on the
    // first of them, the inline comment after the last.
    assert_eq!(
        edit_src(headed, ".package.version = {workspace: true, x: 1}"),
        "[package]\n# pin\nversion.workspace = true\nversion.x = 1 # old\nedition.workspace = true\n"
    );
    // Nested objects stay dotted all the way down.
    assert_eq!(
        edit_src(src, ".package.version = {workspace: {optional: true}}"),
        "[package]\nname = \"x\"\nversion.workspace.optional = true\nedition.workspace = true\n"
    );
    // An empty object keeps the inline table: a dotted table with no
    // `key = value` line would write nothing (the key would vanish).
    assert_eq!(
        edit_src(src, ".package.version = {}"),
        "[package]\nname = \"x\"\nversion = {}\nedition.workspace = true\n"
    );
    // An array is a non-table value too.
    assert_eq!(
        edit_src(
            "version = [\"a\"]\nedition.workspace = true\n",
            ".version = {workspace: true}"
        ),
        "version.workspace = true\nedition.workspace = true\n"
    );
    // A missing key is not an overwrite: it takes the inline table.
    assert_eq!(
        edit_src(src, ".package.rust-version = {workspace: true}"),
        "[package]\nname = \"x\"\nversion = \"0.1.0\"\nedition.workspace = true\nrust-version = { workspace = true }\n"
    );
    // An array of tables is not a scalar: `.bin = {…}` keeps today's inline
    // table instead of respelling `[[bin]]`'s key as dotted.
    assert_eq!(
        edit_src("a.b = 1\n[[bin]]\nname = \"x\"\n", ".bin = {x: 1}"),
        "a.b = 1\nbin = { x = 1 }\n"
    );
    // Inside an already-dotted table the same carry applies: the head opens
    // the rewritten line there.
    assert_eq!(
        edit_src("# n\na.b = 1\n", ".a.b = {x: 1}"),
        "# n\na.b.x = 1\n"
    );
}

#[test]
fn set_deep_vivify_keeps_intermediates_implicit() {
    // `.a.b.c = 1` emits only `[a.b]`, no empty `[a]` header.
    assert_eq!(edit_src("x = 1\n", ".a.b.c = 1"), "x = 1\n\n[a.b]\nc = 1\n");
}

#[test]
fn set_vivifies_inside_inline_tables() {
    // A missing parent under an inline table becomes an inline table
    // (toml_edit converts the inserted table), keeping the line valid.
    let out = edit_src(
        "deps = { serde = { version = \"1\" } }\n",
        ".deps.serde.features.x = 1",
    );
    assert!(out.contains("features = { x = 1 }"), "got:\n{out}");
}

#[test]
fn set_through_scalar_still_errors() {
    assert_eq!(edit_err("a = 1\n", ".a.b = 2"), "`a` is not a table");
}

#[test]
fn del_and_new_key() {
    assert!(!edit_src(SAMPLE, "del(.dependencies.rowan)").contains("rowan"));
    // new key in an existing table
    assert!(edit_src(SAMPLE, r#".package.edition = "2024""#).contains("edition = \"2024\""));
}

#[test]
fn del_iterate_fans_out() {
    // `del(.a[])` empties an inline array or table (jq).
    assert_eq!(edit_src("xs = [1, 2, 3]\n", "del(.xs[])"), "xs = []\n");
    assert_eq!(edit_src("[t]\na = 1\nb = 2\n", "del(.t[])"), "[t]\n");
    // An array-of-tables: `del(.bin[])` removes every `[[bin]]` block.
    assert_eq!(
        edit_src(
            "[[bin]]\nname = \"a\"\n[[bin]]\nname = \"b\"\n",
            "del(.bin[])"
        ),
        ""
    );
    // Missing target is a no-op.
    assert_eq!(edit_src("xs = [1]\n", "del(.nope[])"), "xs = [1]\n");
}

#[test]
fn a_collection_over_a_collection_keeps_what_it_keeps() {
    // #117: a shorter array deletes just the missing items.
    let src = "k = [\n  1, # one\n  2, # two\n  3,\n]\n";
    let want = "k = [\n  1, # one\n  3,\n]\n";
    assert_eq!(edit_src(src, ".k = [1, 3]"), want);
    assert_eq!(edit_src(src, ".k |= [.[0], .[2]]"), want);
    assert_eq!(
        edit_src(src, ".k = [1, 3, 4]"),
        "k = [\n  1, # one\n  3,\n  4,\n]\n"
    );
    // Duplicates: the first ones stay.
    assert_eq!(
        edit_src("k = [\n  1, # a\n  1, # b\n  2,\n]\n", ".k = [1, 2]"),
        "k = [\n  1, # a\n  2,\n]\n"
    );
    // A reorder is one inline replacement, as before.
    assert_eq!(edit_src(src, ".k = [3, 2, 1]"), "k = [3, 2, 1]\n");
    // Inline tables and arrays of tables diff too.
    assert_eq!(
        edit_src("t = { a = 1, b = 2 } # t\n", ".t = {a: 1}"),
        "t = { a = 1 } # t\n"
    );
    assert_eq!(
        edit_src(
            "[[bin]]\nname = \"a\" # a\n[[bin]]\nname = \"b\"\n[[bin]]\nname = \"c\" # c\n",
            ".bin = [{name: \"a\"}, {name: \"c\"}]"
        ),
        "[[bin]]\nname = \"a\" # a\n[[bin]]\nname = \"c\" # c\n"
    );
    // A nested table's arrays diff inside the table's key-by-key update.
    assert_eq!(
        edit_src(
            "[t]\nk = [\n  1, # one\n  2,\n]\nx = 1 # x\n",
            ".t = {k: [1], x: 1}"
        ),
        "[t]\nk = [\n  1, # one\n]\nx = 1 # x\n"
    );
    // CRLF lines go whole.
    assert_eq!(
        edit_src("k = [\r\n  1, # one\r\n  2,\r\n]\r\n", ".k = [1]"),
        "k = [\r\n  1, # one\r\n]\r\n"
    );
}

#[test]
fn del_of_an_inline_tables_last_key_keeps_the_space_before_the_brace() {
    let src = "t = { a = 1, b = 2 } # t\n";
    assert_eq!(edit_src(src, "del(.t.b)"), "t = { a = 1 } # t\n");
    assert_eq!(edit_src(src, "del(.t.a)"), "t = { b = 2 } # t\n");
    assert_eq!(
        edit_src("a = [{ x = 1, y = 2 }]\n", "del(.a[0].y)"),
        "a = [{ x = 1 }]\n"
    );
    // A standard table's last key keeps its own line's comment to itself.
    assert_eq!(
        edit_src("[t]\na = 1\nb = 2 # two\n", "del(.t.b)"),
        "[t]\na = 1\n"
    );
}

#[test]
fn del_of_an_array_item_keeps_its_neighbours_layout() {
    // One item per line: the item's line goes with the comment beside it;
    // the comments beside the others, and one above it, stay put (#117).
    let src = "k = [\n  1, # one\n  # about two\n  2, # two\n  3, # three\n]\n";
    assert_eq!(
        edit_src(src, "del(.k[0])"),
        "k = [\n  # about two\n  2, # two\n  3, # three\n]\n"
    );
    assert_eq!(
        edit_src(src, "del(.k[1])"),
        "k = [\n  1, # one\n  # about two\n  3, # three\n]\n"
    );
    assert_eq!(
        edit_src(src, "del(.k[2])"),
        "k = [\n  1, # one\n  # about two\n  2, # two\n]\n"
    );
    // Without a trailing comma, the last item's line goes and `]` stays put.
    assert_eq!(
        edit_src("k = [\n  1, # one\n  2 # two\n]\n", "del(.k[1])"),
        "k = [\n  1 # one\n]\n"
    );
    // CRLF lines go whole too.
    assert_eq!(
        edit_src("k = [\r\n  1, # one\r\n  2, # two\r\n]\r\n", "del(.k[0])"),
        "k = [\r\n  2, # two\r\n]\r\n"
    );
    // Inline: the item goes with one separator.
    assert_eq!(edit_src("k = [1, 2, 3]\n", "del(.k[0])"), "k = [2, 3]\n");
    assert_eq!(edit_src("k = [1, 2, 3]\n", "del(.k[1])"), "k = [1, 3]\n");
    assert_eq!(edit_src("k = [1, 2, 3 ]\n", "del(.k[2])"), "k = [1, 2 ]\n");
    // Two on a line: the separator after the item goes, the line break stays.
    assert_eq!(
        edit_src("k = [\n  1, 2,\n  3,\n]\n", "del(.k[1])"),
        "k = [\n  1,\n  3,\n]\n"
    );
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
    // `# package` precedes the [package] header.
    assert_eq!(top[0].0, "package");
    assert_eq!(top[0].1.comments.head, vec!["package"]);
    let edikt_core::CommentedNode::Object(pkg) = &top[0].1.node else {
        panic!("expected table object");
    };
    // `version = "0.1.0"   # semver`: the entry's inline comment.
    assert_eq!(pkg[1].0, "version");
    assert_eq!(pkg[1].1.comments.inline.as_deref(), Some("semver"));
}

#[test]
fn extracts_array_element_and_trailing_comments() {
    let src = "xs = [\n  1, # one\n  # about two\n  2,\n]\n# trailing\n";
    let c = parse(src).unwrap().to_commented().unwrap();
    let edikt_core::CommentedNode::Object(top) = &c.node else {
        panic!("expected object");
    };
    let edikt_core::CommentedNode::Array(items) = &top[0].1.node else {
        panic!("expected array");
    };
    assert_eq!(items[0].comments.inline.as_deref(), Some("one"));
    assert_eq!(items[1].comments.head, vec!["about two"]);
    // Document-trailing comments land as the deepest last entry's foot.
    assert_eq!(items[1].comments.foot, vec!["trailing"]);
}

#[test]
fn commented_emit_places_all_kinds() {
    let c = parse(SAMPLE).unwrap().to_commented().unwrap();
    let (out, warnings) = emit_commented(&c).unwrap();
    assert!(warnings.is_empty());
    assert!(out.contains("# package\n[package]"), "got: {out}");
    assert!(out.contains("version = \"0.1.0\" # semver"), "got: {out}");
    // The emitted TOML re-parses with the same comments and values.
    let again = parse(&out).unwrap().to_commented().unwrap();
    assert_eq!(again, c);
}

#[test]
fn commented_emit_multiline_array_round_trips() {
    let src = "xs = [\n  1, # one\n  # about two\n  2,\n]\n";
    let c = parse(src).unwrap().to_commented().unwrap();
    let (out, warnings) = emit_commented(&c).unwrap();
    assert!(warnings.is_empty(), "got: {warnings:?}");
    let again = parse(&out).unwrap().to_commented().unwrap();
    assert_eq!(again, c, "emitted:\n{out}");
}

#[test]
fn plain_emit_matches_commented_emit_without_comments() {
    for src in [SAMPLE, "a = 1\nb = 2\n\n[t]\nx = true\n"] {
        let v = parse(src).unwrap().to_value();
        let (plain, _) = emit(&v).unwrap();
        let (commented, _) = emit_commented(&edikt_core::Commented::from_value(&v)).unwrap();
        assert_eq!(plain, commented, "the two emitters must agree: {src:?}");
    }
}

#[test]
fn roundtrips_every_fixture() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/toml");
    let mut count = 0;
    for entry in std::fs::read_dir(&dir).expect("fixtures/toml directory") {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("toml") {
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
    assert!(count >= 2, "expected toml fixtures, found {count}");
}

#[test]
fn crlf_survives_edits_and_new_lines_match_it() {
    // toml_edit writes every `\r` away; any edit used to turn the whole
    // file LF.
    let src = "a = 1\r\nb = [\r\n  1,\r\n]\r\n";
    assert_eq!(parse(src).unwrap().to_source(), src);
    assert_eq!(edit_src(src, ".a = 2"), "a = 2\r\nb = [\r\n  1,\r\n]\r\n");
    assert_eq!(
        edit_src(src, ".t.x = 1"),
        "a = 1\r\nb = [\r\n  1,\r\n]\r\n\r\n[t]\r\nx = 1\r\n"
    );
    assert_eq!(
        cedit(src, ".b.# = \"note\""),
        "a = 1\r\n# note\r\nb = [\r\n  1,\r\n]\r\n"
    );
}

#[test]
fn mixed_endings_survive_even_inside_multi_line_strings() {
    let src = "s = \"\"\"\r\nx\ny\r\n\"\"\"\nk = 1\r\n";
    assert_eq!(parse(src).unwrap().to_source(), src);
    assert_eq!(
        edit_src(src, ".k = 2"),
        "s = \"\"\"\r\nx\ny\r\n\"\"\"\nk = 2\r\n"
    );
    // The string's value is untouched by the ending bookkeeping.
    assert_eq!(q(src, ".s"), vec![Value::Str("x\ny\n".into())]);
}

#[test]
fn a_missing_final_newline_stays_missing() {
    assert_eq!(edit_src("a = 1", ".a = 2"), "a = 2");
    assert_eq!(edit_src("a = 1", ".b = 2"), "a = 1\nb = 2");
    assert_eq!(edit_src("a = 1\r\n# end", ".a = 2"), "a = 2\r\n# end");
    // An empty file gains a terminated line, as before.
    assert_eq!(edit_src("", ".a = 1"), "a = 1\n");
}

#[test]
fn a_bom_survives_edits() {
    let src = "\u{FEFF}a = 1\n";
    assert_eq!(parse(src).unwrap().to_source(), src);
    assert_eq!(q(src, ".a"), vec![Value::Int(1)]);
    assert_eq!(edit_src(src, ".a = 2"), "\u{FEFF}a = 2\n");
}

#[test]
fn fixture_edit_bumps_version_keeping_comment() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/toml");
    let src = std::fs::read_to_string(dir.join("config.toml")).unwrap();
    let out = edit_src(&src, r#".package.version = "0.2.0""#);
    assert!(
        out.contains("version = \"0.2.0\"          # bump on release"),
        "got: {out}"
    );
    assert!(out.contains("# Project configuration"));
}

// --- error helpers -----------------------------------------------------

/// Apply a value-editing expression, expecting failure; return the message.
fn edit_err(src: &str, expr: &str) -> String {
    let mut doc = parse(src).unwrap();
    apply(&mut doc, &parse_expr(expr).unwrap())
        .unwrap_err()
        .to_string()
}

/// Apply a comment mutation, expecting failure; return the message.
fn cedit_err(src: &str, expr: &str) -> String {
    let mut doc = parse(src).unwrap();
    edikt_core::apply_comment_mutation(&mut doc, &parse_expr(expr).unwrap())
        .unwrap_err()
        .to_string()
}

// --- edit.rs: apply arms + value_to_toml -------------------------------

#[test]
fn del_rejects_wrong_arity_and_non_mutations() {
    // del(...) with more than one argument is a clean error (args are
    // `;`-separated, jq-style).
    let e = edit_err("a = 1\nb = 2\n", "del(.a; .b)");
    assert_eq!(e, "del(...) takes one path argument");
    // A bare path (no assignment) is not a mutation.
    let e = edit_err("a = 1\n", ".a");
    assert_eq!(e, "expected an assignment (`path = value`) or `del(path)`");
}

#[test]
fn sets_a_float_value() {
    // value_to_toml's Float arm: setting a float keeps it a float scalar.
    let out = edit_src("pi = 0.0\n", ".pi = 3.5");
    assert_eq!(out, "pi = 3.5\n");
    assert_eq!(
        parse(&out).unwrap().to_value(),
        Value::Object(vec![("pi".into(), Value::Float(3.5))])
    );
}

// --- walking through an array index ------------------------------------

#[test]
fn sets_a_field_inside_an_array_of_tables() {
    // The whole point: edit one `[[bin]]` block without rewriting it. This
    // used to fail with "`bin` is not a table", because the walker only
    // accepted field steps and an array-of-tables is not table-like.
    assert_eq!(
        edit_src(
            "[[bin]]\nname = \"a\"\n\n[[bin]]\nname = \"b\"\n",
            r#".bin[1].name = "z""#
        ),
        "[[bin]]\nname = \"a\"\n\n[[bin]]\nname = \"z\"\n"
    );
}

#[test]
fn walking_an_index_leaves_every_other_byte_alone() {
    // The moat: comments, blank lines and the untouched sibling survive.
    let src = "# which binaries\n[[bin]]\nname = \"a\"  # the first\npath = \"x.rs\"\n\n[[bin]]\nname = \"b\"\n";
    assert_eq!(
        edit_src(src, r#".bin[0].path = "y.rs""#),
        "# which binaries\n[[bin]]\nname = \"a\"  # the first\npath = \"y.rs\"\n\n[[bin]]\nname = \"b\"\n"
    );
}

#[test]
fn an_index_walk_adds_a_key_and_nests() {
    // A key that is not there yet is created inside the element,
    assert_eq!(
        edit_src("[[bin]]\nname = \"a\"\n", r#".bin[0].path = "x.rs""#),
        "[[bin]]\nname = \"a\"\npath = \"x.rs\"\n"
    );
    // and an index may sit anywhere in the path, not only at the end.
    assert_eq!(
        edit_src("[[bin]]\nname = \"a\"\n", r#".bin[0].meta.tag = "x""#),
        "[[bin]]\nname = \"a\"\n\n[bin.meta]\ntag = \"x\"\n"
    );
}

#[test]
fn a_negative_index_counts_from_the_end() {
    assert_eq!(
        edit_src(
            "[[bin]]\nname = \"a\"\n\n[[bin]]\nname = \"b\"\n",
            r#".bin[-1].name = "z""#
        ),
        "[[bin]]\nname = \"a\"\n\n[[bin]]\nname = \"z\"\n"
    );
}

#[test]
fn an_index_walk_appends_at_len_and_refuses_past_it() {
    // Appending at `len` is what `.bin[len] = {..}` already does, so
    // walking through the same index is consistent rather than a new rule.
    assert_eq!(
        edit_src("[[bin]]\nname = \"a\"\n", r#".bin[1].name = "b""#),
        "[[bin]]\nname = \"a\"\n\n[[bin]]\nname = \"b\"\n"
    );
    assert_eq!(
        edit_err("[[bin]]\nname = \"a\"\n", r#".bin[4].name = "b""#),
        "array index 4 out of range (length 1); append with index 1"
    );
}

#[test]
fn an_index_walk_works_on_inline_tables_too() {
    assert_eq!(
        edit_src(
            "bin = [{ name = \"a\" }, { name = \"b\" }]\n",
            r#".bin[0].name = "z""#
        ),
        "bin = [{ name = \"z\" }, { name = \"b\" }]\n"
    );
    // An element that is not a table cannot be walked into.
    assert_eq!(
        edit_err("bin = [1, 2]\n", r#".bin[0].name = "z""#),
        "`bin[0]` is not a table"
    );
    // Neither can a key that is not an array at all.
    assert_eq!(
        edit_err("bin = 1\n", r#".bin[0].name = "z""#),
        "`bin` is not an array"
    );
}

#[test]
fn deleting_through_an_index_is_a_no_op_when_it_misses() {
    assert_eq!(
        edit_src("[[bin]]\nname = \"a\"\npath = \"x\"\n", "del(.bin[0].path)"),
        "[[bin]]\nname = \"a\"\n"
    );
    // Out of range, a missing key, and a non-array all stay no-ops, the
    // way every other delete does.
    for expr in ["del(.bin[9].name)", "del(.nope[0].name)"] {
        assert_eq!(
            edit_src("[[bin]]\nname = \"a\"\n", expr),
            "[[bin]]\nname = \"a\"\n"
        );
    }
}

// --- project.rs: typed scalar projection -------------------------------

#[test]
fn projects_float_and_datetime_scalars() {
    // Float stays typed.
    assert_eq!(q("rate = 2.5\n", ".rate"), vec![Value::Float(2.5)]);
    // A datetime projects to its string spelling (TOML has no datetime in
    // the Value model).
    assert_eq!(
        q("dt = 1979-05-27T07:32:00Z\n", ".dt"),
        vec![Value::Str("1979-05-27T07:32:00Z".into())]
    );
    // Item::None (never produced by parsing, but the projection is total).
    assert_eq!(project::item_to_value(&toml_edit::Item::None), Value::Null);
}

#[test]
fn projects_inline_table_and_array_of_tables() {
    // Inline table -> object, preserving key order.
    assert_eq!(
        q("pt = {x = 1, y = 2}\n", ".pt"),
        vec![Value::Object(vec![
            ("x".into(), Value::Int(1)),
            ("y".into(), Value::Int(2)),
        ])]
    );
    // Array-of-tables -> array of objects.
    let src = "[[bin]]\nname = \"a\"\n\n[[bin]]\nname = \"b\"\n";
    assert_eq!(
        q(src, ".bin"),
        vec![Value::Array(vec![
            Value::Object(vec![("name".into(), Value::Str("a".into()))]),
            Value::Object(vec![("name".into(), Value::Str("b".into()))]),
        ])]
    );
}

// --- lib.rs: set/delete path guards + Document trait -------------------

#[test]
fn set_and_del_path_guards() {
    // set: an index may sit anywhere in the path now (see the walk tests),
    // so this is only an error because `a` is a table rather than an array,
    // and the message says which.
    assert_eq!(
        edit_err("[a]\nx = 1\n", ".a[0].y = 5"),
        "`a` is not an array"
    );
    // set: the whole document is a table, and only ever set to one (#107).
    assert_eq!(
        edit_err("a = 1\n", ". = 5"),
        "a TOML document is a table, so `.` can only be set to an object (got number)"
    );
    assert_eq!(edit_src("a = 1 # c\n", ". |= ."), "a = 1 # c\n");
    assert_eq!(edit_src("a = 1 # c\n", r#". = {a: 1}"#), "a = 1 # c\n");
    // del: a parent step that cannot match is still a silent no-op, whether
    // that is a missing key or, as here, a key that is not an array.
    assert_eq!(edit_src("[a]\nx = 1\n", "del(.a[0].y)"), "[a]\nx = 1\n");
    // del: a missing intermediate table is a silent no-op.
    assert_eq!(edit_src("a = 1\n", "del(.nope.k)"), "a = 1\n");
    // del: the whole document (empty path) is a silent no-op.
    assert_eq!(edit_src("a = 1\n", "del(.)"), "a = 1\n");
}

#[test]
fn array_index_set_and_delete() {
    // Issue #59: array-index paths in set/delete, including array-of-tables.
    // Append a new [[bin]] block; the existing block is preserved.
    assert_eq!(
        edit_src("[[bin]]\nname = \"a\"\n", r#".bin[1] = {name: "b"}"#),
        "[[bin]]\nname = \"a\"\n\n[[bin]]\nname = \"b\"\n"
    );
    // Append onto a doc with no such array auto-vivifies the array-of-tables.
    assert_eq!(
        edit_src("x = 1\n", r#".bin[0] = {name: "first"}"#),
        "x = 1\n\n[[bin]]\nname = \"first\"\n"
    );
    // Replace an element in place; the sibling block is untouched.
    assert_eq!(
        edit_src(
            "[[bin]]\nname = \"a\"\n[[bin]]\nname = \"b\"\n",
            r#".bin[0] = {name: "z"}"#
        ),
        "[[bin]]\nname = \"z\"\n[[bin]]\nname = \"b\"\n"
    );
    // Inline arrays: append, replace, auto-vivify.
    assert_eq!(edit_src("xs = [1, 2]\n", ".xs[2] = 3"), "xs = [1, 2, 3]\n");
    assert_eq!(edit_src("xs = [1, 2]\n", ".xs[0] = 9"), "xs = [9, 2]\n");
    assert_eq!(
        edit_src("a = 1\n", r#".ys[0] = "v""#),
        "a = 1\nys = [\"v\"]\n"
    );
    // Negative index counts from the end (replace, delete).
    assert_eq!(
        edit_src("xs = [1, 2, 3]\n", ".xs[-1] = 9"),
        "xs = [1, 2, 9]\n"
    );
    assert_eq!(
        edit_src("xs = [1, 2, 3]\n", "del(.xs[-1])"),
        "xs = [1, 2]\n"
    );
    // Delete an array-of-tables element and an inline-array element.
    assert_eq!(
        edit_src(
            "[[bin]]\nname = \"a\"\n[[bin]]\nname = \"b\"\n",
            "del(.bin[0])"
        ),
        "[[bin]]\nname = \"b\"\n"
    );
    assert_eq!(edit_src("xs = [1, 2, 3]\n", "del(.xs[1])"), "xs = [1, 3]\n");
    // Out-of-range append errors; out-of-range delete is a jq-style no-op.
    assert!(edit_err("xs = [1]\n", ".xs[5] = 9").contains("out of range"));
    assert_eq!(edit_src("xs = [1]\n", "del(.xs[9])"), "xs = [1]\n");
    // A scalar can't be set at an array-of-tables index.
    assert!(edit_err("[[bin]]\nname = \"a\"\n", ".bin[1] = 5").contains("not an array"));
}

#[test]
fn iterate_assignment_maps_over_elements() {
    // `.a[] |= f` maps over elements; `.a[] += x` is per-element `. + x`;
    // `.a[] = x` sets every element.
    assert_eq!(
        edit_src("xs = [1, 2, 3]\n", ".xs[] |= . * 2"),
        "xs = [2, 4, 6]\n"
    );
    assert_eq!(edit_src("xs = [1, 2]\n", ".xs[] += 10"), "xs = [11, 12]\n");
    assert_eq!(edit_src("xs = [1, 2]\n", ".xs[] = 9"), "xs = [9, 9]\n");
    // An empty iterate is a no-op for update forms.
    assert_eq!(edit_src("xs = []\n", ".xs[] |= . + 1"), "xs = []\n");
    // Creating through `[]` is refused.
    assert!(
        edit_err("a = 1\n", ".xs[] = 1").contains("cannot create through `[]`"),
        "iterate create"
    );
}

#[test]
fn has_comments_ignores_a_hash_inside_strings() {
    // A `#` inside a string is data, not a comment (`--strict` used to
    // refuse converting these comment-free files).
    for src in [
        "tag = \"v #1\"\n",
        "tag = 'v #1'\n",
        "t = \"\"\"\nline #1\n\"\"\"\n",
        "[\"a #b\"]\nk = { x = \"y #z\" }\n",
        "xs = [\"#1\", \"#2\"]\n",
    ] {
        assert!(!parse(src).unwrap().has_comments(), "{src:?}");
    }
    // Every place a comment can live is still seen.
    for src in [
        "# banner\na = 1\n",
        "a = 1 # inline\n",
        "[t] # header\nb = 2\n",
        "[t]\n# head\nb = 2\n",
        "xs = [\n  1, # one\n  2,\n]\n",
        "xs = [\n  1,\n  # trailing\n]\n",
        "a = 1\n# foot\n",
        "[[aot]]\n# in aot\nk = 1\n",
    ] {
        assert!(parse(src).unwrap().has_comments(), "{src:?}");
    }
}

#[test]
fn document_trait_surface() {
    let mut doc = parse("a = 1\n").unwrap();
    let d: &mut dyn Document = &mut doc;
    assert_eq!(d.features(), FEATURES);
    assert!(!d.has_comments());
    assert_eq!(
        d.to_value(),
        Value::Object(vec![("a".into(), Value::Int(1))])
    );
    d.apply(&parse_expr(".a = 2").unwrap()).unwrap();
    assert_eq!(d.to_source(), "a = 2\n");
}

// --- comments.rs: write-back error paths -------------------------------

#[test]
fn comment_write_errors() {
    // Document-level inline comments don't exist.
    assert!(cedit_err("k = 1\n", ".#.inline = \"x\"").contains("no inline comment"));
    // An index steps only into an array of tables.
    assert_eq!(
        cedit_err("[a]\nx = 1\n", ".a[0].b.# = \"note\""),
        "`a` is not an array of tables; TOML comment paths index only `[[a]]` elements"
    );
    assert_eq!(
        cedit_err("a = [1]\n", ".a[0].# = \"note\""),
        "`a` is not an array of tables; TOML comment paths index only `[[a]]` elements"
    );
}

#[test]
fn doc_level_and_foot_comments_work() {
    let added = cedit("k = 1\n", r#".# = "banner""#);
    assert_eq!(added, "# banner\n\nk = 1\n");
    let c = parse(&added).unwrap().to_commented().unwrap();
    assert_eq!(
        edikt_core::eval_with_comments(&parse_expr(".#").unwrap(), &c).unwrap(),
        vec![Value::Str("banner".into())]
    );
    assert_eq!(cedit(&added, "del(.#)"), "k = 1\n");
    assert_eq!(cedit("k = 1\n", r#".#.foot = "eof""#), "k = 1\n# eof\n");
    // Node-level foot comment.
    let with_foot = cedit("a = 1\nb = 2\n", r#".a.#.foot = "after a""#);
    assert_eq!(with_foot, "a = 1\n# after a\nb = 2\n");
    assert_eq!(cedit(&with_foot, "del(.a.#.foot)"), "a = 1\nb = 2\n");
}

#[test]
fn comments_on_array_of_tables_elements() {
    // #113: these failed with "no table `items`", or claimed `.items[0].#`
    // was the document banner.
    let src = "[[items]]\nid = \"a\"\n\n[[items]]\n# old\nid = \"b\"\n";
    // A key inside an element: head (replacing the old one) and inline.
    assert_eq!(
        cedit(src, ".items[1].id.# = \"x\""),
        "[[items]]\nid = \"a\"\n\n[[items]]\n# x\nid = \"b\"\n"
    );
    assert_eq!(
        cedit(src, ".items[0].id.#.inline = \"y\""),
        "[[items]]\nid = \"a\" # y\n\n[[items]]\n# old\nid = \"b\"\n"
    );
    assert_eq!(
        cedit(src, "del(.items[1].id.#)"),
        "[[items]]\nid = \"a\"\n\n[[items]]\nid = \"b\"\n"
    );
    // The element itself: its `[[items]]` header, like a `[table]`'s.
    assert_eq!(
        cedit(src, ".items[0].#.inline = \"first\""),
        "[[items]] # first\nid = \"a\"\n\n[[items]]\n# old\nid = \"b\"\n"
    );
    assert_eq!(
        cedit(src, ".items[-1].# = \"second\""),
        "[[items]]\nid = \"a\"\n\n# second\n[[items]]\n# old\nid = \"b\"\n"
    );
    assert_eq!(
        cedit(
            "# one\n[[items]] # i\nid = \"a\"\n",
            "del(.items[0].#) | del(.items[0].#.inline)"
        ),
        "[[items]]\nid = \"a\"\n"
    );
    // Nested: an element's sub-table and a key under it.
    let nested = "[[items]]\nid = \"a\"\n[items.meta]\nk = 1\n";
    assert_eq!(
        cedit(nested, ".items[0].meta.k.# = \"k\""),
        "[[items]]\nid = \"a\"\n[items.meta]\n# k\nk = 1\n"
    );
    // The array as a whole has no header to hold a comment (writing into its
    // key used to produce `[[# x\nitems]]`), and an index must be in range.
    assert_eq!(
        cedit_err(src, ".items.# = \"x\""),
        "`items` is an array of tables, with no header of its own; comment one of its elements (`.items[0].#`)"
    );
    assert_eq!(
        cedit_err(src, ".items[5].# = \"x\""),
        "`items[5]` is out of range (length 2)"
    );
    // The foot slot works on array-of-tables headers too.
    assert_eq!(
        cedit(src, ".items[0].#.foot = \"after header\""),
        "[[items]]\n# after header\nid = \"a\"\n\n[[items]]\n# old\nid = \"b\"\n"
    );
}

#[test]
fn comments_on_an_inline_table_sit_on_its_line() {
    // These panicked: an inline table was taken for a `[table]`.
    assert_eq!(
        cedit("t = { a = 1 }\n", ".t.# = \"x\""),
        "# x\nt = { a = 1 }\n"
    );
    assert_eq!(
        cedit("t = { a = 1 }\n", ".t.#.inline = \"x\""),
        "t = { a = 1 } # x\n"
    );
}

#[test]
fn a_comment_on_a_headerless_table_is_written_or_refused() {
    // These exited 0 having written nothing: the comment went into decor
    // `toml_edit` never prints (a dotted or implicit table's own).
    let dotted = "x = 0\na.b = 1\na.c = 2\n";
    // A dotted table's head goes above its first line, as `.a.b.#` does,
    // and a delete clears it there.
    assert_eq!(
        cedit(dotted, ".a.# = \"note\""),
        "x = 0\n# note\na.b = 1\na.c = 2\n"
    );
    assert_eq!(
        cedit("x = 0\n# note\na.b = 1\na.c = 2\n", "del(.a.#)"),
        dotted
    );
    assert_eq!(
        cedit("[s]\nx = 0\na.b.c = 1\n", ".s.a.# = \"note\""),
        "[s]\nx = 0\n# note\na.b.c = 1\n"
    );
    // Its inline comment goes on its line when it has just one, and is
    // refused when it has several.
    assert_eq!(
        cedit("x = 0\na.b = 1\n", ".a.#.inline = \"note\""),
        "x = 0\na.b = 1 # note\n"
    );
    assert_eq!(cedit("a.b = 1 # note\n", "del(.a.#.inline)"), "a.b = 1\n");
    let several = "`.a` is a dotted table written over 2 lines, so an inline comment has no \
                   one line to go on; comment one of them (`.a.b.#.inline`)";
    assert_eq!(cedit_err(dotted, ".a.#.inline = \"note\""), several);
    assert_eq!(cedit_err(dotted, "del(.a.#.inline)"), several);
    // An implicit table has no line at all.
    let implicit = "`.a` has no line of its own (only the headers under it name it); \
                    comment one of those instead (`.a.b.#`)";
    for expr in [".a.# = \"note\"", ".a.#.inline = \"note\"", "del(.a.#)"] {
        assert_eq!(cedit_err("[a.b]\nk = 1\n", expr), implicit, "{expr}");
    }
    // Nor can a comment go inside an inline table: these wrote a line break
    // into one, or a `#` that swallowed its `}` (both invalid TOML).
    for expr in [".t.a.# = \"x\"", ".t.a.#.inline = \"x\""] {
        assert_eq!(
            cedit_err("t = { a = 1 }\n", expr),
            "`.t` is an inline table, which holds no comments (TOML keeps it on one line); \
             comment `.t` itself"
        );
    }
    // A `[table]` that also names sub-tables keeps its own header comment.
    assert_eq!(
        cedit("[a]\n[a.b]\nk = 1\n", ".a.# = \"note\""),
        "# note\n[a]\n[a.b]\nk = 1\n"
    );
}

// --- comments.rs: inline on tables, delete, blank-line preservation ----

#[test]
fn inline_comment_on_a_table_header() {
    // Set an inline comment on a `[table]` header (the is_table branch).
    assert_eq!(
        cedit("[a]\nx = 1\n", ".a.#.inline = \"the table\""),
        "[a] # the table\nx = 1\n"
    );
    // Deleting an inline comment clears just the suffix.
    assert_eq!(
        cedit("[s]\nport = 8080 # listen\n", "del(.s.port.#.inline)"),
        "[s]\nport = 8080\n"
    );
}

#[test]
fn head_comment_preserves_leading_blank_line() {
    // The blank line before the old comment survives the rewrite.
    assert_eq!(
        cedit("[t]\nx = 1\n\n# old\ny = 2\n", ".t.y.# = \"new\""),
        "[t]\nx = 1\n\n# new\ny = 2\n"
    );
}

#[test]
fn head_comment_on_a_plain_top_level_key() {
    // table_node attaches a plain key's own-line comment as its head.
    let c = parse("# hi\nk = 1\n").unwrap().to_commented().unwrap();
    let edikt_core::CommentedNode::Object(top) = &c.node else {
        panic!("expected object");
    };
    assert_eq!(top[0].0, "k");
    assert_eq!(top[0].1.comments.head, vec!["hi"]);
}

// --- comments.rs: array extraction edge cases --------------------------

#[test]
fn inline_array_element_prefixes() {
    // Inline `[1, 2, 3]` element prefixes have no newline (split_prefix's
    // no-newline arm); extraction yields no per-element comments.
    let c = parse("xs = [1, 2, 3]\n").unwrap().to_commented().unwrap();
    let edikt_core::CommentedNode::Object(top) = &c.node else {
        panic!("expected object");
    };
    let edikt_core::CommentedNode::Array(items) = &top[0].1.node else {
        panic!("expected array");
    };
    assert_eq!(items.len(), 3);
    assert!(
        items
            .iter()
            .all(|i| i.comments == edikt_core::Comments::default())
    );
}

#[test]
fn array_trailing_same_line_comment_is_last_elements_inline() {
    // A comment after the last element (before `]`) is that element's inline.
    let src = "xs = [\n  1,\n  2, # last\n]\n";
    let c = parse(src).unwrap().to_commented().unwrap();
    let edikt_core::CommentedNode::Object(top) = &c.node else {
        panic!("expected object");
    };
    let edikt_core::CommentedNode::Array(items) = &top[0].1.node else {
        panic!("expected array");
    };
    assert_eq!(items[1].comments.inline.as_deref(), Some("last"));
}

#[test]
fn empty_array_trailing_comment_is_array_foot() {
    // No elements: trailing comment lines become the array node's foot.
    let src = "xs = [\n  # nothing here\n]\n";
    let c = parse(src).unwrap().to_commented().unwrap();
    let edikt_core::CommentedNode::Object(top) = &c.node else {
        panic!("expected object");
    };
    assert_eq!(top[0].1.comments.foot, vec!["nothing here"]);
}

// --- comments.rs: commented emit constructed cases ---------------------

#[test]
fn emit_head_on_plain_key_and_document_foot() {
    use edikt_core::{Commented, CommentedNode, Comments};
    let c = Commented {
        comments: Comments {
            head: Vec::new(),
            inline: None,
            foot: vec!["bye".into()],
        },
        node: CommentedNode::Object(vec![(
            "k".into(),
            Commented {
                comments: Comments {
                    head: vec!["hi".into()],
                    inline: None,
                    foot: Vec::new(),
                },
                node: CommentedNode::Scalar(Value::Int(1)),
            },
        )]),
    };
    let (out, warnings) = emit_commented(&c).unwrap();
    assert!(warnings.is_empty(), "got: {warnings:?}");
    assert_eq!(out, "# hi\nk = 1\n# bye\n");
    // On re-read the document-trailing `# bye` lands as the last entry's
    // foot (the documented trailing-comment placement), not the doc root's.
    let again = parse(&out).unwrap().to_commented().unwrap();
    let edikt_core::CommentedNode::Object(top) = &again.node else {
        panic!("expected object");
    };
    assert_eq!(top[0].1.comments.head, vec!["hi"]);
    assert_eq!(top[0].1.comments.foot, vec!["bye"]);
}

#[test]
fn emit_inline_comment_on_a_table_header() {
    use edikt_core::{Commented, CommentedNode, Comments};
    let c = Commented {
        comments: Comments::default(),
        node: CommentedNode::Object(vec![(
            "t".into(),
            Commented {
                comments: Comments {
                    head: Vec::new(),
                    inline: Some("the table".into()),
                    foot: Vec::new(),
                },
                node: CommentedNode::Object(vec![("x".into(), Commented::scalar(Value::Int(1)))]),
            },
        )]),
    };
    let (out, warnings) = emit_commented(&c).unwrap();
    assert!(warnings.is_empty(), "got: {warnings:?}");
    assert_eq!(out, "[t] # the table\nx = 1\n");
    assert_eq!(parse(&out).unwrap().to_commented().unwrap(), c);
}

#[test]
fn emit_hoists_inline_table_comments_and_places_element_foot() {
    use edikt_core::{Commented, CommentedNode, Comments};
    // xs = [ {a=1 with inner head}, 2 with foot ].
    let c = Commented {
        comments: Comments::default(),
        node: CommentedNode::Object(vec![(
            "xs".into(),
            Commented {
                comments: Comments::default(),
                node: CommentedNode::Array(vec![
                    // Element 0: an object whose interior comment has no
                    // legal home inside an inline table -> hoisted, warned.
                    Commented {
                        comments: Comments::default(),
                        node: CommentedNode::Object(vec![(
                            "a".into(),
                            Commented {
                                comments: Comments {
                                    head: vec!["inner".into()],
                                    inline: None,
                                    foot: Vec::new(),
                                },
                                node: CommentedNode::Scalar(Value::Int(1)),
                            },
                        )]),
                    },
                    // Element 1: a scalar carrying only a foot comment
                    // (exercises the foot check + foot emit in the array).
                    Commented {
                        comments: Comments {
                            head: Vec::new(),
                            inline: None,
                            foot: vec!["after".into()],
                        },
                        node: CommentedNode::Scalar(Value::Int(2)),
                    },
                ]),
            },
        )]),
    };
    let (out, warnings) = emit_commented(&c).unwrap();
    assert_eq!(
        warnings,
        vec![
            "comments inside inline values were moved above their entry (TOML allows none there)"
                .to_string()
        ]
    );
    // The inner comment is hoisted above element 0; the foot follows element 1.
    assert_eq!(out, "xs = [\n  # inner\n  { a = 1 },\n  2,\n  # after\n]\n");
}

#[test]
fn commented_emit_rejects_non_object_root() {
    use edikt_core::Commented;
    let err = emit_commented(&Commented::scalar(Value::Int(1)))
        .unwrap_err()
        .to_string();
    assert_eq!(err, "TOML output requires a table (top-level object)");
}

#[test]
fn commented_extraction_of_inline_table_and_array_of_tables() {
    // Inline-table value: comments cannot live inside it, so the projected
    // node is a plain object with default comments (item_commented +
    // toml_value_commented's InlineTable arm).
    let c = parse("pt = {x = 1, y = 2}\n")
        .unwrap()
        .to_commented()
        .unwrap();
    let edikt_core::CommentedNode::Object(top) = &c.node else {
        panic!("expected object");
    };
    let edikt_core::CommentedNode::Object(inner) = &top[0].1.node else {
        panic!("expected inline-table object");
    };
    assert_eq!(inner.len(), 2);
    assert_eq!(inner[0].0, "x");
    assert_eq!(
        inner[1].1.node,
        edikt_core::CommentedNode::Scalar(Value::Int(2))
    );

    // Array-of-tables with a per-occurrence head comment (item_commented's
    // ArrayOfTables arm + decorated_table).
    let src = "# first\n[[bin]]\nname = \"a\"\n\n[[bin]]\nname = \"b\"\n";
    let c = parse(src).unwrap().to_commented().unwrap();
    let edikt_core::CommentedNode::Object(top) = &c.node else {
        panic!("expected object");
    };
    let edikt_core::CommentedNode::Array(occ) = &top[0].1.node else {
        panic!("expected array-of-tables");
    };
    assert_eq!(occ.len(), 2);
    assert_eq!(occ[0].comments.head, vec!["first"]);
}

#[test]
fn commented_emit_of_array_without_comments() {
    // build_value's Array arm with no comments (the any_comments == false
    // path): a plain inline array, emitted compactly.
    use edikt_core::Commented;
    let v = Value::Object(vec![(
        "xs".into(),
        Value::Array(vec![Value::Int(1), Value::Int(2), Value::Int(3)]),
    )]);
    let (out, warnings) = emit_commented(&Commented::from_value(&v)).unwrap();
    assert!(warnings.is_empty(), "got: {warnings:?}");
    assert_eq!(out, "xs = [1, 2, 3]\n");
}

#[test]
fn emit_hoists_comments_from_nested_array_and_object() {
    // collect_comments recurses into an inline table's nested array and
    // nested object; every buried comment hoists out, with one warning.
    use edikt_core::{Commented, CommentedNode, Comments};
    let commented_scalar = |head: &str, v: Value| Commented {
        comments: Comments {
            head: vec![head.to_string()],
            inline: None,
            foot: Vec::new(),
        },
        node: CommentedNode::Scalar(v),
    };
    let c = Commented {
        comments: Comments::default(),
        node: CommentedNode::Object(vec![(
            "xs".into(),
            Commented {
                comments: Comments::default(),
                node: CommentedNode::Array(vec![Commented {
                    comments: Comments::default(),
                    node: CommentedNode::Object(vec![
                        // a nested object (collect_comments Object arm)
                        (
                            "obj".into(),
                            Commented {
                                comments: Comments::default(),
                                node: CommentedNode::Object(vec![(
                                    "deep".into(),
                                    commented_scalar("deep note", Value::Int(1)),
                                )]),
                            },
                        ),
                        // a nested array (collect_comments Array arm)
                        (
                            "list".into(),
                            Commented {
                                comments: Comments::default(),
                                node: CommentedNode::Array(vec![commented_scalar(
                                    "list note",
                                    Value::Int(2),
                                )]),
                            },
                        ),
                    ]),
                }]),
            },
        )]),
    };
    let (out, warnings) = emit_commented(&c).unwrap();
    assert_eq!(
        warnings,
        vec![
            "comments inside inline values were moved above their entry (TOML allows none there)"
                .to_string()
        ]
    );
    // Both buried comments are hoisted above the single array element, in
    // document order, and the values survive.
    assert_eq!(
        out,
        "xs = [\n  # deep note\n  # list note\n  { obj = { deep = 1 }, list = [2] },\n]\n"
    );
}
