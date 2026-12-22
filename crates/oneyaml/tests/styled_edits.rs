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
    Document, EditError, NodeKind, NodeMut, NodeStyle, Path, ScalarStyle, StyleRequest, Value, path,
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
                let done = doc
                    .get_path_mut(at)
                    .unwrap()
                    .set_styled(text, style)
                    .map(drop);
                let out = doc.to_string();
                if let Err(e) = done {
                    panic!("{src:?} {text:?} {style:?}: {e}");
                }
                assert_eq!(
                    read(&out).get_path_value(at),
                    Some(&Value::from(*text)),
                    "{src:?} {text:?} {style:?} -> {out:?}"
                );
                // Only the node's own text changed: what is before and
                // after it is as it was.
                let span = parse(src).get_path(at).unwrap().span();
                let head = src[..span.start].trim_end_matches([' ', '\n']);
                let tail = src[span.end..].trim_start_matches('\n');
                // (A block scalar written over a commented line takes the
                // comment to its header.)
                let tail = tail.strip_prefix(" # c").unwrap_or(tail);
                assert!(
                    out.starts_with(head),
                    "{src:?} {text:?} {style:?} -> {out:?}"
                );
                assert!(out.ends_with(tail), "{src:?} {text:?} {style:?} -> {out:?}");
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
    let want = "a: 0\nk:\n  cmds:\n    - |-\n      one\n    - >\n      two\n\n      more\n  env: {A: \"x\"}\n  80: 'y'\n";
    let out = edited("a: 0\n", |r| {
        r.insert_styled("k", &v, styles.clone()).unwrap();
    });
    assert_eq!(read(&out).get("k"), Some(&v), "{out:?}");
    assert_eq!(out, want);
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
        "k: v\n# head\na: 1 # one\n\n# two\nb: 2\n",
        "# head\na: 1 # one\nk: v\n\n# two\nb: 2\n",
        "# head\na: 1 # one\n\n# two\nb: 2\nk: v\n",
    ];
    for (index, want) in wants.iter().enumerate() {
        let out = edited(src, |r| {
            r.insert_entry_at(index, "k", "v").unwrap();
        });
        assert_eq!(out, *want);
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
    assert_eq!(doc.to_string(), src);
    let mut list = parse("- 1\n");
    assert!(matches!(
        list.root_mut().unwrap().insert_entry_at(0, "k", 1),
        Err(EditError::NotAMapping { .. })
    ));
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

    /// `src` with comment lines and same-line comments put in wherever
    /// they change no value.
    fn commented(&mut self, src: &str) -> String {
        let meaning = read(src);
        let mut lines: Vec<String> = src.split_inclusive('\n').map(str::to_owned).collect();
        for _ in 0..8 {
            let mut next = lines.clone();
            let i = self.below(next.len());
            if self.below(2) == 0 {
                let pad = " ".repeat(self.below(3) * 2);
                next.insert(i, format!("{pad}# c\n"));
            } else {
                let end = next[i].trim_end_matches('\n').len();
                next[i].insert_str(end, " # s");
            }
            let text = next.concat();
            let same =
                Document::parse(&text).is_ok_and(|d| d.to_value().is_ok_and(|v| v == meaning));
            if same {
                lines = next;
            }
        }
        lines.concat()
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
                        .map(|(k, _)| Value::from(k.text().into_owned()))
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
            let head = src[..span.start].trim_end_matches([' ', '\n']);
            let tail = src[span.end..].trim_start_matches('\n');
            assert!(out.starts_with(head), "{what} -> {out:?}");
            assert!(out.ends_with(tail), "{what} -> {out:?}");
        }
    }
    assert_eq!((done, refused), (rounds, 0));
}

