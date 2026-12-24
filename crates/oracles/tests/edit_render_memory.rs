//! An edit whose new text would take the document past
//! `Limits::max_document_size`, or indent more bytes than
//! `Limits::alias_byte_budget` allows, is refused without first building
//! that text.
//!
//! Block indentation repeats on every line, so a small, deeply nested value
//! can write text thousands of times its size. The peak memory of each
//! refused edit is bounded by a multiple of the limit reached plus the value.
//!
//! Measured per thread with `allocation-counter` (an `unsafe impl
//! GlobalAlloc` dev-dependency, so here: the only crate allowed one).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

use oneyaml::{
    Document, EditError, Limits, MergePatch, NodeStyle, Patch, PatchOp, Settings, Value, path,
};

/// The document size limit of every case.
const LIMIT: usize = 256 * 1024;

/// Zeros in the value, and how deep they sit: written in block style that is
/// about `ZEROS * DEPTH * 2` bytes (8 MB), from a value under 1 MB.
const ZEROS: usize = 20_000;
const DEPTH: usize = 100;

/// The limit a run of the cases reaches.
#[derive(Clone, Copy)]
struct Case {
    limits: fn() -> Limits,
    code: &'static str,
    /// What a refused edit may hold besides copies of the value: the text
    /// rendered so far (at most the limit) with what grows it, and the
    /// edit's bookkeeping.
    for_text: u64,
}

const SIZE: Case = Case {
    limits: || Limits::new().max_document_size(LIMIT),
    code: "Y2002",
    for_text: 6 * LIMIT as u64,
};

/// Twice the size limit of the other case, so that what a copy itself counts
/// stays below it and the indentation is what is refused.
const INDENT: Case = Case {
    limits: || Limits::new().alias_byte_budget(2 * LIMIT),
    code: "Y2009",
    for_text: 12 * LIMIT as u64,
};

fn parse(src: &str, case: Case) -> Document {
    Document::parse_with(src, &Settings::new().limits((case.limits)())).unwrap()
}

/// `leaf` inside `depth` one-item sequences.
fn nest(leaf: Value, depth: usize) -> Value {
    (0..depth).fold(leaf, |v, _| Value::from(vec![v]))
}

fn deep() -> Value {
    nest(Value::from(vec![Value::from(0); ZEROS]), DEPTH)
}

/// A multi-line string at depth: one scalar whose every line is indented.
fn deep_text() -> Value {
    nest(Value::from("x\n".repeat(ZEROS)), DEPTH)
}

/// The bytes a copy of `value` holds.
fn size_of(value: &Value) -> u64 {
    allocation_counter::measure(|| {
        std::hint::black_box(value.clone());
    })
    .bytes_max
}

/// Runs a refused edit, returning its peak bytes.
fn refused(name: &str, src: &str, case: Case, edit: impl FnOnce(&mut Document) -> String) -> u64 {
    let mut doc = parse(src, case);
    let mut message = String::new();
    let peak = allocation_counter::measure(|| message = edit(&mut doc)).bytes_max;
    println!("{name}: peak {peak} bytes: {message}");
    // A styled edit whose block text is too long for the document is written
    // on one line instead, where that fits.
    if message == "accepted" && name.ends_with("styled") && case.code == SIZE.code {
        assert!(doc.to_string().len() <= LIMIT, "{name}");
        return peak;
    }
    assert!(message.contains(case.code), "{name}: {message}");
    assert_eq!(doc.to_string(), src, "{name}");
    peak
}

fn err(r: Result<(), EditError>) -> String {
    match r {
        Ok(()) => "accepted".into(),
        Err(EditError::Rejected { diagnostic, .. }) => {
            format!(
                "{} {:?} {:?}",
                diagnostic.code, diagnostic.message, diagnostic.primary.span
            )
        }
        Err(e) => e.to_string(),
    }
}

const MAP: &str = "a: 1\nb:\n- 2\n";

/// A block sequence under `s:`, with room under `DEPTH` mappings to copy or
/// move it to, where its lines re-indented are far over the limit.
fn block_holding(comments: bool) -> String {
    let mut s = String::from("s:\n");
    for _ in 0..ZEROS / 4 {
        s.push_str(if comments { "# c\n- 0\n" } else { "- 0\n- 0\n" });
    }
    s.push_str("t:\n");
    for d in 1..DEPTH {
        s.push_str(&" ".repeat(d));
        s.push_str("k:\n");
    }
    s.push_str(&" ".repeat(DEPTH));
    s.push_str("z: 1\n");
    s
}

