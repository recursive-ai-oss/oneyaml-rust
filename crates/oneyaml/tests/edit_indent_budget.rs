//! The spaces that indent what an edit or patch writes count against
//! `Limits::alias_byte_budget`: every way of writing content is accepted
//! with a budget of exactly what it writes, and refused, with nothing
//! changed, one byte below.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects
)]

use oneyaml::{
    Document, EditError, Limits, MergePatch, NodeStyle, Patch, PatchErrorKind, PatchOp, Settings,
    Value, path,
};

/// Nesting levels of the place written to.
const DEPTH: usize = 20;
/// Items of the value written.
const ITEMS: usize = 200;
/// What a patch counts for each byte it copies.
const COPY_WEIGHT: usize = 3;

const Y2009: u16 = 2009;

/// `k:` nested `DEPTH` deep, holding a scalar `s` and a list `l`.
fn deep(nl: &str) -> String {
    let mut s = String::new();
    for d in 0..DEPTH {
        s += &format!("{}k:{nl}", "  ".repeat(d));
    }
    let pad = "  ".repeat(DEPTH);
    s + &format!("{pad}s: 1{nl}{pad}l:{nl}{pad}- 0{nl}")
}

fn pointer(last: &str) -> String {
    format!("{}/{last}", "/k".repeat(DEPTH))
}

fn dotted(last: &str) -> String {
    format!("{}{last}", "k.".repeat(DEPTH))
}

fn list() -> Value {
    Value::from(vec![Value::from(7); ITEMS])
}

/// The spaces that start the lines of `text`.
fn spaces(text: &str) -> usize {
    text.split(['\n', '\r'])
        .map(|l| l.len() - l.trim_start_matches(' ').len())
        .sum()
}

fn parse(src: &str, limits: Limits) -> Document {
    Document::parse_with(src, &Settings::new().limits(limits)).unwrap()
}

type Edit = Box<dyn Fn(&mut Document) -> Result<(), Refusal>>;

#[derive(Debug)]
enum Refusal {
    Edit(EditError),
    Patch(oneyaml::PatchError),
}

impl Refusal {
    /// Whether this is the alias byte budget's refusal.
    fn is_budget(&self) -> bool {
        let (limit, edit) = match self {
            Self::Edit(e) => (true, Some(e)),
            Self::Patch(p) => (
                p.kind() == PatchErrorKind::Limit,
                std::error::Error::source(p).and_then(|s| s.downcast_ref::<EditError>()),
            ),
        };
        limit
            && matches!(edit, Some(EditError::Rejected { diagnostic, .. })
                if diagnostic.code.get() == Y2009)
    }
}

fn edit(f: impl Fn(&mut Document) -> Result<(), EditError> + 'static) -> Edit {
    Box::new(move |d| f(d).map_err(Refusal::Edit))
}

fn patch(op: PatchOp) -> Edit {
    let patch = Patch::new(vec![op]);
    Box::new(move |d| d.apply_patch(&patch).map_err(Refusal::Patch))
}

/// `run` on `src` writes `count` bytes of budget: accepted with exactly that,
/// writing what it writes without a limit, and refused one byte below.
fn exact(name: &str, src: &str, run: &Edit, count: impl Fn(&str, &str) -> usize) {
    let mut free = parse(src, Limits::unlimited());
    run(&mut free).unwrap_or_else(|e| panic!("{name}: {e:?}"));
    let out = free.to_string();
    let need = count(src, &out);
    assert!(need > 1_000, "{name}: a case that writes little: {need}");

    let mut doc = parse(src, Limits::new().alias_byte_budget(need));
    run(&mut doc).unwrap_or_else(|e| panic!("{name} at {need}: {e:?}"));
    assert_eq!(doc.to_string(), out, "{name}");

    let mut doc = parse(src, Limits::new().alias_byte_budget(need - 1));
    let refused = run(&mut doc).expect_err(name);
    assert!(
        refused.is_budget(),
        "{name} under {need}: {refused:?}\n{out}"
    );
    assert_eq!(doc.to_string(), src, "{name}");
}

/// The indentation of the lines added, when no indented line goes.
fn added(before: &str, after: &str) -> usize {
    spaces(after) - spaces(before)
}

