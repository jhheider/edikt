use edikt_toml::{Document, Value, parse, parse_expr};
use proptest::prelude::*;

fn cfg() -> ProptestConfig {
    ProptestConfig {
        cases: 64,
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

fn eol() -> impl Strategy<Value = &'static str> {
    prop_oneof![Just("\n"), Just("\r\n")]
}

fn bom() -> impl Strategy<Value = &'static str> {
    prop_oneof![Just(""), Just("\u{FEFF}")]
}

fn ident() -> impl Strategy<Value = String> {
    "[a-z][a-z0-9_]{0,8}"
}

fn safe_str() -> impl Strategy<Value = String> {
    "[a-zA-Z0-9 _\\-café]{0,16}"
}

proptest! {
    #![proptest_config(cfg())]

    #[test]
    fn valid_toml_round_trips_byte_identically(
        bom in bom(),
        eol in eol(),
        k1 in ident(),
        k2 in ident(),
        s in safe_str(),
        n in -1000i64..1000,
        comment in safe_str(),
    ) {
        prop_assume!(k1 != k2);
        let src = format!(
            "{bom}# {comment}{eol}{k1} = \"{s}\"  # note{eol}{k2} = {n}{eol}"
        );
        let doc = parse(&src).expect("valid toml");
        prop_assert_eq!(doc.to_source(), src);
    }

    #[test]
    fn arbitrary_input_never_panics_and_ok_round_trips(src in "\\PC{0,64}") {
        if let Ok(doc) = parse(&src) {
            prop_assert_eq!(doc.to_source(), src);
        }
    }

    #[test]
    fn surgical_edit_preserves_other_keys_and_comments(
        eol in eol(),
        old_n in -1000i64..1000,
        new_n in -1000i64..1000,
        keep in safe_str(),
        comment in safe_str(),
    ) {
        let src = format!(
            "# {comment}{eol}target = {old_n} # note{eol}keep = \"{keep}\"{eol}"
        );
        let mut doc = parse(&src).expect("valid toml");
        let expr = parse_expr(&format!(".target = {new_n}")).unwrap();
        doc.apply(&expr).unwrap();
        let out = doc.to_source();
        prop_assert!(out.contains(&format!("# {comment}")), "comment lost: {out}");
        prop_assert!(out.contains("# note"), "inline lost: {out}");
        prop_assert!(out.contains(&format!("keep = \"{keep}\"")), "sibling lost: {out}");
        prop_assert_eq!(
            parse(&out).unwrap().to_value(),
            Value::Object(vec![
                ("target".into(), Value::Int(new_n)),
                ("keep".into(), Value::Str(keep)),
            ])
        );
    }
}
