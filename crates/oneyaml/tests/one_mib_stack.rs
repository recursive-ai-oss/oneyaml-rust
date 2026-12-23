//! Every recursive read on a 1 MiB stack (the size of a Windows main thread):
//! from text, from a `Value`, from a `Document` and from a node of one, with
//! the default settings and with `Compat::serde_yaml()`.
//!
//! The documentation promises that the default `max_typed_depth` (128) fits a
//! 2 MiB thread stack, so half of it is read here, into recursive types, and
//! one level more is refused. `Value` reads are iterative and take the whole
//! of the default `max_depth`.
//!
//! Each case runs on a thread named after it, so a stack overflow names the
//! case.
#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects
)]

use std::fmt::Debug;

use oneyaml::{Compat, Document, Error, Limits, Settings, Value, code};
use serde::Deserialize;
use serde::de::DeserializeOwned;

const STACK: usize = 1 << 20;

/// The `max_typed_depth` that fits it: half the default.
const TYPED_DEPTH: usize = 64;

#[derive(Debug, Deserialize)]
struct Seqs(Vec<Seqs>);

#[derive(Debug, Deserialize)]
struct Structs {
    a: Option<Box<Structs>>,
}

/// `!A [..]`: a tagged collection per level.
#[derive(Debug, Deserialize)]
enum Tagged {
    A(Vec<Tagged>),
    B(String),
}

/// `{A: ..}`: a one-entry map per level.
#[derive(Debug, Deserialize)]
enum Maps {
    A(Box<Maps>),
    B(u8),
}

fn small_stack<F: FnOnce() + Send + 'static>(name: String, run: F) {
    let thread = std::thread::Builder::new()
        .name(name.clone())
        .stack_size(STACK);
    let result = thread.spawn(run).unwrap().join();
    assert!(result.is_ok(), "{name} failed");
}

fn settings() -> [(&'static str, Settings); 2] {
    let limits = Limits::default().max_typed_depth(TYPED_DEPTH);
    [
        ("default", Settings::new().limits(limits.clone())),
        ("serde_yaml", Compat::serde_yaml().limits(limits)),
    ]
}

/// Reads `src` every way. `Ok` on all of them, or the same code on all.
fn every_path<T: DeserializeOwned + Debug>(
    name: &str,
    src: String,
    settings: &Settings,
) -> Result<(), oneyaml::Code> {
    let mut outcomes = Vec::new();
    for path in ["text", "value", "document", "node"] {
        let (src, settings) = (src.clone(), settings.clone());
        let (send, receive) = std::sync::mpsc::channel();
        small_stack(format!("{name}, from {path}"), move || {
            let read: Result<T, Error> = match path {
                "text" => oneyaml::from_str_with(&src, &settings),
                "value" => {
                    let v: Value = oneyaml::from_str_with(&src, &settings).unwrap();
                    oneyaml::from_value_with(v, &settings)
                }
                "document" => Document::parse_with(src, &settings).unwrap().deserialize(),
                _ => {
                    let doc = Document::parse_with(format!("k: {src}\n"), &settings).unwrap();
                    doc.get("k").unwrap().deserialize()
                }
            };
            send.send(read.map(drop).map_err(|e| e.code())).unwrap();
        });
        outcomes.push(receive.recv().unwrap());
    }
    assert!(
        outcomes.iter().all(|o| *o == outcomes[0]),
        "{name}: text, value, document, node gave {outcomes:?}"
    );
    outcomes[0]
}

/// Finds the deepest `src(levels)` the limits accept and checks that every
/// path reads it, and refuses one level more as too deep.
fn deepest<T: DeserializeOwned + Debug>(name: &str, src: fn(usize) -> String) {
    let limit = TYPED_DEPTH;
    for (preset, s) in settings() {
        let name = format!("{name}, {preset} settings");
        // Found on a large stack: only the reads below are under test.
        let found = {
            let s = s.clone();
            std::thread::Builder::new()
                .stack_size(64 << 20)
                .spawn(move || {
                    (1..=limit)
                        .rev()
                        .find(|&d| oneyaml::from_str_with::<T>(&src(d), &s).is_ok())
                        .unwrap()
                })
                .unwrap()
                .join()
                .unwrap()
        };
        // At least two typed levels for each level of nesting.
        assert!(found >= limit / 2 - 2, "{name}: only {found} levels");
        assert_eq!(
            every_path::<T>(&name, src(found), &s),
            Ok(()),
            "{name}, {found} levels"
        );
        assert_eq!(
            every_path::<T>(&name, src(found + 1), &s),
            Err(code::TYPED_DEPTH_EXCEEDED),
            "{name}, {found} levels and one more"
        );
    }
}

#[test]
fn nested_sequences_into_a_recursive_type() {
    deepest::<Seqs>("sequences", |d| {
        format!("{}{}", "[".repeat(d), "]".repeat(d))
    });
}

#[test]
fn nested_mappings_into_a_recursive_type() {
    deepest::<Structs>("structs", |d| {
        format!("{}{{}}{}", "{a: ".repeat(d), "}".repeat(d))
    });
}

#[test]
fn nested_tagged_variants_into_a_recursive_enum() {
    deepest::<Tagged>("tagged variants", |d| {
        format!("{}!B x{}", "!A [".repeat(d), "]".repeat(d))
    });
}

#[test]
fn nested_map_variants_into_a_recursive_enum() {
    deepest::<Maps>("map variants", |d| {
        format!("{}{{B: 1}}{}", "{A: ".repeat(d), "}".repeat(d))
    });
}

/// A type that recurses at one scalar is stopped by the same limit.
#[test]
fn a_type_that_recurses_at_one_scalar_is_refused() {
    #[derive(Debug, Deserialize)]
    struct One(Option<Box<One>>);
    for (preset, s) in settings() {
        let name = format!("one scalar, {preset} settings");
        assert_eq!(
            every_path::<One>(&name, "x".to_owned(), &s),
            Err(code::TYPED_DEPTH_EXCEEDED)
        );
    }
}

/// Untyped reads are iterative: they take the whole of `max_depth`.
#[test]
fn the_deepest_document_into_a_value() {
    let limit = Limits::default().get_max_depth();
    for (preset, s) in settings() {
        for leaf in ["", "!t 2.0"] {
            let name = format!("a Value of {limit} levels, {preset} settings");
            // The leaf is a level of its own, and so is the mapping the node
            // read puts the document under.
            let d = limit - 1 - usize::from(!leaf.is_empty());
            let src = format!("{}{leaf}{}", "[".repeat(d), "]".repeat(d));
            assert_eq!(every_path::<Value>(&name, src, &s), Ok(()), "{name}");
        }
    }
}
