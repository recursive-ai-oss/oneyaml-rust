//! Tagged scalars in a `Value` under `Compat::serde_yaml()`: a plain
//! scalar with a local tag holds the number, bool, or null it reads as, on
//! every way a `Value` is made, and is written so that it reads back.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::collections::BTreeMap;

use oneyaml::{Compat, Document, Number, Settings, Tag, TaggedValue, Value, code};
use serde::de::{EnumAccess, VariantAccess, Visitor};
use serde::{Deserialize, Serialize};

const PRESET: Settings = Compat::serde_yaml();

fn tagged(content: impl Into<Value>) -> Value {
    Value::from(TaggedValue {
        tag: Tag::new("!t"),
        value: content.into(),
    })
}

fn read(src: &str) -> Value {
    oneyaml::from_str_with(src, &PRESET).unwrap()
}

#[test]
fn each_content_has_its_kind() {
    for (src, want) in [
        ("!t 2.0", tagged(Number::from(2.0))),
        ("!t 0x10", tagged(16)),
        ("!t true", tagged(true)),
        ("!t ~", tagged(Value::Null)),
        ("!t", tagged(Value::Null)),
        ("!t hello", tagged("hello")),
        ("!t '2.0'", tagged("2.0")),
        ("!t \"true\"", tagged("true")),
        ("!t |-\n  2.0", tagged("2.0")),
        ("!t ''", tagged("")),
    ] {
        assert_eq!(read(src), want, "{src:?}");
    }
    // A global or `%TAG`-expanded tag is not the application's to read.
    for src in [
        "!<tag:example.com,2000:t> 2.0",
        "%TAG !e! tag:example.com,2000:\n---\n!e!t 2.0",
    ] {
        let Value::Tagged(t) = read(src) else {
            panic!("{src:?}")
        };
        assert_eq!(t.value, Value::from("2.0"), "{src:?}");
    }
}

#[test]
fn every_way_to_a_value_agrees() {
    let src = "a: !t 2.0\nb: [!t true]\n";
    let want = read(src);
    assert_eq!(want["a"], tagged(Number::from(2.0)));
    assert_eq!(want["b"][0], tagged(true));

    let slice: Value = oneyaml::from_slice_with(src.as_bytes(), &PRESET).unwrap();
    let reader: Value = oneyaml::from_reader_with(src.as_bytes(), &PRESET).unwrap();
    assert_eq!(slice, want);
    assert_eq!(reader, want);

    let two = format!("{src}---\n{src}");
    for d in oneyaml::Deserializer::from_str_with(&two, &PRESET) {
        assert_eq!(Value::deserialize(d).unwrap(), want);
    }

    #[derive(Deserialize)]
    struct Holder {
        a: Value,
        b: Option<Value>,
    }
    let h: Holder = oneyaml::from_str_with(src, &PRESET).unwrap();
    assert_eq!(h.a, want["a"]);
    assert_eq!(h.b.unwrap(), want["b"]);

    let typed: BTreeMap<String, Value> = oneyaml::from_str_with(src, &PRESET).unwrap();
    assert_eq!(typed["a"], want["a"]);

    let doc = Document::parse_with(src, &PRESET).unwrap();
    assert_eq!(doc.to_value().unwrap(), want);
    let node = doc.get_path("a").unwrap();
    assert_eq!(node.deserialize::<Value>().unwrap(), want["a"]);
    assert_eq!(node.as_scalar().unwrap().resolved().unwrap(), want["a"]);

    assert_eq!(oneyaml::to_value(&want).unwrap(), want);
    let back: Value = oneyaml::from_value_with(want.clone(), &PRESET).unwrap();
    assert_eq!(back, want);
}

/// The visitor protocol, as an adapter that wraps the deserializer sees
/// it: the content of the tag is the same there.
struct Visited(Value);

impl<'de> Deserialize<'de> for Visited {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Visited;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a tagged value")
            }
            fn visit_enum<A: EnumAccess<'de>>(self, a: A) -> Result<Visited, A::Error> {
                let (_, v) = a.variant::<String>()?;
                v.newtype_variant().map(Visited)
            }
        }
        d.deserialize_any(V)
    }
}

#[test]
fn an_untyped_visitor_sees_the_same_content() {
    for (src, want) in [
        ("!t 2.0", Value::from(Number::from(2.0))),
        ("!t true", Value::from(true)),
        ("!t ~", Value::Null),
        ("!t '2.0'", Value::from("2.0")),
    ] {
        let got: Visited = oneyaml::from_str_with(src, &PRESET).unwrap();
        assert_eq!(got.0, want, "{src:?}");
    }
}

#[test]
fn keys_are_compared_by_their_content() {
    for src in ["{!t 0x10: a, !t 16: b}", "? !t 1.0\n: a\n? !t 1.00\n: b\n"] {
        let e = oneyaml::from_str_with::<Value>(src, &PRESET).unwrap_err();
        assert_eq!(e.code(), code::DUPLICATE_KEY, "{src:?}");
        let e = Document::parse_with(src, &PRESET).unwrap_err();
        assert_eq!(e.code(), code::DUPLICATE_KEY, "{src:?}");
    }
    // A number and a string are different keys.
    let v = read("{!t 1: a, !t '1': b}");
    assert_eq!(v.as_mapping().unwrap().len(), 2);
}