#[test]
fn every_edit_is_charged_for_its_indentation() {
    let v = list;
    for nl in ["\n", "\r\n", "\r"] {
        let src = deep(nl);
        let cases: Vec<(&str, Edit)> = vec![
            (
                "set",
                edit(move |d| d.get_path_mut(dotted("s").as_str())?.set(v()).map(drop)),
            ),
            (
                "set_path",
                edit(move |d| d.set_path(dotted("s").as_str(), v()).map(drop)),
            ),
            (
                "insert",
                edit(move |d| {
                    let mut at = d.get_path_mut(dotted("s").trim_end_matches(".s"))?;
                    at.insert("n", v()).map(drop)
                }),
            ),
            (
                "insert_entry_at",
                edit(move |d| {
                    let mut at = d.get_path_mut(dotted("s").trim_end_matches(".s"))?;
                    at.insert_entry_at(1, "n", v()).map(drop)
                }),
            ),
            (
                "insert_styled",
                edit(move |d| {
                    let mut at = d.get_path_mut(dotted("s").trim_end_matches(".s"))?;
                    at.insert_styled("n", v(), NodeStyle::Block).map(drop)
                }),
            ),
            (
                "push",
                edit(move |d| d.get_path_mut(dotted("l").as_str())?.push(v()).map(drop)),
            ),
            (
                "insert_at",
                edit(move |d| {
                    d.get_path_mut(dotted("l").as_str())?
                        .insert_at(0, v())
                        .map(drop)
                }),
            ),
            (
                "replace_at",
                edit(move |d| {
                    d.get_path_mut(dotted("l").as_str())?
                        .replace_at(0, v())
                        .map(drop)
                }),
            ),
            ("patch add", patch(PatchOp::add(pointer("n"), v()))),
            ("patch replace", patch(PatchOp::replace(pointer("s"), v()))),
            ("patch push", patch(PatchOp::add(pointer("l/-"), v()))),
        ];
        for (name, run) in &cases {
            exact(name, &src, run, added);
        }
    }
}

#[test]
fn merge_patches_are_charged_for_their_indentation() {
    let mut value = Value::Mapping([(Value::from("n"), list())].into_iter().collect());
    for _ in 0..DEPTH {
        value = Value::Mapping([(Value::from("k"), value)].into_iter().collect());
    }
    let merge = MergePatch::new(value);
    let run: Edit = Box::new(move |d| d.apply_merge_patch(&merge).map_err(Refusal::Patch));
    exact("merge patch", &deep("\n"), &run, added);
}

/// A value nested in itself is indented where it is written, the root too.
#[test]
fn a_root_is_charged_for_its_own_nesting() {
    let mut value = list();
    for _ in 0..DEPTH {
        value = Value::Mapping([(Value::from("k"), value)].into_iter().collect());
    }
    let all = |_: &str, out: &str| spaces(out);
    let v = value.clone();
    exact(
        "set_root",
        "a: 1\n",
        &edit(move |d| d.set_root(v.clone()).map(drop)),
        all,
    );
    let v = value.clone();
    exact(
        "first root",
        "",
        &edit(move |d| d.set_root(v.clone()).map(drop)),
        all,
    );
    exact(
        "patch root",
        "a: 1\n",
        &patch(PatchOp::replace("", value)),
        all,
    );
}

fn long_text() -> String {
    "x\n".repeat(ITEMS)
}

#[test]
fn block_scalars_are_charged_for_their_lines() {
    let lines = |_: &str, _: &str| ITEMS * (DEPTH * 2 + 2);
    let src = deep("\n");
    exact(
        "insert a multi-line string",
        &src,
        &edit(|d| {
            let mut at = d.get_path_mut(dotted("s").trim_end_matches(".s"))?;
            at.insert("n", long_text()).map(drop)
        }),
        added,
    );
    exact(
        "set_styled literal",
        &src,
        &edit(|d| {
            d.get_path_mut(dotted("s").as_str())?
                .set_styled(long_text(), NodeStyle::Literal)
                .map(drop)
        }),
        lines,
    );
    // The new text takes the style of the block scalar it replaces.
    let pad = "  ".repeat(DEPTH);
    let folded = src.replace("s: 1\n", &format!("s: >\n{pad}  old\n"));
    for (name, src) in [
        (
            "over a literal",
            src.replace("s: 1\n", &format!("s: |\n{pad}  old\n")),
        ),
        ("over a folded", folded),
    ] {
        exact(
            name,
            &src,
            &edit(|d| {
                d.get_path_mut(dotted("s").as_str())?
                    .set("y\n  z\n".repeat(ITEMS))
                    .map(drop)
            }),
            // The text lines, and the two spaces `z` starts with itself.
            // Folding adds only empty lines.
            |_, out| {
                out.lines()
                    .skip(DEPTH + 1)
                    .take_while(|l| !l.trim_start().starts_with("l:"))
                    .map(|l| l.len() - l.trim_start_matches(' ').len())
                    .sum()
            },
        );
    }
}