/// The steps of each edit on a document of `entries` entries: styled when
/// `styled`, else the plain edit writing the same kind of text.
fn edit_steps(entries: usize, styled: bool) -> Vec<u64> {
    let style = |s: NodeStyle| {
        if styled {
            s.into()
        } else {
            StyleRequest::new()
        }
    };
    let src: String = (0..entries).map(|i| format!("k{i}: [a, b]\n")).collect();
    let src = format!("{src}list:\n- a\n- b\n");
    let mut doc = parse(&src);
    // The first edit builds what later ones reuse.
    doc.get_mut("list").unwrap().push("c").unwrap();
    let mut steps = Vec::new();
    // Lookups are not counted: the handle is taken first.
    let mut list = doc.get_mut("list").unwrap();
    steps.push(work::of(|| {
        list.push_styled("w", style(NodeStyle::DoubleQuoted))
            .unwrap();
    }));
    steps.push(work::of(|| {
        list.insert_at_styled(1, "w\n", style(NodeStyle::Folded))
            .unwrap();
    }));
    steps.push(work::of(|| {
        list.replace_at_styled(0, "v", style(NodeStyle::SingleQuoted))
            .unwrap();
    }));
    steps.push(work::of(|| {
        list.set_styled(["y"], style(NodeStyle::Flow)).unwrap();
    }));
    let mut root = doc.root_mut().unwrap();
    steps.push(work::of(|| {
        root.insert_styled("new", "n", style(NodeStyle::Plain))
            .unwrap();
    }));
    steps.push(work::of(|| {
        root.insert_entry_at_styled(1, "at", "n\n", style(NodeStyle::Literal))
            .unwrap();
    }));
    steps
}

#[test]
fn a_styled_edit_does_not_scan_the_document() {
    for entries in [200, 20_000] {
        let (styled, plain) = (edit_steps(entries, true), edit_steps(entries, false));
        // A requested block scalar also reads the layout around it, as a
        // multi-line string does, so no edit is charged more than its own
        // neighbourhood.
        for (i, (s, p)) in styled.iter().zip(&plain).enumerate() {
            assert!(
                *s <= p + p / 4 + 200,
                "edit {i}, {entries} entries: {styled:?} against {plain:?}"
            );
        }
    }
    // Appending and replacing a scalar cost the same whatever the size of the document.
    let (small, large) = (edit_steps(200, true), edit_steps(20_000, true));
    for i in [0, 2] {
        assert!(
            work::ratio("styled edits", small[i], large[i]) < 2.0,
            "edit {i}: {small:?} then {large:?}"
        );
    }
}

#[test]
fn anchors_aliases_and_tags() {
    let kept = edited("a: &x one # c\nb: *x\n", |r| {
        r.insert_styled("a", "two\n", NodeStyle::Literal).unwrap();
    });
    assert_eq!(kept, "a: &x | # c\n  two\nb: *x\n");
    let flow = edited("- &x\n  a: 1\n- *x\n", |r| {
        r.replace_at_styled(0, ["y"], NodeStyle::Flow).unwrap();
    });
    assert_eq!(flow, "- &x [y]\n- *x\n");
    let alias = edited("a: &x one\nb: *x\n", |r| {
        r.insert_styled("b", "one", NodeStyle::DoubleQuoted)
            .unwrap();
    });
    assert_eq!(alias, "a: &x one\nb: \"one\"\n");

    let mut doc = parse("a:\n  - &x one\nb: *x\n");
    let mut root = doc.root_mut().unwrap();
    assert!(matches!(
        root.insert_styled("a", ["two"], NodeStyle::Flow),
        Err(EditError::AnchorInUse { .. })
    ));
    assert_eq!(doc.to_string(), "a:\n  - &x one\nb: *x\n");
}

#[test]
fn line_breaks_markers_and_unusual_parents() {
    let crlf = edited("a: 1\r\n", |r| {
        r.insert_styled("b", "x\ny\n", NodeStyle::Folded).unwrap();
    });
    assert_eq!(crlf, "a: 1\r\nb: >\r\n  x\r\n\r\n  y\r\n");
    // At the root, readers disagree on indentation indicators.
    let root = edited("--- x\n", |r| {
        r.set_styled(" a\n", NodeStyle::Literal).unwrap();
    });
    assert_eq!(root, "--- \" a\\n\"\n");
    let nested = edited("k: x\n", |r| {
        r.insert_styled("k", " a\n", NodeStyle::Literal).unwrap();
    });
    assert_eq!(nested, "k: |2\n   a\n");
    let empty = edited("k: {}\n", |r| {
        r.insert_styled("k", ["a"], NodeStyle::Block).unwrap();
    });
    assert_eq!(empty, "k:\n  - a\n");
    let mut doc = parse("[a: b]\n");
    doc.root_mut()
        .unwrap()
        .get_index_mut(0)
        .unwrap()
        .insert_entry_at_styled(0, "c", "d\n", NodeStyle::Literal)
        .unwrap();
    assert_eq!(doc.to_string(), "[{c: \"d\\n\", a: b}]\n");
    let merged = edited("a: &a {x: 1}\nb:\n  <<: *a\n", |r| {
        r.insert_styled("c", "y", NodeStyle::SingleQuoted).unwrap();
    });
    assert!(merged.ends_with("c: 'y'\n"), "{merged:?}");
}

