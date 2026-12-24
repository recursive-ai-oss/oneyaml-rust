//! A patch keeps the text its operations replace or move until it ends, so
//! that text is held to the alias byte budget: repeating one operation cannot
//! hold many copies of it while the document stays the same size.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

use oneyaml::{
    Document, EditError, Limits, Patch, PatchError, PatchErrorKind, PatchOp, Settings, Stream,
    Value, path,
};

const Y2009: u16 = 2009;

fn untrusted() -> Settings {
    Settings::new().limits(Limits::untrusted())
}

fn is_budget(e: &PatchError) -> bool {
    let edit = std::error::Error::source(e).and_then(|s| s.downcast_ref::<EditError>());
    e.kind() == PatchErrorKind::Limit
        && matches!(edit, Some(EditError::Rejected { diagnostic, .. })
            if diagnostic.code.get() == Y2009)
}

/// `ops` on `src` under the untrusted limits is refused, changing nothing.
fn refused(src: &str, ops: Vec<PatchOp>) {
    let mut doc = Document::parse_with(src, &untrusted()).unwrap();
    let e = doc.apply_patch(&Patch::new(ops)).unwrap_err();
    assert!(is_budget(&e), "{e}");
    assert!(doc.to_string() == src, "the document changed");
}

fn accepted(src: &str, ops: Vec<PatchOp>) {
    let patch = Patch::new(ops);
    for settings in [untrusted(), Settings::new()] {
        let mut doc = Document::parse_with(src, &settings).unwrap();
        doc.apply_patch(&patch).unwrap();
    }
}

/// A block list of `items` scalars of `len` bytes.
fn list(items: usize, len: usize) -> String {
    format!("- {}\n", "x".repeat(len)).repeat(items)
}

/// `count` times: `/a` to `/c` and back.
fn there_and_back(count: usize) -> Vec<PatchOp> {
    (0..count)
        .flat_map(|_| {
            [
                PatchOp::move_value("/a", "/c"),
                PatchOp::move_value("/c", "/a"),
            ]
        })
        .collect()
}

#[test]
fn an_anchored_item_replaced_by_a_list_again_and_again() {
    // The list goes on a line of its own below the anchor, indented as deep
    // as the item.
    let src = format!("a:\n{}- &x 1\n", " ".repeat(1_000_000));
    let ops = (0..20)
        .flat_map(|_| {
            [
                PatchOp::replace("/a/0", Value::from(vec![Value::from(1)])),
                PatchOp::replace("/a/0", Value::from(1)),
            ]
        })
        .collect();
    refused(&src, ops);
}

#[test]
fn the_line_below_an_anchor_is_counted() {
    let col = 2_000;
    let src = format!("a:\n{}- &x 1\n", " ".repeat(col));
    let value = Value::from(vec![Value::from(1)]);
    let set = |budget| {
        let settings = Settings::new().limits(Limits::new().alias_byte_budget(budget));
        let mut doc = Document::parse_with(src.as_str(), &settings).unwrap();
        let done = doc.set_path(path!["a", 0], &value).map(drop);
        (done, doc.to_string())
    };
    // The line of the list, two columns in from the `-`.
    let (done, out) = set(col + 2);
    done.unwrap();
    assert!(out.contains("- &x\n"), "{}", out.trim_start());
    let (done, out) = set(col + 1);
    assert!(done.is_err());
    assert!(out == src);
}

#[test]
fn a_large_value_moved_there_and_back_again_and_again() {
    let list = list(500, 1_000);
    refused(&format!("a:\n{list}b: 1\n"), there_and_back(15));
    let text = "x".repeat(1_000_000);
    refused(&format!("a: {text}\nb: 1\n"), there_and_back(10));
}

#[test]
fn comment_lines_moved_again_and_again() {
    let comments = format!("# {}\n", "c".repeat(1_000)).repeat(100);
    let src = format!("a:\n{comments}- 1\n");
    let ops = (0..100)
        .flat_map(|_| {
            [
                PatchOp::add("/a/0", Value::from(2)),
                PatchOp::remove("/a/0"),
            ]
        })
        .collect();
    refused(&src, ops);
}

#[test]
fn one_move_of_a_large_value_is_accepted() {
    // More than half the untrusted budget's 8 MiB, in one piece.
    let list = list(7, 900_000);
    accepted(
        &format!("a:\n{list}b: 1\n"),
        vec![PatchOp::move_value("/a", "/c")],
    );
}

#[test]
fn many_small_edits_of_a_large_document_are_accepted() {
    let src: String = (0..20_000)
        .map(|i| format!("k{i}: value number {i}\n"))
        .collect();
    let ops = (0..500)
        .flat_map(|i| {
            [
                PatchOp::replace(format!("/k{i}"), Value::from(i)),
                PatchOp::add(format!("/n{i}"), Value::from(i)),
                PatchOp::remove(format!("/k{}", i + 10_000)),
            ]
        })
        .collect();
    accepted(&src, ops);
}

/// A budget lowered to forbid aliases leaves a patch twice the document.
#[test]
fn a_zero_budget_still_replaces_and_removes() {
    let settings = Settings::new().limits(Limits::new().alias_byte_budget(0));
    let mut doc = Document::parse_with("a: 1\nb: 2\nc: 3\n", &settings).unwrap();
    let ops = vec![
        PatchOp::replace("/a", Value::from(4)),
        PatchOp::remove("/b"),
    ];
    doc.apply_patch(&Patch::new(ops)).unwrap();
    assert_eq!(doc.to_string(), "a: 4\nc: 3\n");

    // Lines that a move writes again as they are count as no copy.
    let src = format!("a:\n{}b: 1\n", list(100, 1_000));
    let mut doc = Document::parse_with(src.as_str(), &settings).unwrap();
    let e = doc
        .apply_patch(&Patch::new(there_and_back(10)))
        .unwrap_err();
    assert!(is_budget(&e), "{e}");
    assert!(e.to_string().contains("kept until it ends"), "{e}");
    assert!(doc.to_string() == src, "the document changed");
}

/// The kept text is freed with its patch: it is not part of what the
/// documents of a stream share, and calls of the program are not held to it.
#[test]
fn kept_text_is_counted_for_each_patch_alone() {
    let list = list(3, 1_000_000);
    let src = format!("---\na:\n{list}b: 1\n").repeat(2);
    let limits = Limits::untrusted().alias_byte_budget(4_000_000);
    let mut stream = Stream::parse_with(src, &Settings::new().limits(limits)).unwrap();
    let replace = Patch::new(vec![PatchOp::replace("/a", Value::from(1))]);
    for i in 0..2 {
        stream.apply_patch(i, &replace).unwrap();
    }

    let settings = Settings::new().limits(Limits::new().alias_byte_budget(0));
    let mut doc = Document::parse_with("a: 1\nb: 2\n", &settings).unwrap();
    doc.set_path(path!["a"], 3).unwrap();
    doc.root_mut().unwrap().move_entry(0, 1).unwrap();
    assert_eq!(doc.to_string(), "b: 2\na: 3\n");
}