/// A list at the root, so that taking it away removes no indentation.
fn with_source() -> (String, usize) {
    let source = "- 7\n".repeat(ITEMS);
    let src = format!("src:\n{source}{}", deep("\n"));
    // What a copy or move counts before indentation: the larger of the
    // source text and an estimate of the value.
    (src, 2 + 8 * ITEMS)
}

#[test]
fn copies_and_moves_are_charged_for_their_indentation() {
    let (src, value) = with_source();
    let copied = COPY_WEIGHT * value;
    exact(
        "patch copy",
        &src,
        &patch(PatchOp::copy("/src", pointer("n"))),
        move |before, after| copied + added(before, after),
    );
    // A move counts no source text, only what the value adds to it.
    let beyond = COPY_WEIGHT * (value - ("- 7\n".len() * ITEMS - 1));
    exact(
        "patch move",
        &src,
        &patch(PatchOp::move_value("/src", pointer("n"))),
        move |before, after| beyond + added(before, after),
    );
}

/// Removed content put back deeper is charged what it gains.
#[test]
fn a_reinsertion_is_charged_for_its_indentation() {
    let (src, _) = with_source();
    let without = src.replace(&format!("src:\n{}", "- 7\n".repeat(ITEMS)), "");
    let run = |d: &mut Document| {
        let removed = d.root_mut()?.remove("src")?;
        d.get_path_mut(dotted("s").trim_end_matches(".s"))?
            .insert_removed(removed)
            .map(drop)
            .map_err(|e| e.into_parts().0)
    };
    let mut free = parse(&src, Limits::unlimited());
    run(&mut free).unwrap();
    let out = free.to_string();
    let need = added(&without, &out);
    let mut doc = parse(&src, Limits::new().alias_byte_budget(need));
    run(&mut doc).unwrap();
    assert_eq!(doc.to_string(), out);
    let mut doc = parse(&src, Limits::new().alias_byte_budget(need - 1));
    let refused = run(&mut doc).unwrap_err();
    assert!(Refusal::Edit(refused).is_budget());
    assert_eq!(doc.to_string(), without);
}

/// One budget for all the steps of a patch; a refused patch changes nothing.
#[test]
fn the_steps_of_a_patch_share_the_budget() {
    let src = deep("\n");
    let ops = ["a", "b", "c"].map(|k| PatchOp::add(pointer(k), list()));
    let run: Edit = {
        let patch = Patch::new(ops.to_vec());
        Box::new(move |d| d.apply_patch(&patch).map_err(Refusal::Patch))
    };
    exact("three adds", &src, &run, added);
    // Each step alone fits a budget that the three do not.
    let each = ITEMS * (DEPTH * 2) + 200;
    let limits = Limits::new().alias_byte_budget(2 * each);
    let mut doc = parse(&src, limits.clone());
    let refused = run(&mut doc).unwrap_err();
    assert!(refused.is_budget(), "{refused:?}");
    assert_eq!(doc.to_string(), src);
    // The next edit starts from the whole budget again.
    for k in ["a", "b", "c"] {
        let mut at = doc
            .get_path_mut(dotted("s").trim_end_matches(".s"))
            .unwrap();
        at.insert(k, list()).unwrap();
    }
}

#[test]
fn the_refusal_names_the_limit() {
    let mut doc = parse(&deep("\n"), Limits::new().alias_byte_budget(100));
    let e = doc.set_path(dotted("s").as_str(), list()).unwrap_err();
    let EditError::Rejected { diagnostic, .. } = &e else {
        panic!("{e:?}");
    };
    assert_eq!(diagnostic.code.get(), Y2009);
    assert!(
        diagnostic
            .help
            .as_deref()
            .unwrap()
            .contains("alias_byte_budget")
    );
}

/// Ordinary edits are far below the budget's floors, and a flow value or a
/// scalar costs next to nothing however deep it goes.
#[test]
fn ordinary_edits_are_not_met() {
    for limits in [Limits::new(), Limits::untrusted()] {
        let mut doc = parse(&deep("\n"), limits);
        for _ in 0..50 {
            let mut at = doc.get_path_mut(dotted("l").as_str()).unwrap();
            at.push(list()).unwrap();
        }
        doc.set_path(path!["k", "added"], list()).unwrap();
        doc.set_path(dotted("s").as_str(), long_text()).unwrap();
    }
}