#[test]
fn handles_and_limits_are_as_for_plain_edits() {
    let mut doc = parse("a: [x]\n");
    let child = doc.get_path(path!["a", 0]).unwrap().id();
    doc.get_mut("a")
        .unwrap()
        .set_styled(["x"], NodeStyle::Block)
        .unwrap();
    assert!(matches!(doc.node_mut(child), Err(EditError::StaleNode)));

    let settings = oneyaml::Settings::new().max_depth(3);
    let mut doc = Document::parse_with("a: 1\n", &settings).unwrap();
    let deep: Value = oneyaml::from_str("[[[[1]]]]").unwrap();
    let mut root = doc.root_mut().unwrap();
    assert!(root.insert_styled("b", &deep, NodeStyle::Flow).is_err());
    assert!(root.insert_entry_at(0, "b", &deep).is_err());
    assert_eq!(doc.to_string(), "a: 1\n");
}

#[test]
fn comments_stay_with_their_owners() {
    let src = "# head\n\n# a\na: 1 # one\nl:\n  # x\n  - x # ex\n  # y\n  - y\n# foot\n";
    let comments = ["# head", "# a", "# one", "# x", "# ex", "# y", "# foot"];
    for style in STYLES {
        for text in STRINGS {
            let mut doc = parse(src);
            let mut list = doc.get_mut("l").unwrap();
            list.insert_at_styled(1, text, style).unwrap();
            let mut root = doc.root_mut().unwrap();
            root.insert_entry_at_styled(1, "k", text, style).unwrap();
            root.insert_styled("a", text, style).unwrap();
            let out = doc.to_string();
            assert_eq!(value(&doc), read(&out), "{text:?} {style:?} {out:?}");
            for c in comments {
                assert!(out.contains(c), "{c}: {text:?} {style:?} {out:?}");
            }
        }
    }
}

/// Every styled edit of a mapping or sequence under `l` / at the root,
/// writing `text`.
fn each_edit(
    doc: &mut Document,
    op: usize,
    text: &str,
    style: &StyleRequest,
) -> Result<(), EditError> {
    let style = style.clone();
    if op < 2 {
        let mut root = doc.root_mut()?;
        return match op {
            0 => root.insert_styled("a", text, style).map(drop),
            _ => root.insert_entry_at_styled(1, "new", text, style).map(drop),
        };
    }
    let mut list = doc.get_mut("l")?;
    match op {
        2 => list.push_styled(text, style).map(drop),
        3 => list.insert_at_styled(1, text, style).map(drop),
        4 => list.replace_at_styled(0, text, style).map(drop),
        _ => list.set_styled([text], style).map(drop),
    }
}

#[test]
fn a_style_is_never_a_reason_to_refuse() {
    let sources = [
        "a: 1\nl:\n- x\n- y\n",
        "a: 1 # one\n\n# two\nl:\n  # x\n  - x # ex\n  # y\n  - y\n# foot\n",
        "a: |+\n  k\n\nl:\n- |+\n  k\n\n- y # why\n",
        "{a: 1, l: [x, # c\n y]}\n",
        "? a\n? l\n: - x\n\n  - y",
        "a: &a one\nl: &l\n- &i x # c\n- *a\n",
    ];
    for src in sources {
        for text in STRINGS {
            for style in STYLES {
                let request = StyleRequest::from(style).at(path![0], style);
                for op in 0..6 {
                    let what = format!("{src:?} {text:?} {style:?} edit {op}");
                    let mut plain = parse(src);
                    let expected = each_edit(&mut plain, op, text, &StyleRequest::new());
                    let mut doc = parse(src);
                    let done = each_edit(&mut doc, op, text, &request);
                    let out = doc.to_string();
                    // Refused only where the edit without a style is.
                    match (done, expected) {
                        (Ok(()), Ok(())) => assert_eq!(read(&out), value(&plain), "{what}"),
                        (Ok(()), Err(_)) => assert_eq!(read(&out), value(&doc), "{what}"),
                        (Err(e), Err(_)) => assert_eq!(out, src, "{what}: {e}"),
                        (Err(e), Ok(())) => panic!("{what}: {e}"),
                    }
                }
            }
        }
    }
}

