use super::*;
use edikt_core::eval;
use edikt_core::parse as parse_expr;

const SAMPLE: &str = "; app config\nglobal = 1\n\n[server]\nhost = 0.0.0.0\nport=8080        ; inline text\n\n[logging]\nlevel = info\n";

fn q(src: &str, expr: &str) -> Vec<Value> {
    let v = parse(src).unwrap().to_value();
    eval(&parse_expr(expr).unwrap(), &v).unwrap()
}

fn edit_src(src: &str, expr: &str) -> String {
    let mut doc = parse(src).unwrap();
    apply(&mut doc, &parse_expr(expr).unwrap()).unwrap();
    doc.to_source()
}

fn cedit(src: &str, expr: &str) -> String {
    let mut doc = parse(src).unwrap();
    edikt_core::apply_comment_mutation(&mut doc, &parse_expr(expr).unwrap()).unwrap();
    doc.to_source()
}

/// Set `path` to `value`; on success, assert the written file parses and
/// reads back with exactly that value.
fn set_round_trip(src: &str, path: &[&str], value: &str) -> Result<(), String> {
    let steps: Vec<Step> = path.iter().map(|s| Step::Field((*s).into())).collect();
    let mut doc = parse(src).unwrap();
    doc.set(&steps, &Value::Str(value.into()))
        .map_err(|e| e.to_string())?;
    let out = doc.to_source();
    let back = parse(&out).unwrap_or_else(|e| panic!("{out:?} doesn't parse: {e}"));
    assert_eq!(
        back.value_at(&steps),
        Some(Value::Str(value.into())),
        "{path:?} = {value:?} wrote {out:?}"
    );
    Ok(())
}

#[test]
fn a_value_or_key_that_cannot_read_back_errors() {
    let src = "top = 1\n[s]\nk = v\n";
    // Values, on existing and new keys: an inline-comment `;`/`#`,
    // surrounding whitespace, a line break.
    for path in [
        &["top"][..],
        &["s", "k"],
        &["new"],
        &["s", "new"],
        &["t", "new"],
    ] {
        for bad in ["x ; y", "x # y", "#foo", ";foo", " x", "x ", "x\ny = evil"] {
            let err = set_round_trip(src, path, bad).unwrap_err();
            assert!(err.contains("INI can't hold the value"), "{bad:?}: {err}");
        }
    }
    // New keys that would read as a header or comment, end early, or trim.
    for bad in ["[x", ";x", "#x", "a=b", "a:b", " a", "a ", "a\nb"] {
        let err = set_round_trip(src, &[bad], "v").unwrap_err();
        assert!(err.contains("INI can't hold the key"), "{bad:?}: {err}");
        let err = set_round_trip(src, &["s", bad], "v").unwrap_err();
        assert!(err.contains("INI can't hold the key"), "{bad:?}: {err}");
    }
    for bad in ["a]b", "a\nb"] {
        let err = set_round_trip(src, &[bad, "k"], "v").unwrap_err();
        assert!(err.contains("section name"), "{bad:?}: {err}");
    }
    // A refused edit leaves the document untouched.
    let mut doc = parse(src).unwrap();
    assert!(
        doc.set(&[Step::Field("top".into())], &Value::Str("x ; y".into()))
            .is_err()
    );
    assert_eq!(doc.to_source(), src);
    // What INI can hold still writes, and reads back as itself.
    for (path, value) in [
        (&["top"][..], "a;b"),
        (&["top"], "a#b"),
        (&["top"], "x = y"),
        (&["top"], "\"quoted\""),
        (&["s", "k"], ""),
        (&["s", "a b"], "v"),
        (&["t u", "k"], "v"),
    ] {
        set_round_trip(src, path, value).unwrap();
    }
}

#[test]
fn inserted_lines_take_the_files_crlf() {
    let src = "[s]\r\na = 1\r\n";
    assert_eq!(edit_src(src, ".s.b = 2"), "[s]\r\na = 1\r\nb = 2\r\n");
    assert_eq!(
        edit_src(src, ".t.b = 2"),
        "[s]\r\na = 1\r\n\r\n[t]\r\nb = 2\r\n"
    );
    assert_eq!(cedit(src, ".s.a.# = \"n\""), "[s]\r\n; n\r\na = 1\r\n");
    // Terminating an unterminated last line uses the file's ending too.
    assert_eq!(
        edit_src("[s]\r\na = 1", ".s.b = 2"),
        "[s]\r\na = 1\r\nb = 2\r\n"
    );
}