/// Under the untrusted floor of 8 MiB: 100,000 items at column 80 fit, at
/// column 100 they do not.
#[test]
fn the_untrusted_floor() {
    let value = Value::from(vec![Value::from(1); 100_000]);
    for (depth, fits) in [(40, true), (50, false)] {
        let mut src = String::new();
        for d in 0..depth {
            src += &format!("{}k:\n", "  ".repeat(d));
        }
        src += &format!("{}s: 1\n", "  ".repeat(depth));
        let mut doc = parse(&src, Limits::untrusted());
        let at = format!("{}s", "k.".repeat(depth));
        let got = doc.set_path(at.as_str(), &value).map(drop);
        assert_eq!(got.is_ok(), fits, "{depth}: {got:?}");
    }
}

/// Comment lines are written at the column of what they are above or below.
#[test]
fn comment_lines_are_charged_for_their_indentation() {
    let src = deep("\n");
    let lines = || vec!["c"; ITEMS];
    exact(
        "set_leading",
        &src,
        &edit(move |d| {
            let id = d.get_path_mut(dotted("s").as_str())?.set_leading(lines());
            id.map(drop)
        }),
        added,
    );
}

/// The column of the blocks below.
const COL: usize = 40;

fn pad() -> String {
    " ".repeat(COL)
}

/// Comment lines already in the document that an edit writes again further
/// in count the spaces they gain, however the edit comes to write them.
#[test]
fn comment_lines_written_again_are_charged() {
    let (p, comments) = (pad(), "#\n".repeat(ITEMS));
    let gained = ITEMS * COL;
    // Above the first entry, before which a new one goes.
    let src = format!("a:\n{p}  #\n{comments}{p}- 1\n");
    exact(
        "add before the first entry",
        &src,
        &patch(PatchOp::add("/a/0", Value::from(vec![Value::from(1)]))),
        |before, after| added(before, after) + 2,
    );
    // Above the entry after a removed one.
    let src = format!("a:\n{p}- 0\n{p}-\n{p}    - 1\n{p}- 3\n{p}  #\n{comments}{p}- 2\n");
    exact(
        "remove",
        &src,
        &patch(PatchOp::remove("/a/2")),
        move |_, _| gained,
    );
    // Above the first entry, before which another is moved.
    let src = format!("a:\n{p}  #\n{comments}{p}- 3\n{p}- z: 1\n");
    exact(
        "move_entry",
        &src,
        &edit(|d| d.get_mut("a")?.move_entry(1, 0)),
        |before, after| added(before, after) + 2,
    );
}

/// Comment lines between the `-` of a removed item and its value, and above
/// a removed entry, count what they gain where it is put back.
#[test]
fn a_reinsertion_charges_its_comment_lines() {
    let (p, comments) = (pad(), "#\n".repeat(ITEMS));
    for (src, from) in [
        (format!("s:\n- 0\n-\n{comments}  x: 1\nt:\n{p}- 1\n"), 1),
        (format!("s:\n- 0\n{comments}- x: 1\nt:\n{p}- 1\n"), 1),
    ] {
        let without = {
            let mut d = parse(&src, Limits::unlimited());
            let _ = d.get_mut("s").unwrap().remove_at(from).unwrap();
            d.to_string()
        };
        let run = edit(move |d| {
            let removed = d.get_mut("s")?.remove_at(from)?;
            d.get_mut("t")?
                .insert_removed(removed)
                .map(drop)
                .map_err(|e| e.into_parts().0)
        });
        let mut free = parse(&src, Limits::unlimited());
        run(&mut free).unwrap();
        let out = free.to_string();
        // What its lines had where they were taken from is not charged.
        let need = added(&src, &out);
        assert!(need >= ITEMS * COL, "{out}");
        let mut doc = parse(&src, Limits::new().alias_byte_budget(need));
        run(&mut doc).unwrap();
        assert_eq!(doc.to_string(), out);
        let mut doc = parse(&src, Limits::new().alias_byte_budget(need - 1));
        assert!(run(&mut doc).unwrap_err().is_budget());
        assert_eq!(doc.to_string(), without);
    }
}

/// A new item of a flow list that goes on a line of its own is indented.
#[test]
fn a_flow_item_on_its_own_line_is_charged() {
    let p = " ".repeat(2_000);
    for nl in ["\n", "\r\n", "\r"] {
        let src = format!("a: [1,{nl}{p}# c{nl}{p}2]{nl}");
        exact(
            "flow item",
            &src,
            &patch(PatchOp::add("/a/1", Value::from(1))),
            added,
        );
        exact(
            "flow item, insert_at",
            &src,
            &edit(|d| d.get_mut("a")?.insert_at(1, 1).map(drop)),
            added,
        );
    }
}