#[test]
fn a_number_and_a_string_are_written_apart_and_read_back() {
    for (content, text) in [
        (Value::from(Number::from(2.0)), "!t 2.0\n"),
        (Value::from("2.0"), "!t '2.0'\n"),
        (Value::from(3), "!t 3\n"),
        (Value::from("3"), "!t '3'\n"),
        (Value::from(true), "!t true\n"),
        (Value::from("true"), "!t 'true'\n"),
        (Value::Null, "!t null\n"),
        (Value::from("null"), "!t 'null'\n"),
        (Value::from(""), "!t ''\n"),
        (Value::from(Number::from(f64::INFINITY)), "!t .inf\n"),
    ] {
        let v = tagged(content);
        let out = oneyaml::to_string_with(&v, &PRESET).unwrap();
        assert_eq!(out, text);
        assert_eq!(read(&out), v);
    }
    // Only a local tag holds a number.
    let global = Value::from(TaggedValue {
        tag: Tag::new("tag:example.com,2000:t"),
        value: Value::from(2),
    });
    let e = oneyaml::to_string_with(&global, &PRESET).unwrap_err();
    assert_eq!(e.code(), code::UNREPRESENTABLE_VALUE);
    // Inside a struct.
    #[derive(Serialize)]
    struct Holder {
        a: Value,
    }
    let out = oneyaml::to_string_with(
        &Holder {
            a: tagged(Number::from(2.0)),
        },
        &PRESET,
    )
    .unwrap();
    assert_eq!(out, "a: !t 2.0\n");
    // In a collection and as a key.
    let v = read("{!t 1: [!t 2.0, !t '2.0'], k: !t ~}");
    let out = oneyaml::to_string_with(&v, &PRESET).unwrap();
    assert_eq!(read(&out), v, "{out:?}");
}

#[test]
fn a_document_edit_writes_the_kind_it_was_given() {
    let mut doc = Document::parse_with("a: !t 2.0 # size\nb: [x]\n", &PRESET).unwrap();
    doc.set_path("a", tagged("2.0")).unwrap();
    doc.set_path("b[0]", tagged(Number::from(2.0))).unwrap();
    assert_eq!(doc.to_string(), "a: !t '2.0' # size\nb: [!t 2.0]\n");
    doc.set_path("a", tagged(3)).unwrap();
    assert_eq!(doc.to_string(), "a: !t 3 # size\nb: [!t 2.0]\n");
    assert_eq!(doc.to_value().unwrap(), read(&doc.to_string()));
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
enum Shape {
    Unit,
    Square(f64),
    Flag(bool),
    Maybe(Option<u8>),
    Opt(Option<String>),
    Named(String),
}

#[test]
fn a_typed_enum_reads_the_value_as_it_reads_the_text() {
    for src in [
        "!Unit",
        "!Square 2.0",
        "!Square 2",
        "!Square '2.0'",
        "!Square hello",
        "!Flag true",
        "!Flag 'true'",
        "!Maybe ~",
        "!Maybe 7",
        "!Maybe '7'",
        "!Opt null",
        "!Opt 'null'",
        "!Opt x",
        "!Named x",
        "!Named '123'",
    ] {
        let direct = oneyaml::from_str_with::<Shape>(src, &PRESET);
        let through = oneyaml::from_value_with::<Shape>(read(src), &PRESET);
        match (direct, through) {
            (Ok(a), Ok(b)) => assert_eq!(a, b, "{src:?}"),
            (Err(a), Err(b)) => assert_eq!(a.code(), b.code(), "{src:?}"),
            (a, b) => panic!("{src:?}: {a:?} from the text, {b:?} from the value"),
        }
    }
}

/// A `Value` keeps no source text: a number does not go into a string, as
/// for an untagged number and as in `serde_yaml`.
#[test]
fn a_tagged_number_in_a_value_is_no_string() {
    let src = "!Named 123";
    assert_eq!(
        oneyaml::from_str_with::<Shape>(src, &PRESET).unwrap(),
        Shape::Named("123".into())
    );
    let e = oneyaml::from_value_with::<Shape>(read(src), &PRESET).unwrap_err();
    assert_eq!(e.code(), code::TYPE_MISMATCH);
}

/// The default writer cannot keep the kind, so it says so.
#[test]
fn the_default_settings_refuse_to_write_a_tagged_number() {
    for src in ["!t 2.0", "!t true", "!t ~", "{!t 1: a}"] {
        let e = oneyaml::to_string(&read(src)).unwrap_err();
        assert_eq!(e.code(), code::UNREPRESENTABLE_VALUE, "{src:?}: {e}");
    }
    // A string is written quoted and stays one.
    let v = read("!t '2.0'");
    let out = oneyaml::to_string(&v).unwrap();
    assert_eq!(oneyaml::from_str::<Value>(&out).unwrap(), v);
}
