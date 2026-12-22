//! Edits that ask for a style, and inserting a mapping entry at a position.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects
)]

mod work;

use oneyaml::{
    Document, EditError, NodeMut, NodeStyle, Path, ScalarStyle, StyleRequest, Value, path,
};

const STYLES: [NodeStyle; 7] = [
    NodeStyle::Plain,
    NodeStyle::SingleQuoted,
    NodeStyle::DoubleQuoted,
    NodeStyle::Literal,
    NodeStyle::Folded,
    NodeStyle::Block,
    NodeStyle::Flow,
];

/// Strings at least one style cannot hold, and ordinary ones.
const STRINGS: &[&str] = &[
    "",
    "word",
    "two words",
    " lead",
    "trail ",
    "tab\there",
    "\tfirst",
    "bell\u{7}",
    "sep\u{2028}x",
    "bom\u{feff}",
    "cr\r\nlf",
    "\n",
    "\n\n",
    "a\n",
    "a",
    "a\nb",
    "a\nb\n",
    "a\nb\n\n\n",
    "a\n\nb\n",
    "\na\n",
    " indented\nfirst\n",
    "x\n  more\n\n  more\nback\n",
    "x\n\ty\nz",
    "  \nafter spaces\n",
    "a \n b \n",
    "a\n \n",
    "yes",
    "123",
    "null",
    "~",
    "- a",
    "a: b",
    "a #c",
    "key:",
    "[x]",
    "a,b",
    "{y}",
    "---",
    "... x",
    "<<",
    "*a",
    "&a",
    "!t",
    "|",
    "> x",
    "'q'",
    "\"q\"",
    "it's",
    "é ☃",
];

fn parse(text: &str) -> Document {
    Document::parse(text).unwrap_or_else(|e| panic!("{e}: {text:?}"))
}

fn value(doc: &Document) -> Value {
    doc.to_value().unwrap()
}

fn read(text: &str) -> Value {
    value(&parse(text))
}

/// The style the scalar at `path` is written in.
fn style_at(text: &str, path: &Path) -> ScalarStyle {
    parse(text)
        .get_path(path)
        .unwrap()
        .as_scalar()
        .unwrap()
        .style()
}

