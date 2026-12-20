use edikt_ini::{Document, Value, parse, parse_expr};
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

fn safe_val() -> impl Strategy<Value = String> {
    "[a-zA-Z0-9_\\-]{1,12}"
}

proptest! {
    #![proptest_config(cfg())]

    #[test]
    fn valid_ini_round_trips_byte_identically(
        bom in bom(),
        eol in eol(),
        sec in ident(),
        k1 in ident(),
        k2 in ident(),
        v1 in safe_val(),
        v2 in safe_val(),
        comment in safe_val(),
    ) {
        prop_assume!(k1 != k2);
        let src = format!(
            "{bom}; {comment}{eol}[{sec}]{eol}{k1} = {v1} ; inline{eol}{k2} = {v2}{eol}"
        );
        let doc = parse(&src).expect("valid ini");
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
        old_v in safe_val(),
        new_v in safe_val(),
        keep in safe_val(),
        comment in safe_val(),
    ) {
        let src = format!(
            "; {comment}{eol}[app]{eol}target = {old_v} ; inline{eol}keep = {keep}{eol}"
        );
        let mut doc = parse(&src).expect("valid ini");
        let expr = parse_expr(&format!(".app.target = \"{new_v}\"")).unwrap();
        doc.apply(&expr).unwrap();
        let out = doc.to_source();
        prop_assert!(out.contains(&format!("; {comment}")), "comment lost: {out}");
        prop_assert!(out.contains("; inline"), "inline lost: {out}");
        prop_assert!(out.contains(&format!("keep = {keep}")), "sibling lost: {out}");
        prop_assert_eq!(
            parse(&out).unwrap().to_value(),
            Value::Object(vec![(
                "app".into(),
                Value::Object(vec![
                    ("target".into(), Value::Str(new_v)),
                    ("keep".into(), Value::Str(keep)),
                ]),
            )])
        );
    }
}
