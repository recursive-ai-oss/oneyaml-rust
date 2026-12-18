//! `Compat::serde_yaml()` and repeated mapping keys: a struct field written
//! twice is an error (as in `serde_yaml`), a typed map keeps the last value.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::collections::{BTreeMap, HashMap};

use oneyaml::{Compat, Deserializer, DuplicateKeys, Value, code};
use serde::Deserialize;

#[derive(Debug, Deserialize, PartialEq)]
struct Config {
    window_size: u32,
}

#[derive(Debug, Deserialize, PartialEq)]
struct Service {
    image: String,
}

fn preset() -> oneyaml::Settings {
    Compat::serde_yaml()
}

#[test]
fn a_struct_field_written_twice_is_refused() {
    let src = "window_size: 10\nwindow_size: 20\n";
    let e = oneyaml::from_str_with::<Config>(src, &preset()).unwrap_err();
    assert!(
        e.to_string().contains("duplicate field `window_size`"),
        "{e}"
    );
    // The default refuses it too; an explicit `LastWins` keeps the last.
    assert!(oneyaml::from_str::<Config>(src).is_err());
    let last = oneyaml::Settings::new().duplicate_keys(DuplicateKeys::LastWins);
    assert_eq!(
        oneyaml::from_str_with::<Config>(src, &last).unwrap(),
        Config { window_size: 20 }
    );
}

#[test]
fn a_struct_nested_in_a_map_is_still_checked() {
    let src = "web:\n  image: a\n  image: b\n";
    assert!(oneyaml::from_str_with::<HashMap<String, Service>>(src, &preset()).is_err());
    let src = "web:\n  image: a\nweb:\n  image: b\n";
    let m = oneyaml::from_str_with::<BTreeMap<String, Service>>(src, &preset()).unwrap();
    assert_eq!(m["web"].image, "b");
}

#[test]
fn value_and_mapping_refuse_a_repeated_key() {
    for src in ["a: 1\na: 2\n", "outer:\n  a: 1\n  a: 2\n", "[{a: 1, a: 2}]"] {
        let e = oneyaml::from_str_with::<Value>(src, &preset()).unwrap_err();
        assert_eq!(e.code(), code::DUPLICATE_KEY, "{src}");
    }
    let e = oneyaml::from_str_with::<oneyaml::Mapping>("a: 1\na: 2\n", &preset()).unwrap_err();
    assert_eq!(e.code(), code::DUPLICATE_KEY);
}

#[test]
fn typed_maps_keep_the_last_value_with_a_warning() {
    let (m, warnings) =
        oneyaml::from_str_with_diagnostics::<HashMap<String, u32>>("a: 1\nb: 5\na: 2\n", &preset())
            .unwrap();
    assert_eq!((m["a"], m["b"]), (2, 5));
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].code, code::DUPLICATE_KEY_LAST_WINS);
}

#[test]
fn ignored_content_is_not_checked() {
    let src = "window_size: 1\nother:\n  x: 1\n  x: 2\nother2: 1\nother2: 2\n";
    assert_eq!(
        oneyaml::from_str_with::<Config>(src, &preset()).unwrap(),
        Config { window_size: 1 }
    );
}

#[test]
fn merge_keys_and_repeats_go_together() {
    let s = preset().merge_keys(true);
    let src = "base: &b {a: 1, c: 3}\nm:\n  <<: *b\n  a: 2\n  a: 9\n";
    #[derive(Debug, Deserialize)]
    struct Doc {
        m: HashMap<String, u32>,
    }
    let d = oneyaml::from_str_with::<Doc>(src, &s).unwrap();
    assert_eq!((d.m["a"], d.m["c"]), (9, 3));
}

#[test]
fn every_document_of_a_stream_is_read_alike() {
    let src = "window_size: 3\n---\nwindow_size: 1\nwindow_size: 2\n";
    let s = preset();
    let docs: Vec<_> = Deserializer::from_str_with(src, &s)
        .map(Config::deserialize)
        .collect();
    assert_eq!(docs[0].as_ref().unwrap(), &Config { window_size: 3 });
    assert!(docs[1].is_err());
}

#[test]
fn a_document_reads_a_repeated_key_as_an_error() {
    let e = oneyaml::Document::parse_with("a: 1\na: 2\n", &preset()).unwrap_err();
    assert_eq!(e.code(), code::DUPLICATE_KEY);
}