/// Sets the node at `at` to `value`, styled by `styles` or not at all.
fn set_at(
    src: &str,
    at: &Path,
    value: &Value,
    styles: StyleRequest,
) -> (Result<(), EditError>, String) {
    let mut doc = parse(src);
    let done = doc
        .get_path_mut(at)
        .unwrap()
        .set_styled(value, styles)
        .map(drop);
    (done, doc.to_string())
}

#[test]
fn a_style_the_comments_leave_no_room_for_is_dropped() {
    let cases = [
        ("[1, w]", path![1], NodeStyle::Literal),
        ("[1, w]", path![1], NodeStyle::Folded),
        ("{j: 1, k: w}", path!["k"], NodeStyle::Literal),
        ("{j: 1, k: w}", path!["k"], NodeStyle::Folded),
        ("[{a: 1, b: 2}]", path![0], NodeStyle::Flow),
    ];
    for (text, at, style) in cases {
        let v: Value = oneyaml::from_str(text).unwrap();
        let styles = StyleRequest::new().at(at, style);
        let (plain, _) = set_at("- x # c\n", &path![0], &v, StyleRequest::new());
        plain.unwrap();
        let (done, out) = set_at("- x # c\n", &path![0], &v, styles);
        done.unwrap_or_else(|e| panic!("{text} {style:?}: {e}"));
        assert_eq!(read(&out).get(0), Some(&v), "{out:?}");
        assert!(out.contains("# c"), "{out:?}");
    }
    // The one-line form is tried before the styles are given up.
    let v: Value = oneyaml::from_str("{j: 1, k: w}").unwrap();
    let styles = StyleRequest::new()
        .at(path!["j"], NodeStyle::Plain)
        .at(path!["k"], NodeStyle::Literal);
    let (done, out) = set_at("- x # c\n", &path![0], &v, styles);
    done.unwrap();
    assert_eq!(out, "- # c\n  j: 1\n  k: \"w\"\n");
}