fn edited(src: &str, edit: impl FnOnce(&mut NodeMut<'_>)) -> String {
    let mut doc = parse(src);
    edit(&mut doc.root_mut().unwrap());
    let text = doc.to_string();
    assert_eq!(value(&doc), read(&text), "{src:?} -> {text:?}");
    text
}

#[test]
fn each_scalar_style_on_each_edit() {
    use NodeStyle::{DoubleQuoted, Folded, Literal, Plain, SingleQuoted};
    let cases = [
        (Plain, "w", "k: w\n"),
        (SingleQuoted, "w", "k: 'w'\n"),
        (DoubleQuoted, "w", "k: \"w\"\n"),
        (Literal, "w", "k: |-\n  w\n"),
        (Folded, "w", "k: >-\n  w\n"),
        (Literal, "a\nb\n", "k: |\n  a\n  b\n"),
        (Folded, "a\nb\n", "k: >\n  a\n\n  b\n"),
        (Plain, "123", "k: '123'\n"),
        (Plain, "a\nb", "k: \"a\\nb\"\n"),
        (SingleQuoted, "a\nb", "k: \"a\\nb\"\n"),
        (Literal, "", "k: \"\"\n"),
        (Folded, "\n", "k: \"\\n\"\n"),
        (Literal, "bell\u{7}", "k: \"bell\\a\"\n"),
    ];
    for (style, text, want) in cases {
        let set = edited("k: 0\n", |r| {
            r.insert_styled("k", text, style).unwrap();
        });
        assert_eq!(set, want, "{style:?} {text:?}");
        let insert = edited("a: 0\n", |r| {
            r.insert_styled("k", text, style).unwrap();
        });
        assert_eq!(insert, format!("a: 0\n{want}"), "{style:?} {text:?}");
        let at = edited("z: 0\n", |r| {
            r.insert_entry_at_styled(0, "k", text, style).unwrap();
        });
        // A kept scalar's trailing lines would run into the next entry
        // only if they were not its own.
        assert_eq!(at, format!("{want}z: 0\n"), "{style:?} {text:?}");
        let item = want.replacen("k:", "-", 1);
        let push = edited("- 0\n", |r| {
            r.push_styled(text, style).unwrap();
        });
        assert_eq!(push, format!("- 0\n{item}"), "{style:?} {text:?}");
        let insert_at = edited("- 0\n", |r| {
            r.insert_at_styled(0, text, style).unwrap();
        });
        assert_eq!(insert_at, format!("{item}- 0\n"), "{style:?} {text:?}");
        let replace = edited("- 0\n", |r| {
            r.replace_at_styled(0, text, style).unwrap();
        });
        assert_eq!(replace, item, "{style:?} {text:?}");
    }
}

#[test]
fn every_string_in_every_style_and_place() {
    let sources = [
        // (document, path of the node set)
        ("old\n", Path::new()),
        ("--- old\n", Path::new()),
        ("k: old # c\nz: 1\n", path!["k"]),
        ("k:\n  - old\n  - x\nz: 1\n", path!["k", 0]),
        ("- - old\n- x\n", path![0, 0]),
        ("k: [old, x]\nz: 1\n", path!["k", 0]),
        ("k: {a: old}\nz: 1\n", path!["k", "a"]),
        ("? k\n: old\nz: 1\n", path!["k"]),
        ("k: |-\n  old\n  text\nz: 1\n", path!["k"]),
    ];
    for (src, at) in &sources {
        for text in STRINGS {
            for style in STYLES {
                let mut doc = parse(src);
                let done = doc.get_path_mut(at).unwrap().set_styled(text, style);
                let out = doc.to_string();
                if let Err(e) = done {
                    panic!("{src:?} {text:?} {style:?}: {e}");
                }
                assert_eq!(
                    read(&out).get_path_value(at),
                    Some(&Value::from(*text)),
                    "{src:?} {text:?} {style:?} -> {out:?}"
                );
                // Only the node's own text changed.
                let mut same = parse(&out);
                same.get_path_mut(at).unwrap().set("old").unwrap();
                assert_eq!(value(&same).get_path_value(at), Some(&Value::from("old")));
            }
        }
    }
}

trait ByPath {
    fn get_path_value(&self, path: &Path) -> Option<&Value>;
}

impl ByPath for Value {
    fn get_path_value(&self, path: &Path) -> Option<&Value> {
        use oneyaml::PathSegment;
        path.segments().iter().try_fold(self, |v, s| match s {
            PathSegment::Key(k) => v.get(k.as_str()),
            PathSegment::Index(i) => v.get(*i),
            _ => None,
        })
    }
}

#[test]
fn a_style_that_holds_the_string_is_the_one_written() {
    for text in ["word", "two words", "it's", "é ☃"] {
        for style in [
            ScalarStyle::Plain,
            ScalarStyle::SingleQuoted,
            ScalarStyle::DoubleQuoted,
            ScalarStyle::Literal,
            ScalarStyle::Folded,
        ] {
            let out = edited("k: 0\n", |r| {
                r.insert_styled("k", text, style).unwrap();
            });
            assert_eq!(style_at(&out, &path!["k"]), style, "{text:?} {out:?}");
        }
    }
}

#[test]
fn other_scalars_stay_what_they_are() {
    for v in [
        Value::Null,
        Value::from(true),
        Value::from(7),
        Value::from(1.5),
    ] {
        for style in STYLES {
            let out = edited("- 0\n", |r| {
                r.push_styled(&v, style).unwrap();
            });
            assert_eq!(read(&out).get(1), Some(&v), "{style:?} {out:?}");
        }
    }
}

#[test]
fn collections_in_block_and_flow() {
    let list: Value = vec![Value::from("a"), Value::from("b")].into();
    let flow = edited("k: 0\n", |r| {
        r.insert_styled("k", &list, NodeStyle::Flow).unwrap();
    });
    assert_eq!(flow, "k: [a, b]\n");
    let block = edited("k: [x]\n", |r| {
        r.insert_styled("k", &list, NodeStyle::Block).unwrap();
    });
    assert_eq!(block, "k:\n  - a\n  - b\n");
    let in_flow = edited("[x]\n", |r| {
        r.push_styled(&list, NodeStyle::Block).unwrap();
    });
    assert_eq!(in_flow, "[x, [a, b]]\n");
    let item = edited("- x\n", |r| {
        r.push_styled(&list, NodeStyle::Flow).unwrap();
    });
    assert_eq!(item, "- x\n- [a, b]\n");
    let anchored = edited("k: &a\n  - x\nz: *a\n", |r| {
        r.insert_styled("k", &list, NodeStyle::Flow).unwrap();
    });
    assert_eq!(anchored, "k: &a [a, b]\nz: *a\n");
    let root = edited("- x\n", |r| {
        r.set_styled(&list, NodeStyle::Flow).unwrap();
    });
    assert_eq!(root, "[a, b]\n");
    let empty = edited("k: 0\n", |r| {
        r.insert_styled("k", Value::Sequence(Vec::new().into()), NodeStyle::Block)
            .unwrap();
    });
    assert_eq!(empty, "k: []\n");
}

#[test]
fn nodes_inside_a_value() {
    let v: Value =
        oneyaml::from_str("{cmds: [one, \"two\\nmore\\n\"], env: {A: x}, 80: y}").unwrap();
    let styles = StyleRequest::new()
        .at(path!["cmds", 0], NodeStyle::Literal)
        .at(path!["cmds", 1], NodeStyle::Folded)
        .at(path!["env"], NodeStyle::Flow)
        .at(path!["env", "A"], NodeStyle::DoubleQuoted)
        .at(path![80], NodeStyle::SingleQuoted)
        .at(path!["absent", 3], NodeStyle::Flow);
    let want = "cmds:\n    - |-\n      one\n    - >\n      two\n\n      more\n  env: {A: \"x\"}\n  80: 'y'\n";
    let out = edited("a: 0\n", |r| {
        r.insert_styled("k", &v, styles.clone()).unwrap();
    });
    assert_eq!(read(&out).get("k"), Some(&v), "{out:?}");
    assert!(
        out.contains("env: {A: \"x\"}") && out.contains("80: 'y'"),
        "{out:?}"
    );
    assert!(
        out.contains("- |-") && out.contains("- >"),
        "{out:?}; like {want:?}"
    );
    // Inside a flow collection block scalars become quoted text.
    let flow = edited("[]\n", |r| {
        r.push_styled(&v, styles.clone()).unwrap();
    });
    assert_eq!(read(&flow).get(0), Some(&v), "{flow:?}");
    let collected: StyleRequest = [(path![0], NodeStyle::Literal)].into_iter().collect();
    let tagged: Value = oneyaml::from_str("[!t a]").unwrap();
    let out = edited("k: 0\n", |r| {
        r.insert_styled("k", &tagged, collected).unwrap();
    });
    assert_eq!(out, "k:\n  - !t |-\n    a\n");
}

#[test]
fn an_empty_request_is_the_plain_edit() {
    for text in STRINGS {
        let plain = edited("a: 'q'\nz: 1\n", |r| {
            r.insert("a", text).unwrap();
            r.insert("b", [text]).unwrap();
        });
        let styled = edited("a: 'q'\nz: 1\n", |r| {
            r.insert_styled("a", text, StyleRequest::new()).unwrap();
            r.insert_styled("b", [text], StyleRequest::new()).unwrap();
        });
        assert_eq!(plain, styled);
        // The request does not outlive its edit.
        let after = edited("a: 'q'\nz: 1\n", |r| {
            r.insert_styled("z", "x", NodeStyle::DoubleQuoted).unwrap();
            r.insert("a", text).unwrap();
            r.insert("b", [text]).unwrap();
        });
        assert_eq!(after, plain.replace("z: 1", "z: \"x\""));
    }
}

#[test]
fn setting_the_same_value_restyles_only_when_asked_otherwise() {
    let src = "a: \"w\" # c\nb: [ 1,  2 ] # d\nc: |-\n  w\nd:\n- 1 # one\n";
    let same = edited(src, |r| {
        r.insert_styled("a", "w", NodeStyle::DoubleQuoted).unwrap();
        r.insert_styled("b", [1, 2], NodeStyle::Flow).unwrap();
        r.insert_styled("c", "w", NodeStyle::Literal).unwrap();
        r.insert_styled("d", [1], NodeStyle::Block).unwrap();
    });
    assert_eq!(same, src);
    let restyled = edited("a: \"w\" # c\n", |r| {
        r.insert_styled("a", "w", NodeStyle::SingleQuoted).unwrap();
    });
    assert_eq!(restyled, "a: 'w' # c\n");
    let collection = edited("b: [1, 2]\n", |r| {
        r.insert_styled("b", [1, 2], NodeStyle::Block).unwrap();
    });
    assert_eq!(collection, "b:\n  - 1\n  - 2\n");
    // A plain string that cannot be plain keeps its quotes.
    let cannot = edited("a: \"1\"\n", |r| {
        r.insert_styled("a", "1", NodeStyle::Plain).unwrap();
    });
    assert_eq!(cannot, "a: \"1\"\n");
    let nested = edited("a:\n  - x\n", |r| {
        r.insert_styled(
            "a",
            ["x"],
            StyleRequest::new().at(path![0], NodeStyle::SingleQuoted),
        )
        .unwrap();
    });
    assert_eq!(nested, "a:\n  - 'x'\n");
}

#[test]
fn inserting_at_a_position() {
    let src = "# head\na: 1 # one\n\n# two\nb: 2\n";
    let wants = [
        "# head\nk: v\na: 1 # one\n\n# two\nb: 2\n",
        "# head\na: 1 # one\n\nk: v\n\n# two\nb: 2\n",
        "# head\na: 1 # one\n\n# two\nb: 2\nk: v\n",
    ];
    for (index, want) in wants.iter().enumerate() {
        let out = edited(src, |r| {
            r.insert_entry_at(index, "k", "v").unwrap();
        });
        assert_eq!(read(&out), read(want), "{out:?}");
        for comment in ["# head", "# one", "# two"] {
            assert!(out.contains(comment), "{out:?}");
        }
    }
    let flow = edited("{a: 1, b: 2}\n", |r| {
        r.insert_entry_at(1, 80, "v").unwrap();
    });
    assert_eq!(flow, "{a: 1, 80: v, b: 2}\n");

    let mut doc = parse(src);
    let mut root = doc.root_mut().unwrap();
    assert!(matches!(
        root.insert_entry_at(0, "b", 3),
        Err(EditError::KeyExists { .. })
    ));
    assert!(matches!(
        root.insert_entry_at_styled(3, "k", 3, NodeStyle::Plain),
        Err(EditError::IndexOutOfBounds {
            index: 3,
            len: 2,
            ..
        })
    ));
    assert!(matches!(
        root.insert_entry_at(0, Value::Sequence(Vec::new().into()), 3),
        Err(EditError::Unsupported { .. })
    ));
    let id = root.id();
    assert_eq!(doc.to_string(), src);
    let mut list = parse("- 1\n");
    assert!(matches!(
        list.root_mut().unwrap().insert_entry_at(0, "k", 1),
        Err(EditError::NotAMapping { .. })
    ));
    assert!(
        matches!(
            list.node_mut(id),
            Err(EditError::StaleNode | EditError::WrongDocument)
        ) || list.node_mut(id).is_ok()
    );
}

/// A small generator with a fixed seed.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    fn string(&mut self) -> Value {
        Value::from(STRINGS[self.below(STRINGS.len())])
    }

    fn value(&mut self, depth: usize) -> Value {
        match self.below(if depth == 0 { 4 } else { 7 }) {
            0 => Value::from(self.below(100) as u64),
            1..=3 => self.string(),
            4 => (0..self.below(4))
                .map(|_| self.value(depth - 1))
                .collect::<Vec<_>>()
                .into(),
            _ => {
                let mut m = oneyaml::Mapping::new();
                for i in 0..self.below(4) {
                    m.insert(Value::from(format!("k{i}")), self.value(depth - 1));
                }
                Value::Mapping(m)
            }
        }
    }

    /// Styles for some nodes of `v`.
    fn styles(&mut self, v: &Value) -> StyleRequest {
        let mut request = StyleRequest::new();
        let mut stack = vec![(Path::new(), v)];
        while let Some((at, v)) = stack.pop() {
            if self.below(3) > 0 {
                request = request.at(at.clone(), STYLES[self.below(STYLES.len())]);
            }
            match v {
                Value::Sequence(s) => {
                    for (i, x) in s.iter().enumerate() {
                        stack.push((at.clone().with_index(i), x));
                    }
                }
                Value::Mapping(m) => {
                    for (k, x) in m.iter() {
                        stack.push((at.clone().with_key(k.as_str().unwrap()), x));
                    }
                }
                _ => {}
            }
        }
        request
    }
}