#[test]
fn a_foot_comment_below_an_unterminated_last_line_gets_its_own_line() {
    // Used to glue on: `k = v; x`, which reads back as the value `v; x`.
    let out = cedit("k = v", ".k.#.foot = \"x\"");
    assert_eq!(out, "k = v\n; x");
    assert_eq!(q(&out, ".k"), vec![Value::Str("v".into())]);
}

#[test]
fn a_bom_is_not_part_of_the_first_key() {
    // `.a` used to miss (the key read as "\u{FEFF}a"), and `.a = 2`
    // appended a duplicate.
    let src = "\u{FEFF}a = 1\n[s]\nk = v\n";
    assert_eq!(q(src, ".a"), vec![Value::Str("1".into())]);
    assert_eq!(parse(src).unwrap().to_source(), src);
    assert_eq!(edit_src(src, ".a = 2"), "\u{FEFF}a = 2\n[s]\nk = v\n");
    assert_eq!(
        edit_src(src, ".b = 3"),
        "\u{FEFF}a = 1\nb = 3\n[s]\nk = v\n"
    );
}

#[test]
fn comment_mutation_entry_and_header() {
    // Head above an entry.
    assert_eq!(
        cedit(
            "[server]\nhost = x\nport = 8080\n",
            ".server.port.# = \"listen\""
        ),
        "[server]\nhost = x\n; listen\nport = 8080\n"
    );
    // Inline on an entry.
    assert_eq!(
        cedit("[s]\nport = 8080\n", ".s.port.#.inline = \"the port\""),
        "[s]\nport = 8080  ; the port\n"
    );
    // Head above a section header.
    assert_eq!(
        cedit("[server]\nhost = x\n", ".server.# = \"web\""),
        "; web\n[server]\nhost = x\n"
    );
    // Replace an existing inline.
    assert_eq!(
        cedit("port = 8080  ; old\n", ".port.#.inline = \"new\""),
        "port = 8080  ; new\n"
    );
    // Delete an inline.
    assert_eq!(
        cedit("port = 8080  ; drop\n", "del(.port.#.inline)"),
        "port = 8080\n"
    );
}

#[test]
fn roundtrips_byte_identically() {
    for src in [
        SAMPLE,
        "",
        "key=value",
        "[only-section]\n",
        "  indented = yes  \n; trailing comment\n",
        "a:1\nb : 2\n",
    ] {
        assert_eq!(parse(src).unwrap().to_source(), src, "round-trip: {src:?}");
    }
}

#[test]
fn projects_sections_and_preamble() {
    assert_eq!(q(SAMPLE, ".global"), vec![Value::Str("1".into())]);
    assert_eq!(
        q(SAMPLE, ".server.host"),
        vec![Value::Str("0.0.0.0".into())]
    );
    assert_eq!(q(SAMPLE, ".server.port"), vec![Value::Str("8080".into())]);
    assert_eq!(q(SAMPLE, ".logging.level"), vec![Value::Str("info".into())]);
    assert_eq!(
        q(SAMPLE, ".server | keys"),
        vec![Value::Array(vec![
            Value::Str("host".into()),
            Value::Str("port".into()),
        ])]
    );
}

