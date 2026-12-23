//! Tagged scalars read into a `Value`: `Compat::serde_yaml()` against
//! `serde_yaml` 0.9.34, the kind of every content and the text each side
//! writes back. A row where the two differ names both sides.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects
)]

use oneyaml::{Compat, Settings, Value};

/// A value of either library as one line: the kind is spelled out.
fn ours(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => format!("bool {b}"),
        Value::Number(n) => match n.as_float() {
            Some(f) => format!("float {f:?}"),
            None => format!("int {n}"),
        },
        Value::String(s) => format!("str {s:?}"),
        Value::Sequence(s) => format!("[{}]", join(s.iter().map(ours))),
        Value::Mapping(m) => format!(
            "{{{}}}",
            join(m.iter().map(|(k, v)| format!("{}: {}", ours(k), ours(v))))
        ),
        Value::Tagged(t) => format!("{} ({})", t.tag, ours(&t.value)),
        other => panic!("a new kind of value: {other:?}"),
    }
}

fn theirs(v: &serde_yaml::Value) -> String {
    use serde_yaml::Value as V;
    match v {
        V::Null => "null".into(),
        V::Bool(b) => format!("bool {b}"),
        V::Number(n) => match (n.as_u64(), n.as_i64()) {
            (Some(u), _) => format!("int {u}"),
            (_, Some(i)) => format!("int {i}"),
            _ => format!("float {:?}", n.as_f64().unwrap()),
        },
        V::String(s) => format!("str {s:?}"),
        V::Sequence(s) => format!("[{}]", join(s.iter().map(theirs))),
        V::Mapping(m) => format!(
            "{{{}}}",
            join(
                m.iter()
                    .map(|(k, v)| format!("{}: {}", theirs(k), theirs(v)))
            )
        ),
        V::Tagged(t) => format!("{} ({})", t.tag, theirs(&t.value)),
    }
}

fn join(items: impl Iterator<Item = String>) -> String {
    items.collect::<Vec<_>>().join(", ")
}

/// Every content, as the text after the tag `!t`.
const SAME: &[&str] = &[
    // Integers.
    "0",
    "12",
    "-12",
    "+12",
    "0x1F",
    "+0x1F",
    "-0x1F",
    "0o17",
    "0b1010",
    "-0b1010",
    "18446744073709551615",
    "-9223372036854775808",
    // Floats.
    "2.0",
    "-2.5",
    "+2.5",
    ".5",
    "5.",
    "1e3",
    "1.0e+16",
    ".inf",
    "-.Inf",
    "+.INF",
    ".nan",
    ".NaN",
    // Booleans and nulls.
    "true",
    "True",
    "FALSE",
    "null",
    "Null",
    "NULL",
    "~",
    "",
    // Plain strings.
    "hello",
    "yes",
    "off",
    "2.0.1",
    "1_000",
    "1:30",
    "tRue",
    "nULL",
    "0x",
    "--1",
    // Quoted and block scalars stay strings.
    "'2.0'",
    "\"2.0\"",
    "'true'",
    "'null'",
    "'~'",
    "''",
    "\"12\"",
    "|-\n  2.0",
    ">-\n  true",
];

/// Whole documents, with tags inside collections, on keys, through aliases.
const DOCUMENTS: &[&str] = &[
    "a: !Square 2.0\n",
    "a: !!str 2.0\n",
    "a: !!int 3\n",
    "a: !!float 3\n",
    "a: !!bool true\n",
    "a: !!null ~\n",
    "!outer {a: !inner 2.0, b: [!inner true, !inner ~, !inner '1']}\n",
    "!outer [!inner 0x10, x]\n",
    "!t 2.0: a\n",
    "? !t true\n: !t false\n",
    "{!t 1: a, !t '1': b}\n",
    "a: &x !t 2.0\nb: *x\n",
    "a: &x !t 2.0\nb: [*x, *x]\n",
    "- &k !t 1\n- {*k : v}\n",
    "%TAG !e! !my-\n---\na: !e!point 2.0\n",
];