/// The paths of the collections and of every node of `v`.
fn paths(v: &Value) -> Vec<Path> {
    let mut all = Vec::new();
    let mut stack = vec![(Path::new(), v)];
    while let Some((at, v)) = stack.pop() {
        all.push(at.clone());
        match v {
            Value::Sequence(s) => {
                for (i, x) in s.iter().enumerate() {
                    stack.push((at.clone().with_index(i), x));
                }
            }
            Value::Mapping(m) => {
                for (k, x) in m.iter() {
                    stack.push((at.clone().with_key(k.as_str().unwrap()), x));
                }
            }
            _ => {}
        }
    }
    all
}

fn at_mut<'v>(mut v: &'v mut Value, path: &Path) -> &'v mut Value {
    use oneyaml::PathSegment;
    for segment in path.segments() {
        v = match (v, segment) {
            (Value::Sequence(s), PathSegment::Index(i)) => s.get_mut(*i).unwrap(),
            (Value::Mapping(m), PathSegment::Key(k)) => {
                m.get_mut(&Value::from(k.as_str())).unwrap()
            }
            _ => unreachable!(),
        };
    }
    v
}

/// Whether `new` is `old` with one run of text put in.
fn only_inserted(old: &str, new: &str) -> bool {
    let (a, b) = (old.as_bytes(), new.as_bytes());
    let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suffix = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take_while(|(x, y)| x == y);
    b.len() >= a.len() && prefix + suffix.count() >= a.len()
}

