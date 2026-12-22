//! A replaced value keeps its anchor, so its aliases still name something.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use oneyaml::{Document, EditError, MergePatch, NodeStyle, Patch, PatchOp, StyleRequest, Value};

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
fn a_replaced_value_keeps_its_anchor_whatever_the_tag_does() {
    // The value anchored and tagged, and the text expected after `a` is 1.
    let cases = [
        ("a: !l &x v\nb: *x\n", "a: &x 1\nb: *x\n"),
        ("a: &x !l v\nb: *x\n", "a: &x 1\nb: *x\n"),
        ("a: !!str &x v\nb: *x\n", "a: &x 1\nb: *x\n"),
        ("a: ! &x 'v'\nb: *x\n", "a: &x 1\nb: *x\n"),
        ("a: !l &x |\n  v\nb: *x\n", "a: &x 1\nb: *x\n"),
        ("a: !l &x [v]\nb: *x\n", "a: &x 1\nb: *x\n"),
        ("a: !l &x {k: v}\nb: *x\n", "a: &x 1\nb: *x\n"),
        ("a: !l &x\n  - v\nb: *x\n", "a: &x 1\nb: *x\n"),
        ("a: !l &x\n  k: v\nb: *x\n", "a: &x 1\nb: *x\n"),
        ("a: !l &x\nb: *x\n", "a: &x 1\nb: *x\n"),
    ];
    for (src, want) in cases {
        let set = after(src, |d| d.get_path_mut("a")?.set(1).map(drop));
        assert_eq!(set, want, "set {src:?}");
        let styled = after(src, |d| {
            let style = StyleRequest::from(NodeStyle::Plain);
            d.get_path_mut("a")?.set_styled(1, style).map(drop)
        });
        assert_eq!(styled, want, "set_styled {src:?}");
        let path_set = after(src, |d| d.set_path("a", 1).map(drop));
        assert_eq!(path_set, want, "set_path {src:?}");
        let patched = after(src, |d| {
            let replace = PatchOp::replace("/a", Value::from(1));
            d.apply_patch(&Patch::new(vec![replace])).unwrap();
            Ok(())
        });
        assert_eq!(patched, want, "replace {src:?}");
        let merged = after(src, |d| {
            d.apply_merge_patch(&MergePatch::from_json("{\"a\": 1}").unwrap())
                .unwrap();
            Ok(())
        });
        assert_eq!(merged, want, "merge patch {src:?}");
    }
    let item = after("- !l &x v\n- *x\n", |d| {
        d.root_mut()?.replace_at(0, 1).map(drop)
    });
    assert_eq!(item, "- &x 1\n- *x\n");
    let root = after("!l &x v\n", |d| d.set_root(1).map(drop));
    assert_eq!(root, "&x 1\n");
}