#[test]
fn a_styled_edit_is_refused_only_where_the_plain_edit_is() {
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let rounds: usize = std::env::var("STYLED_ROUNDS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(4000);
    let mut refused = 0usize;
    for round in 0..rounds {
        let mut start = rng.value(3);
        if !matches!(start, Value::Sequence(_) | Value::Mapping(_)) {
            start = vec![start, rng.value(2)].into();
        }
        let mut doc = parse("0\n");
        let shape = rng.styles(&start);
        doc.root_mut().unwrap().set_styled(&start, shape).unwrap();
        let src = rng.commented(&doc.to_string());
        let all = paths(&start);
        let at = all[rng.below(all.len())].clone();
        let new = rng.value(2);
        let styles = rng.styles(&new);
        let (op, index) = (rng.below(3), rng.below(4));
        let what = format!("round {round}: {src:?} {at:?} {new:?} {styles:?} {op} {index}");
        let edit = |styles: StyleRequest| {
            let mut doc = parse(&src);
            let done = doc.get_path_mut(&at).and_then(|mut node| {
                let kind = node.get()?.kind();
                match kind {
                    NodeKind::Sequence if op == 0 => {
                        node.insert_at_styled(index, &new, styles).map(drop)
                    }
                    NodeKind::Sequence if op == 1 => {
                        node.replace_at_styled(index, &new, styles).map(drop)
                    }
                    NodeKind::Mapping if op == 0 => node
                        .insert_entry_at_styled(index, "new", &new, styles)
                        .map(drop),
                    NodeKind::Mapping if op == 1 => node
                        .insert_styled(format!("k{index}"), &new, styles)
                        .map(drop),
                    _ => node.set_styled(&new, styles).map(drop),
                }
            });
            (done, doc.to_string())
        };
        let (plain, plain_out) = edit(StyleRequest::new());
        let (styled, out) = edit(styles);
        match (plain, styled) {
            (Ok(()), Ok(())) => assert_eq!(read(&out), read(&plain_out), "{what}"),
            (Ok(()), Err(e)) => panic!("{what}: {e}"),
            (Err(_), Ok(())) => {
                read(&out);
            }
            (Err(_), Err(_)) => {
                refused += 1;
                assert_eq!(out, src, "{what}");
            }
        }
    }
    assert!(refused < rounds / 2, "{refused} of {rounds} refused");
}

#[test]
fn the_later_rule_for_a_node_wins() {
    let src = "a:\n  - x # keep me\n";
    let styles = StyleRequest::new()
        .at(path![], NodeStyle::Flow)
        .at(path![], NodeStyle::Block);
    let out = edited(src, |r| {
        r.insert_styled("a", ["x"], styles).unwrap();
    });
    assert_eq!(out, src);
    // Two spellings of one key.
    let src = "a:\n  80: x # keep me\n";
    let same: Value = oneyaml::from_str("{80: x}").unwrap();
    let styles = StyleRequest::new()
        .at(path![80], NodeStyle::DoubleQuoted)
        .at(path!["80"], NodeStyle::Plain);
    let out = edited(src, |r| {
        r.insert_styled("a", &same, styles).unwrap();
    });
    assert_eq!(out, src);
    // Many rules for one node cost one look at it.
    let text = "y".repeat(1 << 20);
    let src = format!("a: '{text}'\n");
    let styles: StyleRequest = (0..5000)
        .map(|_| (Path::new(), NodeStyle::SingleQuoted))
        .collect();
    let started = std::time::Instant::now();
    let out = edited(&src, |r| {
        r.insert_styled("a", &text, styles).unwrap();
    });
    assert_eq!(out, src);
    // (24 s when each rule read the string.)
    assert!(started.elapsed().as_secs() < 10);
}

#[test]
fn path_keys_are_read_as_the_document_reads_them() {
    let v: Value = oneyaml::from_str("{.inf: a, 80: b, ~: c, true: d, infinity: e}").unwrap();
    let styled = |key: &str| {
        edited("k: 0\n", |r| {
            let styles = StyleRequest::new().at(path![key], NodeStyle::DoubleQuoted);
            r.insert_styled("k", &v, styles).unwrap();
        })
    };
    for (key, want) in [
        (".inf", "\"a\""),
        (".Inf", "\"a\""),
        ("0x50", "\"b\""),
        ("null", "\"c\""),
        ("True", "\"d\""),
        ("infinity", "\"e\""),
    ] {
        let out = styled(key);
        assert_eq!(out.matches('"').count(), 2, "{key}: {out:?}");
        assert!(out.contains(want), "{key}: {out:?}");
    }
    for key in ["inf", "nan", "+80.5", "yes"] {
        assert!(!styled(key).contains('"'), "{key}");
    }
    // The same reading finds the node already written.
    let src = "k:\n  .inf: \"a\" # keep\n";
    let same: Value = oneyaml::from_str("{.inf: a}").unwrap();
    let out = edited(src, |r| {
        let styles = StyleRequest::new().at(path![".INF"], NodeStyle::DoubleQuoted);
        r.insert_styled("k", &same, styles).unwrap();
    });
    assert_eq!(out, src);
}

/// A value whose serialization panics.
struct Panics;

impl serde::Serialize for Panics {
    fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
        panic!("no value")
    }
}

#[test]
fn a_panicking_serialize_leaves_no_style_behind() {
    let mut doc = parse("a: 1\n");
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut root = doc.root_mut().unwrap();
        root.insert_styled("b", Panics, NodeStyle::DoubleQuoted)
            .map(drop)
    }));
    assert!(caught.is_err());
    doc.root_mut().unwrap().insert("c", "d").unwrap();
    assert_eq!(doc.to_string(), "a: 1\nc: d\n");
}

#[test]
fn an_unchanged_value_is_accepted_where_nothing_can_be_written() {
    let settings = oneyaml::Settings::new().schema(oneyaml::Schema::Failsafe);
    let src = "a: x # c\n";
    let mut doc = Document::parse_with(src, &settings).unwrap();
    for style in STYLES {
        doc.get_mut("a")
            .unwrap()
            .set_styled("x", style)
            .unwrap_or_else(|e| panic!("{style:?}: {e}"));
    }
    assert_eq!(doc.to_string(), src);
    assert!(
        doc.get_mut("a")
            .unwrap()
            .set_styled("y", NodeStyle::Plain)
            .is_err()
    );
    assert_eq!(doc.to_string(), src);
}
