//! An anchor set on a mapping is the mapping's, not its first key's.
#![allow(clippy::unwrap_used, clippy::panic)]

use oneyaml::{Document, EditError, Value};

/// The text after `edit`, which must be accepted and read back.
fn after(src: &str, edit: impl FnOnce(&mut Document) -> Result<(), EditError>) -> String {
    let mut doc = Document::parse(src).unwrap();
    edit(&mut doc).unwrap_or_else(|e| panic!("{src:?}: {e}"));
    let out = doc.to_string();
    let read: Value = oneyaml::from_str(&out).unwrap_or_else(|e| panic!("{out:?}: {e}"));
    assert_eq!(read, Value::try_from(&doc).unwrap(), "{out:?}");
    out
}

#[test]
fn a_new_anchor_on_a_mapping_does_not_land_on_its_tagged_first_key() {
    let out = after("! k: v\n", |d| {
        d.root_mut()?.set_anchor(Some("z")).map(drop)
    });
    assert_eq!(out, "&z\n! k: v\n");
    let out = after("[a]: v\n", |d| {
        d.root_mut()?.set_anchor(Some("z")).map(drop)
    });
    assert_eq!(out, "&z\n[a]: v\n");
    // The mapping's own tag shares its line with the anchor.
    let out = after("!m\nk: v\n", |d| {
        d.root_mut()?.set_anchor(Some("z")).map(drop)
    });
    let doc = Document::parse(out.as_str()).unwrap();
    assert_eq!(doc.root().unwrap().anchor(), Some("z"), "{out:?}");
}

#[test]
fn a_nested_mapping_gets_its_anchor_too() {
    for src in ["m:\n  ! k: v\n", "m:\n  [a]: v\n", "m:\n  {a: 1}: v\n"] {
        let out = after(src, |d| d.get_mut("m")?.set_anchor(Some("z")).map(drop));
        let doc = Document::parse(out.as_str()).unwrap();
        let m = doc.get("m").unwrap();
        assert_eq!(m.anchor(), Some("z"), "{out:?}");
    }
    for src in ["- !!str k: v\n", "- [a]: v\n"] {
        let out = after(src, |d| {
            d.root_mut()?
                .get_index_mut(0)?
                .set_anchor(Some("z"))
                .map(drop)
        });
        let doc = Document::parse(out.as_str()).unwrap();
        let item = doc.root().unwrap().get_index(0).unwrap();
        assert_eq!(item.anchor(), Some("z"), "{out:?}");
    }
}
