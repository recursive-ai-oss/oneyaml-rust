//! `Limits::max_document_size` is a limit on the edited text, to the byte:
//! giving up early on a text that is too long refuses nothing that fits, and
//! a text that fits is written the same under every larger limit.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

use oneyaml::{Document, EditError, Limits, NodeStyle, Settings, Value, path};

type Edit = fn(&mut Document, &Value) -> Result<(), EditError>;

const EDITS: [(&str, Edit); 7] = [
    ("set", |d, v| d.get_mut("a")?.set(v).map(|_| ())),
    ("set_path", |d, v| d.set_path(path!["b", 0], v).map(|_| ())),
    ("set_root", |d, v| d.set_root(v).map(|_| ())),
    ("insert", |d, v| {
        d.root_mut().unwrap().insert("c", v).map(|_| ())
    }),
    ("push", |d, v| d.get_mut("b")?.push(v).map(|_| ())),
    ("insert_at", |d, v| {
        d.get_mut("b")?.insert_at(0, v).map(|_| ())
    }),
    ("set_styled", |d, v| {
        d.get_mut("a")?
            .set_styled(v, NodeStyle::Literal)
            .map(|_| ())
    }),
];

fn edited(src: &str, limit: usize, edit: Edit, v: &Value) -> Result<String, String> {
    let settings = Settings::new().limits(Limits::new().max_document_size(limit));
    let mut doc = Document::parse_with(src, &settings).unwrap();
    match edit(&mut doc, v) {
        Ok(()) => Ok(doc.to_string()),
        Err(e) => {
            assert_eq!(doc.to_string(), src);
            Err(e.to_string())
        }
    }
}

