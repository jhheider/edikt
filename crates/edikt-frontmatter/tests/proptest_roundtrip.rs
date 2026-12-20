use edikt_frontmatter::{Document, Value, parse, parse_expr};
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

fn safe_word() -> impl Strategy<Value = String> {
    "[a-zA-Z0-9_]{1,12}"
}

proptest! {
    #![proptest_config(cfg())]

    #[test]
    fn valid_markdown_frontmatter_round_trips_and_keeps_body(
        bom in bom(),
        eol in eol(),
        title in safe_word(),
        new_title in safe_word(),
        body in safe_word(),
    ) {
        let src = format!("{bom}---{eol}title: \"{title}\"{eol}draft: true{eol}---{eol}{eol}{body}{eol}");
        let mut doc = parse(&src).expect("valid frontmatter");
        prop_assert_eq!(doc.to_source(), src);
        doc.apply(&parse_expr(&format!(".title = \"{new_title}\"")).unwrap()).unwrap();
        let out = doc.to_source();
        prop_assert!(out.ends_with(&format!("---{eol}{eol}{body}{eol}")), "body modified: {out}");
        prop_assert_eq!(
            parse(&out).unwrap().to_value(),
            Value::Object(vec![
                ("title".into(), Value::Str(new_title)),
                ("draft".into(), Value::Bool(true)),
            ])
        );
    }

    #[test]
    fn arbitrary_input_never_panics_and_ok_round_trips(src in "\\PC{0,64}") {
        if let Ok(doc) = parse(&src) {
            prop_assert_eq!(doc.to_source(), src);
        }
    }
}