#[test]
fn set_preserves_key_and_spacing() {
    // `port=8080` has no spaces around `=`; the edit keeps that.
    let out = edit_src(SAMPLE, r#".server.port = "9090""#);
    assert!(out.contains("port=9090"), "got: {out}");
    assert!(out.contains("host = 0.0.0.0"));
    assert!(out.contains("; app config"));
}

#[test]
fn set_preamble_and_spaced_entry() {
    assert!(edit_src(SAMPLE, ".global = 2").contains("global = 2"));
    assert!(edit_src(SAMPLE, r#".server.host = "127.0.0.1""#).contains("host = 127.0.0.1"));
}

#[test]
fn del_removes_the_line_only() {
    let out = edit_src(SAMPLE, "del(.server.host)");
    assert!(!out.contains("host = 0.0.0.0"));
    assert!(out.contains("port=8080"));
    assert!(out.contains("[server]"));
    assert!(out.contains("[logging]"));
}

#[test]
fn del_entries_in_pipeline() {
    assert_eq!(
        edit_src(
            "[server]\nhost = 0.0.0.0\nport=8080\n",
            "del(.server.host) | del(.server.port)"
        ),
        "[server]\n"
    );
}

#[test]
fn update_and_add_assign_strings() {
    assert!(edit_src(SAMPLE, ".logging.level |= ascii_upcase").contains("level = INFO"));
    assert!(edit_src(SAMPLE, r#".logging.level += "!""#).contains("level = info!"));
}

#[test]
fn cannot_store_array() {
    let mut doc = parse(SAMPLE).unwrap();
    assert!(apply(&mut doc, &parse_expr(".global = [1, 2]").unwrap()).is_err());
}

#[test]
fn malformed_line_errors() {
    assert!(parse("this is not ini\n").is_err());
}

#[test]
fn iterate_mutation_errors_are_honest() {
    // `[]` in a mutation path is the array family this flat format lacks.
    // A value that exists gives the precise type error (matching the
    // query side), not a misleading "path not found".
    assert!(
        edit_err("[s]\na=1\n", ".s.a[] |= . * 2").contains("cannot iterate over string"),
        "scalar iterate"
    );
    assert!(
        edit_err("[s]\na=1\n", ".s.a[] += 1").contains("cannot iterate over string"),
        "nested scalar iterate"
    );
    // A section iterate can't fan out either; say so clearly.
    assert!(
        edit_err("[s]\na=1\n", ".s[] |= . * 2").contains("not supported for INI"),
        "section iterate"
    );
    // Plain `=` already messages the path shape.
    assert!(
        edit_err("[s]\na=1\n", ".s[] = 5").contains("INI paths are `.key` or `.section.key`"),
        "assign shape"
    );
    // A missing iterate target stays a miss (no error), not a lie.
    assert!(
        edit_err("[s]\na=1\n", ".nope[] |= . * 2").contains("not supported for INI"),
        "absent target"
    );
}

#[test]
fn creates_new_key_in_existing_section() {
    let src = "[server]\nhost = x\n\n[logging]\nlevel = info\n";
    assert_eq!(
        edit_src(src, r#".server.port = "8080""#),
        "[server]\nhost = x\nport = 8080\n\n[logging]\nlevel = info\n"
    );
}

#[test]
fn creates_new_section_and_preamble_key() {
    assert_eq!(
        edit_src("[server]\nhost = x\n", r#".db.url = "pg""#),
        "[server]\nhost = x\n\n[db]\nurl = pg\n"
    );
    // preamble key added before the first section, keeping the leading comment
    let out = edit_src(SAMPLE, ".added = 1");
    assert!(out.contains("; app config"));
    assert!(out.contains("added = 1"));
    assert!(parse(&out).is_ok());
}

#[test]
fn roundtrips_every_fixture() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ini");
    let mut count = 0;
    for entry in std::fs::read_dir(&dir).expect("fixtures/ini directory") {
        let path = entry.unwrap().path();
        if !matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("ini" | "service" | "desktop" | "conf")
        ) {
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
    assert!(count >= 3, "expected several ini fixtures, found {count}");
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
    // `; app config` precedes the preamble key `global`.
    assert_eq!(top[0].0, "global");
    assert_eq!(top[0].1.comments.head, vec!["app config"]);
    // `port=8080        ; inline text`: the entry's inline comment.
    let edikt_core::CommentedNode::Object(server) = &top[1].1.node else {
        panic!("expected section object");
    };
    assert_eq!(server[1].0, "port");
    assert_eq!(server[1].1.comments.inline.as_deref(), Some("inline text"));
}

#[test]
fn section_head_and_trailing_foot() {
    let src = "; before server\n[server]  ; svc\nhost = x\n; done\n";
    let c = parse(src).unwrap().to_commented().unwrap();
    let edikt_core::CommentedNode::Object(top) = &c.node else {
        panic!("expected object");
    };
    assert_eq!(top[0].1.comments.head, vec!["before server"]);
    assert_eq!(top[0].1.comments.inline.as_deref(), Some("svc"));
    let edikt_core::CommentedNode::Object(server) = &top[0].1.node else {
        panic!("expected section object");
    };
    assert_eq!(server[0].1.comments.foot, vec!["done"]);
}

#[test]
fn commented_emit_places_all_kinds() {
    let c = parse(SAMPLE).unwrap().to_commented().unwrap();
    let (out, warnings) = emit_commented(&c).unwrap();
    assert!(warnings.is_empty());
    assert_eq!(
        out,
        "; app config\nglobal = 1\n\n[server]\nhost = 0.0.0.0\nport = 8080  ; inline text\n\n[logging]\nlevel = info\n"
    );
    // The emitted INI re-parses with the same comments and values.
    let again = parse(&out).unwrap().to_commented().unwrap();
    assert_eq!(again, c);
}

#[test]
fn plain_emit_matches_comment_free_output() {
    let v = parse(SAMPLE).unwrap().to_value();
    let (out, warnings) = emit(&v).unwrap();
    assert!(warnings.is_empty());
    assert_eq!(
        out,
        "global = 1\n\n[server]\nhost = 0.0.0.0\nport = 8080\n\n[logging]\nlevel = info\n"
    );
}

#[test]
fn fixture_edit_preserves_inline_comment() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ini");
    let src = std::fs::read_to_string(dir.join("app.ini")).unwrap();
    let out = edit_src(&src, r#".server.port = "9090""#);
    assert!(
        out.contains("port = 9090          ; the listen port"),
        "got: {out}"
    );
    assert!(out.contains("; Application configuration"));
}

// --- edit paths: piped mutations, bad paths, del arity, insert edges ---

fn edit_err(src: &str, expr: &str) -> String {
    let mut doc = parse(src).unwrap();
    apply(&mut doc, &parse_expr(expr).unwrap())
        .unwrap_err()
        .to_string()
}

#[test]
fn piped_mutations_apply_in_order() {
    // Two assignments joined by `|` both land.
    let out = edit_src(SAMPLE, r#".global = 2 | .server.host = "127.0.0.1""#);
    assert!(out.contains("global = 2"), "got: {out}");
    assert!(out.contains("host = 127.0.0.1"), "got: {out}");
}

#[test]
fn del_requires_exactly_one_path() {
    // `;`-separated args make two arguments; `del` takes exactly one.
    assert!(edit_err(SAMPLE, "del(.a; .b)").contains("del(...) takes one path argument"));
}

#[test]
fn non_mutation_expr_is_rejected_by_apply() {
    assert!(
        edit_err(SAMPLE, ".server.host")
            .contains("expected an assignment (`path = value`) or `del(path)`")
    );
}

#[test]
fn three_step_path_is_not_a_valid_ini_target() {
    assert!(edit_err(SAMPLE, r#".a.b.c = "x""#).contains("INI paths are `.key` or `.section.key`"));
}

#[test]
fn cannot_store_object() {
    assert!(edit_err(SAMPLE, ".global = {}").contains("cannot store an array or object"));
    // A section that doesn't exist has nothing to diff against.
    assert!(edit_err(SAMPLE, ".nope = {a: \"1\"}").contains("cannot store an array or object"));
}

#[test]
fn an_object_over_a_section_is_set_key_by_key() {
    // #117: the section's other lines, comments and spacing stay put.
    assert_eq!(
        edit_src(
            SAMPLE,
            r#".server = {host: "0.0.0.0", port: "9090", tls: "on"}"#
        ),
        SAMPLE
            .replace("port=8080 ", "port=9090 ")
            .replace("; inline text\n", "; inline text\ntls = on\n")
    );
    assert_eq!(
        edit_src(SAMPLE, ".server |= del(.host)"),
        SAMPLE.replace("host = 0.0.0.0\n", "")
    );
    assert_eq!(edit_src(SAMPLE, ".server = .server"), SAMPLE);
    // Each key still goes through INI's quoting refusals.
    assert!(edit_err(SAMPLE, r#".server = {port: " 1"}"#).contains("whitespace"));
}

#[test]
fn insert_into_source_without_trailing_newline() {
    // A new key in an existing section: the missing final newline is supplied
    // before the inserted line.
    assert_eq!(
        edit_src("[server]\nhost = x", r#".server.port = "8080""#),
        "[server]\nhost = x\nport = 8080\n"
    );
    // A new section appended at EOF, likewise terminating the last line first.
    assert_eq!(
        edit_src("[server]\nhost = x", r#".db.url = "pg""#),
        "[server]\nhost = x\n\n[db]\nurl = pg\n"
    );
}

#[test]
fn insert_goes_after_the_sections_content() {
    // After the section's last content line (a comment counts), before
    // the blank lines that separate it from the next section.
    assert_eq!(
        edit_src("x = 0\n; tail\n\n[s]\na = 1\n", ".y = 2"),
        "x = 0\n; tail\ny = 2\n\n[s]\na = 1\n"
    );
    // An empty preamble takes the new key at the very top.
    assert_eq!(
        edit_src("[s]\na = 1\n", ".top = 1"),
        "top = 1\n[s]\na = 1\n"
    );
    // A header-only section takes it right under the header.
    assert_eq!(edit_src("[s]\n\n[t]\n", ".s.a = 1"), "[s]\na = 1\n\n[t]\n");
}

#[test]
fn document_trait_surface() {
    // `features()` reports the static capability set.
    assert_eq!(Document::features(&parse("k = v\n").unwrap()), FEATURES);
    // `has_comments()`: false without any comment token, true with one.
    assert!(!Document::has_comments(&parse("k = v\n").unwrap()));
    assert!(Document::has_comments(&parse("; c\nk = v\n").unwrap()));
    // `syntax()` exposes the tree root.
    assert_eq!(parse("k = v\n").unwrap().syntax().kind(), Sk::Root);
    // The trait `apply` routes to the format-preserving edit path.
    let mut doc = parse("[s]\nk = v\n").unwrap();
    let d: &mut dyn Document = &mut doc;
    d.apply(&parse_expr(r#".s.k = "z""#).unwrap()).unwrap();
    assert!(d.to_source().contains("k = z"));
}

// --- comment edits: headers, deletes, error paths ----------------------

fn cedit_err(src: &str, expr: &str) -> String {
    let mut doc = parse(src).unwrap();
    edikt_core::apply_comment_mutation(&mut doc, &parse_expr(expr).unwrap())
        .unwrap_err()
        .to_string()
}

#[test]
fn inline_comment_on_section_header() {
    // Set an inline on a `[section]` header: it has no Value node, so the
    // comment hangs off the `]`.
    assert_eq!(
        cedit("[server]\nhost = x\n", r#".server.#.inline = "svc""#),
        "[server]  ; svc\nhost = x\n"
    );
    // Delete it again.
    assert_eq!(
        cedit("[server]  ; svc\nhost = x\n", "del(.server.#.inline)"),
        "[server]\nhost = x\n"
    );
}

#[test]
fn delete_head_and_foot_comments() {
    // A head block above a preamble entry.
    assert_eq!(cedit("; note\nkey = v\n", "del(.key.#)"), "key = v\n");
    // A foot block below an entry.
    assert_eq!(cedit("key = v\n; foot\n", "del(.key.#.foot)"), "key = v\n");
}

#[test]
fn delete_comment_on_missing_target_is_a_noop() {
    assert_eq!(cedit("key = v\n", "del(.missing.#)"), "key = v\n");
}

#[test]
fn document_level_comment_edit_sets_replaces_and_deletes_banner() {
    let added = cedit("key = v\n", r#".# = "banner""#);
    assert_eq!(added, "; banner\n\nkey = v\n");
    let doc = parse(&added).unwrap();
    let c = doc.to_commented().unwrap();
    assert_eq!(
        edikt_core::eval_with_comments(&parse_expr(".#").unwrap(), &c).unwrap(),
        vec![Value::Str("banner".into())]
    );
    assert_eq!(cedit(&added, r#".# = "updated""#), "; updated\n\nkey = v\n");
    assert_eq!(cedit(&added, "del(.#)"), "key = v\n");
    assert_eq!(cedit("key = v\n", r#".#.foot = "eof""#), "key = v\n; eof\n");
    assert!(cedit_err("key = v\n", r#".#.inline = "x""#).contains("no inline comment"));
}

#[test]
fn deep_comment_path_is_rejected() {
    assert!(
        cedit_err("key = v\n", r#".a.b.c.# = "x""#)
            .contains("INI comment paths are `.key`, `.section`, or `.section.key`")
    );
}

#[test]
fn emit_commented_rejects_non_object_root() {
    let c = edikt_core::Commented::from_value(&Value::Str("x".into()));
    let err = emit_commented(&c).unwrap_err().to_string();
    assert!(
        err.contains("INI output requires a top-level object"),
        "got: {err}"
    );
}

#[test]
fn emit_refuses_what_the_file_could_not_read_back() {
    let s = |v: &str| Value::Str(v.to_string());
    let obj = |entries: Vec<(&str, Value)>| {
        Value::Object(
            entries
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
        )
    };
    // Each of these used to emit a line that parses as something else.
    for (value, why) in [
        (obj(vec![("a", s("x\ny"))]), "line break"),
        (obj(vec![("a", s("x ; y"))]), "inline comment"),
        (obj(vec![("a", s(" x"))]), "whitespace"),
        (obj(vec![("a=b", s("1"))]), "`=` or `:`"),
        (obj(vec![("[a", s("1"))]), "section header"),
        (obj(vec![("sec", obj(vec![("k:x", s("1"))]))]), "`=` or `:`"),
        (
            obj(vec![("a]b", obj(vec![("k", s("1"))]))]),
            "close the header",
        ),
    ] {
        let err = emit(&value).unwrap_err().to_string();
        assert!(err.contains(why), "{value:?}: got {err}");
        assert!(err.contains("no quoting"), "{value:?}: got {err}");
    }
    // What reads back as itself still emits.
    assert_eq!(emit(&obj(vec![("a", s("x;y"))])).unwrap().0, "a = x;y\n");
}

#[test]
fn emit_commented_places_banners_headers_feet_and_flattens() {
    use edikt_core::{Commented, CommentedNode, Comments};
    // A document banner + foot, a preamble entry with a foot, and a section
    // carrying head/inline/foot around a nested object (which flattens).
    let tree = Commented {
        comments: Comments {
            head: vec!["banner line".into()],
            inline: None,
            foot: vec!["trailing note".into()],
        },
        node: CommentedNode::Object(vec![
            (
                "g".into(),
                Commented {
                    comments: Comments {
                        head: Vec::new(),
                        inline: None,
                        foot: vec!["after g".into()],
                    },
                    node: CommentedNode::Scalar(Value::Str("1".into())),
                },
            ),
            (
                "server".into(),
                Commented {
                    comments: Comments {
                        head: vec!["about server".into()],
                        inline: Some("svc".into()),
                        foot: vec!["done server".into()],
                    },
                    node: CommentedNode::Object(vec![
                        ("host".into(), Commented::scalar(Value::Str("x".into()))),
                        (
                            "tls".into(),
                            Commented {
                                comments: Comments::default(),
                                node: CommentedNode::Object(vec![(
                                    "enabled".into(),
                                    Commented::scalar(Value::Str("true".into())),
                                )]),
                            },
                        ),
                    ]),
                },
            ),
        ]),
    };
    let (out, warnings) = emit_commented(&tree).unwrap();
    assert_eq!(
        out,
        "; banner line\ng = 1\n; after g\n\n; about server\n[server]  ; svc\nhost = x\ntls.enabled = true\n; done server\n; trailing note\n"
    );
    assert_eq!(
        warnings,
        vec!["nested/array values were flattened to dotted keys".to_string()]
    );
}

// --- parser edges: CRLF terminators, unclosed headers ------------------

#[test]
fn crlf_lines_round_trip_and_read() {
    let src = "a = 1\r\nb = 2\r\n";
    assert_eq!(parse(src).unwrap().to_source(), src);
    assert_eq!(q(src, ".a"), vec![Value::Str("1".into())]);
}

#[test]
fn unclosed_header_is_flagged_but_bare_bracket_round_trips() {
    // `[` with content but no `]` is an error line (parse fails, exit 2).
    assert!(parse("[unclosed\n").is_err());
    // A bare `[` (nothing after the bracket) is losslessly preserved.
    assert_eq!(parse("[\n").unwrap().to_source(), "[\n");
}

#[test]
fn syntax_kind_raw_round_trips() {
    use rowan::Language;
    for k in [
        Sk::Ws,
        Sk::Newline,
        Sk::Comment,
        Sk::Open,
        Sk::Close,
        Sk::Name,
        Sk::Key,
        Sk::Sep,
        Sk::ValStr,
        Sk::Error,
        Sk::Value,
        Sk::Entry,
        Sk::Header,
        Sk::Section,
        Sk::Root,
    ] {
        let raw = crate::syntax::IniLang::kind_to_raw(k);
        assert_eq!(crate::syntax::IniLang::kind_from_raw(raw), k);
    }
}

// --- real-world INI dialects & style-preserving insert -----------------

#[test]
fn gitconfig_subsection_edit_and_tab_indented_insert() {
    let src = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ini/gitconfig.ini"),
    )
    .unwrap();
    let out = edit_src(
        &src,
        r#"."remote \"origin\"".url = "git@github.com:example/repo.git""#,
    );
    assert!(
        out.contains("\turl = git@github.com:example/repo.git\n"),
        "{out}"
    );
    assert!(out.contains("\tfetch = +refs/heads/*:refs/remotes/origin/*\n"));

    // Inserting into [core] inherits its tab indent and ` = ` separator.
    let added = edit_src(&src, r#".core.autocrlf = "input""#);
    assert!(added.contains("\tautocrlf = input\n"), "{added}");
}

#[test]
fn systemd_unit_keeps_no_space_sep_and_repeated_keys() {
    let src = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ini/systemd.service"),
    )
    .unwrap();
    let out = edit_src(&src, r#".Service.Restart = "always""#);
    assert!(out.contains("Restart=always\n"), "{out}");
    assert!(out.contains("Environment=FOO=bar\nEnvironment=BAZ=qux\n"));
    assert!(out.contains("ExecStart=\nExecStart=/usr/bin/example --serve\n"));

    // Inserting into [Service] inherits `=` (no spaces).
    let added = edit_src(&src, r#".Service.User = "daemon""#);
    assert!(added.contains("User=daemon\n"), "{added}");
}

#[test]
fn desktop_entry_preserves_semicolons_and_localized_keys() {
    let src = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ini/desktop.desktop"),
    )
    .unwrap();
    assert_eq!(
        q(&src, r#"."Desktop Entry".Categories"#),
        vec![Value::Str("Utility;TextEditor;".into())]
    );
    let out = edit_src(&src, r#"."Desktop Entry"."Name[fr]" = "Éditeur Edikt""#);
    assert!(out.contains("Name[fr]=Éditeur Edikt\n"), "{out}");
    assert!(out.contains("Categories=Utility;TextEditor;\n"));
}

#[test]
fn wireguard_base64_equals_in_values_survive() {
    let src = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ini/wg0.conf"),
    )
    .unwrap();
    assert_eq!(
        q(&src, ".Interface.PrivateKey"),
        vec![Value::Str(
            "cGFzc3dvcmQtaXMtbm90LWEtcmVhbC1rZXktMTIzNDU==".into()
        )]
    );
    let out = edit_src(&src, r#".Peer.Endpoint = "vpn2.example.com:51820""#);
    assert!(out.contains("Endpoint = vpn2.example.com:51820\n"), "{out}");
    assert!(out.contains("PrivateKey = cGFzc3dvcmQtaXMtbm90LWEtcmVhbC1rZXktMTIzNDU==\n"));
}
