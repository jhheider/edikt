use edikt_jsonc::{Document, Value, parse, parse_expr};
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
    fn valid_jsonc_round_trips_byte_identically(
        bom in bom(),
        eol in eol(),
        k1 in ident(),
        k2 in ident().prop_filter("distinct", |k| k != "target"),
        s in safe_str(),
        n in -1000i64..1000,
        trailing in any::<bool>(),
        comment in safe_str(),
    ) {
        prop_assume!(k1 != k2 && k1 != "target");
        let comma = if trailing { "," } else { "" };
        let src = format!(
            "{bom}{{{eol}  // {comment}{eol}  \"{k1}\": \"{s}\",{eol}  \"{k2}\": {n}{comma}{eol}}}{eol}"
        );
        let doc = parse(&src).expect("valid jsonc");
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
            "{{{eol}  // {comment}{eol}  \"target\": {old_n},{eol}  \"keep\": \"{keep}\"{eol}}}{eol}"
        );
        let mut doc = parse(&src).expect("valid jsonc");
        let expr = parse_expr(&format!(".target = {new_n}")).unwrap();
        doc.apply(&expr).unwrap();
        let out = doc.to_source();
        prop_assert!(out.contains(&format!("// {comment}")), "comment lost: {out}");
        prop_assert!(out.contains(&format!("\"keep\": \"{keep}\"")), "sibling lost: {out}");
        let back = parse(&out).unwrap().to_value();
        prop_assert_eq!(
            edikt_jsonc::parse(&out).unwrap().value_at(&[edikt_jsonc::Step::Field("target".into())]),
            Some(Value::Int(new_n))
        );
        prop_assert_eq!(
            back,
            Value::Object(vec![
                ("target".into(), Value::Int(new_n)),
                ("keep".into(), Value::Str(keep)),
            ])
        );
    }
}
