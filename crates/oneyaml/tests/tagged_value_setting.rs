//! `Settings::resolve_tagged_value_content` on its own.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use oneyaml::{Settings, Value};

#[derive(Debug, PartialEq, serde::Deserialize)]
enum Shape {
    Square(f64),
}

#[test]
fn it_works_without_the_preset() {
    let s = Settings::new().resolve_tagged_value_content(true);
    let v: Value = oneyaml::from_str_with("!Square 2.0", &s).unwrap();
    let out = oneyaml::to_string_with(&v, &s).unwrap();
    assert_eq!(out, "!Square 2.0\n");
    let got: Shape = oneyaml::from_value_with(v, &s).unwrap();
    assert_eq!(got, Shape::Square(2.0));
    // Reading a variant from text under it works too: the content is the
    // number for every reader.
    let got: Shape = oneyaml::from_str_with("!Square 2.0", &s).unwrap();
    assert_eq!(got, Shape::Square(2.0));
}

#[test]
fn the_yaml_1_1_settings_apply() {
    let s = Settings::new()
        .resolve_tagged_value_content(true)
        .yaml11_booleans(true);
    let v: Value = oneyaml::from_str_with("!t yes", &s).unwrap();
    let Value::Tagged(t) = v else { panic!() };
    assert_eq!(t.value, Value::from(true));
}