#[test]
fn a_text_that_just_fits_is_accepted() {
    let values: [Value; 3] = [
        oneyaml::from_str("[[[[0, 1, 2]]], {k: {k: [3]}}]").unwrap(),
        oneyaml::from_str(&format!("[[[\"{}\"]]]", "x\\n".repeat(3000))).unwrap(),
        Value::from("y".repeat(5000)),
    ];
    // A long document: what stays in it counts against the limit too.
    let comments = "# filler\n".repeat(600);
    for nl in ["\n", "\r\n"] {
        let src = format!("a: 1\nb:\n- 2\n{comments}").replace('\n', nl);
        for v in &values {
            for (name, edit) in EDITS {
                let want = edited(&src, usize::MAX, edit, v).unwrap();
                // (A block scalar is spliced in with a line break it then
                // gives up, so it needs room for that break too.)
                let fits = want.len() + nl.len();
                assert_eq!(edited(&src, fits, edit, v), Ok(want.clone()), "{name}");
                if want.len() > src.len() {
                    match edited(&src, want.len() - 1, edit, v) {
                        // A style that does not fit gives way to one that
                        // does.
                        Ok(other) if name == "set_styled" => {
                            assert!(other.len() < want.len(), "{name}");
                            assert_eq!(read(&other), read(&want), "{name}");
                        }
                        got => {
                            let e = got.unwrap_err();
                            assert!(e.contains("Y2002"), "{name}: {e}");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn a_move_that_just_fits_is_accepted() {
    // Moving a removed entry deeper re-indents it.
    let src = format!("s:\n{}t:\n  u:\n    z: 1\n", "# c\n- 0\n".repeat(400));
    let run = |limit: usize| {
        let settings = Settings::new().limits(Limits::new().max_document_size(limit));
        let mut doc = Document::parse_with(&src, &settings).unwrap();
        let removed = doc.root_mut().unwrap().remove("s").unwrap();
        let mut target = doc.get_path_mut("t.u").unwrap();
        match target.insert_removed(removed) {
            Ok(_) => Ok(doc.to_string()),
            Err(e) => Err(e.error().to_string()),
        }
    };
    let want = run(usize::MAX).unwrap();
    assert!(want.len() > src.len());
    assert_eq!(run(want.len()), Ok(want.clone()));
    assert!(run(want.len() - 1).unwrap_err().contains("Y2002"));
}

fn read(text: &str) -> Value {
    oneyaml::from_str(text).unwrap()
}

/// Every limit from the document's size up: once one accepts the edit, each
/// larger one accepts it too, with the same bytes. (An edit of several steps
/// may need more room than its result.) A styled edit has `other` checks: under
/// a limit its text does not fit, it may be written another way, which they
/// check. Returns the text written without a limit.
fn sweep(
    name: &str,
    src: &str,
    edit: &dyn Fn(&mut Document) -> Result<(), String>,
    other: Option<&dyn Fn(&str)>,
) -> String {
    let run = |limit: usize| {
        let settings = Settings::new().limits(Limits::new().max_document_size(limit));
        let mut doc = Document::parse_with(src, &settings).unwrap();
        edit(&mut doc)
            .map(|()| doc.to_string())
            .inspect_err(|_| assert_eq!(doc.to_string(), src, "{name}"))
    };
    let want = run(usize::MAX).unwrap();
    let top = want.len().max(src.len()) + 4000;
    let near = want.len().saturating_sub(8)..want.len() + 8;
    let mut accepted = false;
    let mut limits: Vec<usize> = (src.len()..top)
        .step_by((top / 80).max(97))
        .chain(near)
        .collect();
    limits.retain(|l| *l >= src.len());
    limits.sort_unstable();
    for limit in limits {
        match run(limit) {
            Ok(text) => {
                match other {
                    Some(check) if text != want && limit <= want.len() + 1 => {
                        assert!(text.len() <= limit, "{name} at {limit}");
                        check(&text);
                    }
                    _ => assert!(text == want, "{name} at {limit}: {} bytes", text.len()),
                }
                accepted = true;
            }
            Err(e) => {
                assert!(
                    !accepted,
                    "{name}: refused at {limit} after being accepted: {e}"
                );
                assert!(e.contains("Y2002"), "{name} at {limit}: {e}");
            }
        }
    }
    assert!(accepted, "{name}");
    want
}

fn text<T>(r: Result<T, EditError>) -> Result<(), String> {
    r.map(|_| ()).map_err(|e| e.to_string())
}

#[test]
fn a_styled_edit_is_written_as_asked_or_refused() {
    let entries: String = (0..1000)
        .map(|i| format!("\"a,{i:04}\": \"p,q\"\n"))
        .collect();
    let map: Value = oneyaml::from_str(&entries).unwrap();
    let seq = Value::from(vec![Value::from("p,q"); 1000]);
    for value in [&map, &seq] {
        for style in [
            NodeStyle::Flow,
            NodeStyle::Block,
            NodeStyle::DoubleQuoted,
            NodeStyle::Literal,
            NodeStyle::Folded,
        ] {
            for (src, at, alias) in [
                ("- &x old\n- *x\n", path![0], path![1]),
                ("k: &x old\nl: *x\n", path!["k"], path!["l"]),
            ] {
                // The anchor still names the whole value.
                let check = |text: &str| {
                    let doc = Document::parse(text).unwrap();
                    for p in [&at, &alias] {
                        let got = doc.get_path(p).unwrap().deserialize::<Value>();
                        assert!(got.is_ok_and(|v| &v == value), "{style:?}: {text:.200}");
                    }
                };
                let edit = |d: &mut Document| {
                    text(
                        d.get_path_mut(&at)
                            .and_then(|mut n| n.set_styled(value, style).map(|_| ())),
                    )
                };
                check(&sweep(&format!("{style:?}"), src, &edit, Some(&check)));
            }
        }
    }
}

#[test]
fn plain_edits_accept_the_same_bytes_under_every_larger_limit() {
    let value: Value =
        oneyaml::from_str(&format!("[[[{{k: \"{}\"}}]]]", "x\\n".repeat(500))).unwrap();
    let src = "a: 1\nb:\n- 2\n";
    for (name, edit) in EDITS {
        let edit = |d: &mut Document| text(edit(d, &value));
        let free = Document::parse(src).map(|mut d| edit(&mut d).map(|()| d.to_string()));
        let want = read(&free.unwrap().unwrap());
        let holds = |text: &str| assert_eq!(read(text), want, "{name}");
        let other: Option<&dyn Fn(&str)> = if name == "set_styled" {
            Some(&holds)
        } else {
            None
        };
        sweep(name, src, &edit, other);
    }
}

#[test]
fn an_insertion_that_rewrites_comment_lines_is_monotonic() {
    // Above the first entry, comments indented far: below a new entry they
    // are written at its column.
    let src = format!("{}a: 1\n", "                    # c\n".repeat(300));
    let value: Value = oneyaml::from_str(&format!("{{k: {}}}", "y".repeat(3000))).unwrap();
    let want = sweep(
        "insert before comments",
        &src,
        &|d| text(d.root_mut().unwrap().insert_entry_at(0, "n", &value)),
        None,
    );
    assert!(want.contains("\n# c\n"), "the comments moved to column 0");
}

#[test]
fn a_move_to_a_shallower_column_that_just_fits_is_accepted() {
    let mut src = String::from("pad: 1\n");
    for d in 0..20 {
        src.push_str(&" ".repeat(d));
        src.push_str("d:\n");
    }
    let col = " ".repeat(20);
    src.push_str(&format!("{col}s:\n"));
    for _ in 0..1000 {
        src.push_str(&format!("{col}# c\n{col}- - 0\n{col}  - 1\n"));
    }
    src.push_str(&format!("{col}z: 1\n"));
    let deep = ["d"; 20].join(".");
    // The document grows between the removal and the re-insertion, so that
    // the re-inserted entry decides whether the result fits.
    let pad = Value::from("p".repeat(src.len()));
    let run = |limit: usize| {
        let settings = Settings::new().limits(Limits::new().max_document_size(limit));
        let mut doc = Document::parse_with(&src, &settings).unwrap();
        let removed = doc.get_path_mut(&deep).unwrap().remove("s").unwrap();
        doc.get_mut("pad").unwrap().set(&pad).unwrap();
        let mut root = doc.root_mut().unwrap();
        root.insert_removed(removed)
            .map(|_| ())
            .map_err(|e| e.error().to_string())?;
        Ok::<_, String>(doc.to_string())
    };
    let want = run(usize::MAX).unwrap();
    assert!(want.len() > src.len());
    assert_eq!(run(want.len()), Ok(want.clone()));
    assert!(run(want.len() - 1).unwrap_err().contains("Y2002"));
}

/// A retry that writes the old first entry's far-indented comment lines at
/// its column makes that text shorter. The room left for the new entry
/// counts that: a text that fits is accepted, with the same bytes.
#[test]
fn an_insertion_that_fits_once_comments_move_left_is_accepted() {
    let src = format!("{}a: 1\n", format!("{}# c\n", " ".repeat(20)).repeat(150));
    let value = "x\n".repeat(300);
    let run = |limits: Limits| {
        let mut doc = Document::parse_with(&src, &Settings::new().limits(limits)).unwrap();
        let mut root = doc.root_mut().unwrap();
        root.insert_entry_at_styled(0, "n", &value, NodeStyle::Block)
            .map(drop)
            .map(|()| doc.to_string())
    };
    let free = run(Limits::new()).unwrap();
    assert!(free.len() < src.len(), "{}", free.len());
    for max in [src.len(), src.len() + 1_050] {
        let got = run(Limits::new().max_document_size(max)).unwrap();
        assert_eq!(got, free, "{max}");
    }
}