/// Where the two read differently: the content, what oneyaml holds and
/// what `serde_yaml` holds. Each is how the content reads without a tag.
const DIFFERENT: &[(&str, &str, &str)] = &[
    // A leading-zero decimal is an integer in the YAML 1.2 Core schema.
    ("0644", "int 644", "str \"0644\""),
    // A signed `0o` is in neither YAML 1.1 nor 1.2.
    ("-0o17", "str \"-0o17\"", "int -15"),
    // The Core float pattern; `serde_yaml` reads finite floats only.
    ("1e400", "float inf", "str \"1e400\""),
];

fn read_both(src: &str, settings: &Settings) -> (String, String) {
    let a: Value = oneyaml::from_str_with(src, settings).unwrap_or_else(|e| panic!("{src:?}: {e}"));
    let b: serde_yaml::Value = serde_yaml::from_str(src).unwrap_or_else(|e| panic!("{src:?}: {e}"));
    (ours(&a), theirs(&b))
}

fn documents() -> impl Iterator<Item = String> {
    SAME.iter()
        .map(|c| format!("a: !t {c}\n"))
        .chain(DOCUMENTS.iter().map(|d| (*d).to_owned()))
}

#[test]
fn tagged_scalars_have_serde_yamls_kinds() {
    let preset = Compat::serde_yaml();
    let mut wrong = Vec::new();
    for src in documents() {
        let (a, b) = read_both(&src, &preset);
        if a != b {
            wrong.push(format!("{src:?}\n  oneyaml:    {a}\n  serde_yaml: {b}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} differ:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn the_remaining_differences_are_those_of_untagged_scalars() {
    let preset = Compat::serde_yaml();
    for &(content, a, b) in DIFFERENT {
        let tagged = read_both(&format!("!t {content}\n"), &preset);
        assert_eq!(tagged, (format!("!t ({a})"), format!("!t ({b})")));
        let untagged = read_both(&format!("{content}\n"), &preset);
        assert_eq!(untagged, (a.to_owned(), b.to_owned()));
    }
    // Wider than 64 bits: `serde_yaml`'s `Value` has no such integer.
    for src in ["!t 18446744073709551616\n", "18446744073709551616\n"] {
        let v: Value = oneyaml::from_str_with(src, &preset).unwrap();
        assert!(ours(&v).contains("int 18446744073709551616"), "{v:?}");
    }
}

#[test]
fn tagged_scalars_through_a_merge() {
    let src = "base: &b {s: !t 2.0, q: !t '2.0'}\nm:\n  <<: *b\n  n: !t ~\n";
    let a: Value = oneyaml::from_str_with(src, &Compat::serde_yaml().merge_keys(true)).unwrap();
    let mut b: serde_yaml::Value = serde_yaml::from_str(src).unwrap();
    b.apply_merge().unwrap();
    assert_eq!(ours(&a), theirs(&b));
}

/// What each side writes for the value it read: the same bytes, and ours
/// read back as the same value.
#[test]
fn tagged_scalars_are_written_as_serde_yaml_writes_them() {
    let preset = Compat::serde_yaml();
    let mut wrong = Vec::new();
    for src in documents() {
        let a: Value = oneyaml::from_str_with(&src, &preset).unwrap();
        let out = oneyaml::to_string_with(&a, &preset).unwrap_or_else(|e| panic!("{src:?}: {e}"));
        let back: Value = oneyaml::from_str_with(&out, &preset).unwrap();
        assert_eq!(ours(&back), ours(&a), "{src:?} written {out:?}");
        let b: serde_yaml::Value = serde_yaml::from_str(&src).unwrap();
        let Ok(want) = serde_yaml::to_string(&b) else {
            // `serde_yaml` cannot write a tag inside a tag or on a key.
            continue;
        };
        if out != want {
            wrong.push(format!(
                "{src:?}\n  oneyaml:    {out:?}\n  serde_yaml: {want:?}"
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} differ:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Tagged keys are compared by their content, on both sides.
#[test]
fn equal_tagged_keys_are_duplicates_for_both() {
    for src in ["{!t 0x10: a, !t 16: b}\n", "{!t 1.0: a, !t 1.00: b}\n"] {
        assert!(
            serde_yaml::from_str::<serde_yaml::Value>(src).is_err(),
            "{src:?}"
        );
        assert!(
            oneyaml::from_str_with::<Value>(src, &Compat::serde_yaml()).is_err(),
            "{src:?}"
        );
    }
}
