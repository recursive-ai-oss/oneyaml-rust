//! Without `Compat::serde_yaml()` a tagged scalar in a `Value` is the
//! string as written, whatever it looks like.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use oneyaml::{Document, Settings, Value, code};

#[test]
fn the_default_keeps_every_tagged_scalar_as_its_text() {
    let variants = Settings::new().resolve_tagged_variant_content(true);
    for text in [
        "2.0", "12", "0x10", "true", "null", "~", ".inf", ".nan", "", "x",
    ] {
        let src = format!("!t {text}\n");
        for s in [&Settings::new(), &variants] {
            let v: Value = oneyaml::from_str_with(&src, s).unwrap();
            let Value::Tagged(t) = &v else {
                panic!("{src:?}")
            };
            assert_eq!(t.value, Value::from(text), "{src:?}");
            let doc = Document::parse_with(src.as_str(), s).unwrap();
            assert_eq!(doc.to_value().unwrap(), v);
            // And it is written as a string.
            let out = oneyaml::to_string_with(&v, s).unwrap();
            assert_eq!(oneyaml::from_str_with::<Value>(&out, s).unwrap(), v);
        }
    }
    // Keys are compared by their text.
    let v: Value = oneyaml::from_str("{!t 0x10: a, !t 16: b}").unwrap();
    assert_eq!(v.as_mapping().unwrap().len(), 2);
}

#[test]
fn the_default_refuses_to_write_a_tagged_number() {
    let v: Value = oneyaml::from_str("!t x").unwrap();
    let Value::Tagged(mut t) = v else { panic!() };
    t.value = Value::from(2);
    let e = oneyaml::to_string(&Value::Tagged(t)).unwrap_err();
    assert_eq!(e.code(), code::UNREPRESENTABLE_VALUE);
}