#[test]
fn edits_over_the_size_limit_do_not_build_the_text() {
    refused_edits(SIZE);
}

#[test]
fn edits_indented_over_the_budget_do_not_build_the_text() {
    refused_edits(INDENT);
}

fn refused_edits(case: Case) {
    let v = deep();
    let text = deep_text();
    let mut peaks = Vec::new();
    let value_size = std::cell::Cell::new(0);
    let mut check =
        |name: &'static str, src: &str, edit: &mut dyn FnMut(&mut Document) -> String| {
            let max = 3 * value_size.get() + case.for_text;
            peaks.push((name, refused(name, src, case, edit), max));
        };
    for (name, value) in [("zeros", &v), ("lines", &text)] {
        println!("-- {name}");
        value_size.set(size_of(value));
        check("set", MAP, &mut |d| {
            err(d.get_mut("a").unwrap().set(value).map(|_| ()))
        });
        check("set_path", MAP, &mut |d| {
            err(d.set_path(path!["c", "d"], value).map(|_| ()))
        });
        check("set_root", MAP, &mut |d| err(d.set_root(value).map(|_| ())));
        check("first root", "", &mut |d| {
            err(d.set_root(value).map(|_| ()))
        });
        check("insert", MAP, &mut |d| {
            err(d.root_mut().unwrap().insert("c", value).map(|_| ()))
        });
        check("insert_entry_at", MAP, &mut |d| {
            err(d
                .root_mut()
                .unwrap()
                .insert_entry_at(0, "c", value)
                .map(|_| ()))
        });
        check("push", MAP, &mut |d| {
            err(d.get_mut("b").unwrap().push(value).map(|_| ()))
        });
        check("insert_at", MAP, &mut |d| {
            err(d.get_mut("b").unwrap().insert_at(0, value).map(|_| ()))
        });
        check("replace_at", MAP, &mut |d| {
            err(d.get_mut("b").unwrap().replace_at(0, value).map(|_| ()))
        });
        check("set_styled", MAP, &mut |d| {
            err(d
                .get_mut("a")
                .unwrap()
                .set_styled(value, NodeStyle::Literal)
                .map(|_| ()))
        });
        check("insert_styled", MAP, &mut |d| {
            err(d
                .root_mut()
                .unwrap()
                .insert_styled("c", value, NodeStyle::Folded)
                .map(|_| ()))
        });
        for (op, patch) in [
            ("patch add", PatchOp::add("/c", value.clone())),
            ("patch replace", PatchOp::replace("/a", value.clone())),
        ] {
            let patch = Patch::new(vec![patch]);
            check(op, MAP, &mut |d| match d.apply_patch(&patch) {
                Ok(()) => "accepted".into(),
                Err(e) => format!("{} {e}", code_of(&e.to_string())),
            });
        }
        let mut m = oneyaml::Mapping::new();
        m.insert(Value::from("c"), value.clone());
        let merge = MergePatch::new(Value::Mapping(m));
        check(
            "merge patch",
            MAP,
            &mut |d| match d.apply_merge_patch(&merge) {
                Ok(()) => "accepted".into(),
                Err(e) => format!("{} {e}", code_of(&e.to_string())),
            },
        );
    }
    // Copies and moves read their value from the document.
    for op in [
        "patch copy",
        "patch move",
        "insert_removed",
        "insert_removed comments",
    ] {
        let src = block_holding(op.ends_with("comments"));
        let source = size_of(&parse(&src, case).to_value().unwrap());
        let peak = if op.starts_with("patch") {
            let under = format!("/t{}/new", "/k".repeat(DEPTH - 1));
            let patch = Patch::new(vec![if op == "patch copy" {
                PatchOp::copy("/s", under)
            } else {
                PatchOp::move_value("/s", under)
            }]);
            refused(op, &src, case, |d| match d.apply_patch(&patch) {
                Ok(()) => "accepted".into(),
                Err(e) => format!("{} {e}", code_of(&e.to_string())),
            })
        } else {
            let mut doc = parse(&src, case);
            let removed = doc.root_mut().unwrap().remove("s").unwrap();
            let before = doc.to_string();
            let under = format!("t{}", ".k".repeat(DEPTH - 1));
            let mut target = doc.get_path_mut(under.as_str()).unwrap();
            let mut message = String::new();
            let peak = allocation_counter::measure(|| {
                message = match target.insert_removed(removed) {
                    Ok(_) => "accepted".into(),
                    Err(e) => err(Err(e.into_parts().0)),
                };
            })
            .bytes_max;
            println!("{op}: peak {peak} bytes: {message}");
            assert!(message.contains(case.code), "{op}: {message}");
            assert_eq!(doc.to_string(), before, "{op}");
            peak
        };
        peaks.push((op, peak, 3 * source + case.for_text));
    }
    let over: Vec<_> = peaks.iter().filter(|(_, p, max)| p > max).collect();
    for o in &over {
        println!("OVER {o:?}");
    }
    assert!(over.is_empty(), "(edit, peak, allowed): {over:?}");
}

