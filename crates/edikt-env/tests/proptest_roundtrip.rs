use edikt_env::{Dialect, Document, Value, parse, parse_expr, parse_with};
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
    "[A-Z][A-Z0-9_]{0,8}"
}

fn safe_val() -> impl Strategy<Value = String> {
    "[a-zA-Z0-9_\\-:/#]{1,12}"
}

fn dialect() -> impl Strategy<Value = Dialect> {
    prop_oneof![
        Just(Dialect::Punctuated),
        Just(Dialect::Properties),
        Just(Dialect::Spaced),
    ]
}

proptest! {
    #![proptest_config(cfg())]

    #[test]
    fn valid_env_round_trips_byte_identically(
        bom in bom(),
        eol in eol(),
        d in dialect(),
        k1 in ident(),
        k2 in ident(),
        v1 in safe_val(),
        v2 in safe_val(),
        comment in safe_val(),
    ) {
        prop_assume!(k1 != k2);
        let sep = match d {
            Dialect::Spaced => " ",
            _ => "=",
        };
        let src = format!("{bom}# {comment}{eol}{k1}{sep}{v1}{eol}{k2}{sep}{v2}{eol}");
        let doc = parse_with(&src, d).expect("valid env");
        prop_assert_eq!(doc.to_source(), src);
    }

    #[test]
    fn arbitrary_input_never_panics_and_ok_round_trips(d in dialect(), src in "\\PC{0,64}") {
        if let Ok(doc) = parse_with(&src, d) {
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
        let src = format!("# {comment}{eol}TARGET={old_v}{eol}KEEP={keep}{eol}");
        let mut doc = parse(&src).expect("valid env");
        let expr = parse_expr(&format!(".TARGET = \"{new_v}\"")).unwrap();
        doc.apply(&expr).unwrap();
        let out = doc.to_source();
        prop_assert!(out.contains(&format!("# {comment}")), "comment lost: {out}");
        prop_assert!(out.contains(&format!("KEEP={keep}")), "sibling lost: {out}");
        prop_assert_eq!(
            parse(&out).unwrap().value_at("TARGET"),
            Some(Value::Str(new_v))
        );
    }
}