/// The blank lines a new entry copies from its neighbour count their line
/// breaks.
#[test]
fn copied_blank_lines_are_charged() {
    for nl in ["\n", "\r\n", "\r"] {
        let blanks = nl.repeat(2_000);
        let src = format!("a:{nl}- 1{nl}{blanks}- 2{nl}");
        let bytes = blanks.len();
        exact(
            "push",
            &src,
            &edit(|d| d.get_mut("a")?.push(3).map(drop)),
            move |_, _| bytes,
        );
        exact(
            "patch add",
            &src,
            &patch(PatchOp::add("/a/1", Value::from(3))),
            move |_, _| bytes,
        );
    }
}

/// Moving text, or putting it back, costs only the indentation it gains:
/// nothing at the column it was at.
#[test]
fn moved_text_costs_only_what_it_gains() {
    let p = pad();
    let items = format!("{p}- 1\n").repeat(ITEMS);
    let src = format!("big:\n{p}# c\n{items}z: 1\n");
    let none = || Limits::new().alias_byte_budget(0);

    let mut doc = parse(&src, none());
    doc.root_mut().unwrap().move_entry(0, 1).unwrap();
    assert_eq!(doc.to_string(), format!("z: 1\nbig:\n{p}# c\n{items}"));

    let mut doc = parse(&src, none());
    let removed = doc.root_mut().unwrap().remove("big").unwrap();
    let mut root = doc.root_mut().unwrap();
    root.insert_removed_at(0, removed).unwrap();
    assert_eq!(doc.to_string(), src);

    // Ten columns further in, every line costs ten.
    let deeper = " ".repeat(COL + 10);
    let src = format!("s:\n{p}a:\n{p}- 0\n{items}{p}b: 1\nt:\n{deeper}c: 1\n");
    let need = (ITEMS + 2) * 10;
    let run = edit(|d| {
        let removed = d.get_mut("s")?.remove("a")?;
        d.get_mut("t")?
            .insert_removed(removed)
            .map(drop)
            .map_err(|e| e.into_parts().0)
    });
    let mut doc = parse(&src, Limits::new().alias_byte_budget(need));
    run(&mut doc).unwrap();
    let mut doc = parse(&src, Limits::new().alias_byte_budget(need - 1));
    assert!(run(&mut doc).unwrap_err().is_budget());
}

/// The members of a merge patch share one budget.
#[test]
fn merge_patch_members_share_the_budget() {
    let src = deep("\n");
    let col = 2 * DEPTH;
    let members = 40;
    let patch: String = (0..members)
        .map(|i| format!("\"n{i}\": 1"))
        .collect::<Vec<_>>()
        .join(", ");
    let patch = format!(
        "{}{{{patch}}}{}",
        "{\"k\": ".repeat(DEPTH),
        "}".repeat(DEPTH)
    );
    let patch = MergePatch::from_json(&patch).unwrap();
    let need = members * col;
    let mut doc = parse(&src, Limits::new().alias_byte_budget(need));
    doc.apply_merge_patch(&patch).unwrap();
    let mut doc = parse(&src, Limits::new().alias_byte_budget(need - 1));
    let refused = doc.apply_merge_patch(&patch).unwrap_err();
    assert!(Refusal::Patch(refused).is_budget());
    assert_eq!(doc.to_string(), src);
}

/// A multi-line string that cannot be a block scalar (the comment below it
/// would be read as its text) is written on one line, which is still
/// indented: a patch counts that for its later operations.
#[test]
fn a_one_line_item_is_charged_for_its_column() {
    let p = " ".repeat(2_000);
    let src = format!("a:\n{p}- 1\n{p}      # c\n{p}- 2\n");
    let patch = Patch::new(vec![
        PatchOp::add("/a/1", Value::from("l1\nl2")),
        // Enough that the budget also covers the block scalar tried first.
        PatchOp::add("/a/-", Value::from(vec![Value::from(7); 4])),
    ]);
    let run: Edit = Box::new(move |d| d.apply_patch(&patch).map_err(Refusal::Patch));
    let mut doc = parse(&src, Limits::unlimited());
    run(&mut doc).unwrap();
    assert!(doc.to_string().contains(r#"- "l1\nl2""#), "{doc}");
    exact("patch", &src, &run, added);
}