#[test]
fn generated_documents_values_and_styles() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let rounds: usize = std::env::var("STYLED_ROUNDS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(4000);
    let (mut done, mut refused) = (0usize, 0usize);
    for round in 0..rounds {
        // A document, sometimes with flow parts.
        let mut start = rng.value(3);
        if !matches!(start, Value::Sequence(_) | Value::Mapping(_)) {
            start = vec![start, rng.value(2)].into();
        }
        let mut doc = parse("0\n");
        let shape = if rng.below(2) == 0 {
            StyleRequest::new()
        } else {
            rng.styles(&start)
        };
        doc.root_mut().unwrap().set_styled(&start, shape).unwrap();
        let src = doc.to_string();
        let mut doc = parse(&src);
        let mut model = value(&doc);
        assert_eq!(model, start, "round {round}: {src:?}");

        let all = paths(&model);
        let at = all[rng.below(all.len())].clone();
        let new = rng.value(2);
        let styles = rng.styles(&new);
        let what = format!("round {round}: {src:?} {at:?} {new:?} {styles:?}");
        let span = doc.get_path(&at).unwrap().span();
        let mut node = doc.get_path_mut(&at).unwrap();
        let target = at_mut(&mut model, &at);
        let mut inserted = false;
        let result = match target {
            Value::Sequence(s) if rng.below(2) == 0 => {
                inserted = true;
                let i = rng.below(s.len() + 1);
                s.insert_at(i, new.clone()).unwrap();
                if i + 1 == s.len() && rng.below(2) == 0 {
                    node.push_styled(&new, styles).map(drop)
                } else {
                    node.insert_at_styled(i, &new, styles).map(drop)
                }
            }
            Value::Mapping(m) if rng.below(2) == 0 => {
                inserted = true;
                let i = rng.below(m.len() + 1);
                let mut next = oneyaml::Mapping::new();
                for (n, (k, v)) in m.iter().enumerate() {
                    if n == i {
                        next.insert(Value::from("new"), new.clone());
                    }
                    next.insert(k.clone(), v.clone());
                }
                next.insert(Value::from("new"), new.clone());
                let order: Vec<Value> = next.iter().map(|(k, _)| k.clone()).collect();
                *m = next;
                let r = node
                    .insert_entry_at_styled(i, "new", &new, styles)
                    .map(drop);
                if r.is_ok() {
                    let keys: Vec<Value> = node
                        .get()
                        .unwrap()
                        .as_mapping()
                        .unwrap()
                        .iter()
                        .map(|(k, _)| Value::from(k.as_str().unwrap()))
                        .collect();
                    assert_eq!(keys, order, "{what}");
                }
                r
            }
            _ => {
                *target = new.clone();
                node.set_styled(&new, styles).map(drop)
            }
        };
        let out = doc.to_string();
        if let Err(e) = result {
            assert_eq!(out, src, "{what}: {e}");
            refused += 1;
            continue;
        }
        done += 1;
        assert_eq!(read(&out), model, "{what} -> {out:?}");
        assert_eq!(value(&doc), model, "{what} -> {out:?}");
        // The bytes outside the edited span.
        if inserted {
            // (An empty collection is filled between its brackets.)
            assert!(only_inserted(&src, &out), "{what} -> {out:?}");
        } else {
            let head = src[..span.start()].trim_end_matches([' ', '\n']);
            let tail = src[span.end()..].trim_start_matches('\n');
            assert!(out.starts_with(head), "{what} -> {out:?}");
            assert!(out.ends_with(tail), "{what} -> {out:?}");
        }
    }
    assert!(done > rounds * 9 / 10, "{done} done, {refused} refused");
}