/// The patch error carries the message of the edit refusal, not the code.
fn code_of(message: &str) -> &'static str {
    if message.contains(INDENT.code) {
        ""
    } else if message.contains("limit") || message.contains("max_document_size") {
        "Y2002"
    } else {
        ""
    }
}

/// Comment lines written again at a new column, new flow items on lines of
/// their own and copied blank lines: each multiplies, and is refused before
/// the text is built.
#[test]
fn lines_written_again_over_the_budget_are_not_built() {
    const LINES: usize = 20_000;
    // What an edit holds for each byte of a document of one-byte comments
    // (their handles and owners), far under the thousands of bytes each
    // would take written at the new column.
    const PER_BYTE: u64 = 600;
    let p = " ".repeat(4_000);
    let comments = "#\n".repeat(LINES);
    // More line breaks than the budget in one copy.
    let blanks = "\n".repeat(600_000);
    let one = || Value::from(vec![Value::from(1)]);
    let cases = [
        (
            "add before the first entry",
            format!("a:\n{p}  #\n{comments}{p}- 1\n"),
            vec![PatchOp::add("/a/0", one())],
        ),
        (
            "remove",
            format!("a:\n{p}- 0\n{p}-\n{p}    - 1\n{p}- 3\n{p}  #\n{comments}{p}- 2\n"),
            vec![PatchOp::remove("/a/2")],
        ),
        (
            "flow items",
            format!("a: [1,\n{p}# c\n{p}2]\n"),
            (0..2_000)
                .map(|i| PatchOp::add(format!("/a/{}", i + 1), Value::from(1)))
                .collect(),
        ),
        (
            "blank lines",
            format!("a:\n- 1\n{blanks}- 2\n"),
            (0..100)
                .map(|_| PatchOp::add("/a/1", Value::from(3)))
                .collect(),
        ),
    ];
    for (name, src, ops) in cases {
        let patch = Patch::new(ops);
        let peak = refused(name, &src, INDENT, |d| match d.apply_patch(&patch) {
            Ok(()) => "accepted".into(),
            Err(e) => format!("{} {e}", code_of(&e.to_string())),
        });
        let allowed = INDENT.for_text + PER_BYTE * src.len() as u64;
        assert!(peak <= allowed, "{name}: {peak} over {allowed}");
    }
    // The same through the edits of a removed entry and of a move.
    let src = format!("s:\n- 0\n-\n{comments}  x: 1\nt:\n{p}- 1\n");
    let mut doc = parse(&src, INDENT);
    let removed = doc.get_mut("s").unwrap().remove_at(1).unwrap();
    let before = doc.to_string();
    let mut message = String::new();
    let mut target = doc.get_mut("t").unwrap();
    let peak = allocation_counter::measure(|| {
        message = match target.insert_removed(removed) {
            Ok(_) => "accepted".into(),
            Err(e) => err(Err(e.into_parts().0)),
        };
    })
    .bytes_max;
    assert!(message.contains(INDENT.code), "{message}");
    assert_eq!(doc.to_string(), before);
    let allowed = INDENT.for_text + PER_BYTE * src.len() as u64;
    assert!(peak <= allowed, "insert_removed: {peak} over {allowed}");

    let src = format!("a:\n{p}  #\n{comments}{p}- 3\n{p}- z: 1\n");
    let peak = refused("move_entry", &src, INDENT, |d| {
        err(d.get_mut("a").unwrap().move_entry(1, 0))
    });
    let allowed = INDENT.for_text + PER_BYTE * src.len() as u64;
    assert!(peak <= allowed, "move_entry: {peak} over {allowed}");
}
