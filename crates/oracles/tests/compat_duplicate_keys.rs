//! `Compat::serde_yaml()` reads repeated mapping keys as `serde_yaml` does,
//! checked against `serde_yaml_ng` (the maintained fork of `serde_yaml`):
//! an error in a struct, a `Value` and a `Mapping`; the last value in a typed
//! map and in ignored content.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::collections::{BTreeMap, HashMap};

use oneyaml::{Compat, DuplicateKeys};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct Window {
    window_size: u32,
}
#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct Outer {
    inner: HashMap<String, Window>,
}
#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct WithMap {
    m: HashMap<String, u32>,
}
#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct WithValue {
    v: oneyaml::Value,
}
#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct Known {
    a: u32,
}
#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct Flat {
    a: u32,
    #[serde(flatten)]
    rest: HashMap<String, u32>,
}
#[derive(Debug, Deserialize)]
#[serde(untagged)]
#[allow(dead_code)]
enum Un {
    W(Window),
    M(HashMap<String, u32>),
}
#[derive(Debug, Deserialize)]
#[allow(dead_code)]
enum Shape {
    Rect { w: u32 },
}

/// Both libraries read `src` into `T`: both refuse it, or both read the same
/// value. Returns whether it was read.
fn same<T: for<'a> Deserialize<'a> + std::fmt::Debug>(name: &str, src: &str) -> bool {
    let theirs = serde_yaml_ng::from_str::<T>(src).map(|v| format!("{v:?}"));
    let ours = oneyaml::from_str_with::<T>(src, &Compat::serde_yaml()).map(|v| format!("{v:?}"));
    match (&ours, &theirs) {
        (Ok(a), Ok(b)) => assert_eq!(a, b, "{name}: value"),
        (Err(_), Err(_)) => {}
        _ => panic!("{name}: ours {ours:?} theirs {theirs:?}"),
    }
    theirs.is_ok()
}

#[test]
fn a_struct_field_written_twice_is_an_error() {
    // The reported case: a field written twice.
    let src = "window_size: 10\nwindow_size: 20\n";
    assert!(!same::<Window>("struct", src));
    let e = oneyaml::from_str_with::<Window>(src, &Compat::serde_yaml()).unwrap_err();
    assert!(
        e.to_string().contains("duplicate field `window_size`"),
        "{e}"
    );
}

#[test]
fn refused_where_serde_yaml_refuses() {
    assert!(!same::<Outer>(
        "map of struct dup",
        "inner:\n  x:\n    window_size: 1\n    window_size: 2\n"
    ));
    // (`oneyaml::Value` fields, as `serde_yaml::Value` fields in theirs.)
    let src = "v:\n  a: 1\n  a: 2\n";
    assert!(serde_yaml_ng::from_str::<HashMap<String, serde_yaml_ng::Value>>(src).is_err());
    assert!(oneyaml::from_str_with::<WithValue>(src, &Compat::serde_yaml()).is_err());
    assert!(serde_yaml_ng::from_str::<HashMap<String, serde_yaml_ng::Value>>(src).is_err());
    assert!(
        oneyaml::from_str_with::<HashMap<String, oneyaml::Value>>(src, &Compat::serde_yaml())
            .is_err()
    );
    assert!(!same::<Vec<Window>>(
        "seq of struct dup",
        "- window_size: 1\n  window_size: 2\n"
    ));
    assert!(!same::<Option<Window>>(
        "option of struct dup",
        "window_size: 1\nwindow_size: 2\n"
    ));
    assert!(!same::<Shape>(
        "struct variant dup",
        "Rect:\n  w: 1\n  w: 2\n"
    ));
}

#[test]
fn value_and_mapping_refuse_duplicates() {
    let src = "a: 1\na: 2\n";
    assert!(serde_yaml_ng::from_str::<serde_yaml_ng::Value>(src).is_err());
    assert!(serde_yaml_ng::from_str::<serde_yaml_ng::Mapping>(src).is_err());
    let preset = Compat::serde_yaml();
    let value = oneyaml::from_str_with::<oneyaml::Value>(src, &preset).map(drop);
    let mapping = oneyaml::from_str_with::<oneyaml::Mapping>(src, &preset).map(drop);
    for r in [value, mapping] {
        assert_eq!(r.unwrap_err().code(), oneyaml::code::DUPLICATE_KEY);
    }
}

#[test]
fn typed_maps_and_ignored_content_keep_the_last() {
    assert!(same::<HashMap<String, u32>>("hashmap", "a: 1\na: 2\n"));
    assert!(same::<BTreeMap<String, u32>>("btreemap", "a: 1\na: 2\n"));
    assert!(same::<WithMap>(
        "struct with map dup",
        "m:\n  a: 1\n  a: 2\n"
    ));
    assert!(same::<Vec<HashMap<String, u32>>>(
        "seq of map dup",
        "- a: 1\n  a: 2\n"
    ));
    assert!(same::<Known>("ignored dup", "a: 1\nzzz:\n  x: 1\n  x: 2\n"));
    assert!(same::<Known>("ignored dup top", "a: 1\nzzz: 1\nzzz: 2\n"));
    assert!(same::<Flat>("flatten dup rest", "a: 1\nb: 1\nb: 2\n"));
    assert!(same::<Un>("untagged map dup", "b: 1\nb: 2\n"));

    // The value is the last one, and the repeat is a warning.
    let (m, warnings) = oneyaml::from_str_with_diagnostics::<HashMap<String, u32>>(
        "a: 1\na: 2\n",
        &Compat::serde_yaml(),
    )
    .unwrap();
    assert_eq!(m.get("a"), Some(&2));
    assert!(
        warnings
            .iter()
            .any(|d| d.code == oneyaml::code::DUPLICATE_KEY_LAST_WINS),
        "{warnings:?}"
    );
}

#[test]
fn the_default_and_last_wins_keep_their_meaning() {
    let src = "window_size: 10\nwindow_size: 20\n";
    assert!(oneyaml::from_str::<Window>(src).is_err());
    let last = oneyaml::Settings::new().duplicate_keys(DuplicateKeys::LastWins);
    assert_eq!(
        oneyaml::from_str_with::<Window>(src, &last)
            .unwrap()
            .window_size,
        20
    );
    assert!(oneyaml::from_str_with::<oneyaml::Value>(src, &last).is_ok());
    assert!(oneyaml::from_str_with::<Known>("a: 1\na: 2\n", &last).is_ok());
}

/// `Document` has no target type, so it reads a repeated key the way `Value`
/// does: an error, and the same one.
#[test]
fn document_agrees_with_value() {
    let preset = Compat::serde_yaml();
    let src = "a: 1\na: 2\n";
    let doc = oneyaml::Document::parse_with(src, &preset).unwrap_err();
    let value = oneyaml::from_str_with::<oneyaml::Value>(src, &preset).unwrap_err();
    assert_eq!(doc.code(), oneyaml::code::DUPLICATE_KEY);
    assert_eq!(doc.code(), value.code());
}