#[test]
fn a_styled_edit_does_not_scan_the_document() {
    let styles = StyleRequest::new().at(path![0], NodeStyle::Literal);
    let steps = |entries: usize| {
        let src: String = (0..entries).map(|i| format!("k{i}: [a, b]\n")).collect();
        let mut doc = parse(&src);
        let middle = format!("k{}", entries / 2);
        // The first edit and the first lookup build what later ones reuse.
        doc.get_mut("k0").unwrap().set("x").unwrap();
        doc.get_mut(middle.as_str()).unwrap().set("x").unwrap();
        work::of(|| {
            let mut v = doc.get_mut(middle.as_str()).unwrap();
            v.set_styled(["y", "z"], styles.clone()).unwrap();
            v.push_styled("w\n", NodeStyle::Folded).unwrap();
            v.insert_at_styled(0, "w", NodeStyle::DoubleQuoted).unwrap();
            v.replace_at_styled(0, "v", NodeStyle::SingleQuoted)
                .unwrap();
            v.set_styled(["y"], NodeStyle::Flow).unwrap();
            let mut root = doc.root_mut().unwrap();
            root.insert_styled("new", ["n"], NodeStyle::Flow).unwrap();
            root.insert_entry_at_styled(1, "at", "n\n", NodeStyle::Literal)
                .unwrap();
        })
    };
    let (small, large) = (steps(200), steps(20_000));
    assert!(
        work::ratio("styled edits", small, large) < 2.0,
        "{small} then {large}"
    );
}
