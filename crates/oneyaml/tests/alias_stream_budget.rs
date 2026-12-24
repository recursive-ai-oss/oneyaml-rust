//! The alias budgets of a stream: shared by its documents under
//! `Limits::untrusted()` and limits made from it, per document otherwise.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

use oneyaml::{
    Deserializer, Error, Limits, MergePatch, Patch, PatchErrorKind, Settings, Stream, Value, code,
    path,
};
use serde::Deserialize;

fn untrusted() -> Settings {
    Settings::new().limits(Limits::untrusted())
}

fn list(item: &str, n: usize) -> String {
    vec![item; n].join(",")
}

/// 1,000 nodes of its own anchor's 50 integers, 20 times: 1,020 from aliases.
fn many(docs: usize) -> String {
    format!("---\na: &a [{}]\nb: [{}]\n", list("1", 50), list("*a", 20)).repeat(docs)
}

/// Reads with the iterator, keeping the values: how many documents were read,
/// and the refusal.
fn iterate(src: &str, settings: &Settings) -> (usize, Option<Error>) {
    let mut kept = Vec::new();
    for doc in Deserializer::from_str_with(src, settings) {
        match Value::deserialize(doc) {
            Ok(v) => kept.push(v),
            Err(e) => return (kept.len(), Some(e)),
        }
    }
    (kept.len(), None)
}

/// The documents of a parsed stream that are refused, read one by one in the
/// order given.
fn refused(stream: &Stream, order: impl Iterator<Item = usize>) -> Vec<usize> {
    order
        .filter(|&i| stream.document(i).unwrap().to_value().is_err())
        .collect()
}

/// The iterator and a `Stream` read in order refuse the same document first;
/// read backwards, a `Stream` reads as many.
fn first_refused(src: &str, settings: &Settings, code: oneyaml::Code) -> usize {
    let (read, error) = iterate(src, settings);
    assert_eq!(error.expect("refused").code(), code);

    let stream = Stream::parse_with(src, settings).unwrap();
    let len = stream.len();
    let forwards = refused(&stream, 0..len);
    assert_eq!(forwards.first(), Some(&read));
    // What was read is read again at no further cost; what was refused still
    // is, by every way of reading.
    assert_eq!(refused(&stream, 0..len), forwards);
    let doc = stream.document(read).unwrap();
    assert_eq!(doc.to_value().unwrap_err().code(), code);
    assert_eq!(doc.deserialize::<Value>().unwrap_err().code(), code);
    let root = doc.root().unwrap();
    assert_eq!(root.deserialize::<Value>().unwrap_err().code(), code);

    let backwards = Stream::parse_with(src, settings).unwrap();
    let refused_backwards = refused(&backwards, (0..len).rev());
    assert_eq!(refused_backwards.len(), forwards.len());
    assert!(!refused_backwards.contains(&len.saturating_sub(1)));
    read
}

#[test]
fn documents_of_a_stream_share_the_node_budget_under_untrusted() {
    let src = many(400);
    // Each document spends 1,020 of the 100,000 nodes (the stream's own
    // nodes are too few to raise the floor).
    let at = first_refused(&src, &untrusted(), code::ALIAS_BUDGET_EXCEEDED);
    assert_eq!(at, 100_000 / 1_020);

    let e = iterate(&src, &untrusted()).1.unwrap();
    let help = e.diagnostic().help.clone().unwrap();
    assert!(help.contains("Limits::alias_budget"), "{help}");
    assert!(help.contains("all documents of the stream"), "{help}");

    // The default limits count each document by itself.
    assert_eq!(iterate(&many(1_200), &Settings::new()).0, 1_200);
    let stream = Stream::parse(many(1_200)).unwrap();
    assert!(refused(&stream, 0..stream.len()).is_empty());
    stream.document(1_199).unwrap().to_value().unwrap();
}

#[test]
fn one_document_under_the_budget_and_many_with_few_aliases_are_read() {
    let one = format!("a: &a [{}]\nb: [{}]\n", list("1", 99), list("*a", 999));
    oneyaml::from_str_with::<Value>(&one, &untrusted()).unwrap();
    assert_eq!(iterate(&one, &untrusted()).0, 1);
    let stream = Stream::parse_with(one, &untrusted()).unwrap();
    stream.document(0).unwrap().to_value().unwrap();

    let few = "---\nd: &d {restart: always, retries: 3}\nweb: *d\nworker: *d\n".repeat(1_000);
    assert_eq!(iterate(&few, &untrusted()).0, 1_000);
    let stream = Stream::parse_with(few, &untrusted()).unwrap();
    assert!(refused(&stream, (0..stream.len()).rev()).is_empty());
}

#[test]
fn derived_limits_share_and_others_do_not() {
    let src = many(400);
    for limits in [
        Limits::untrusted().max_depth(64),
        Limits::untrusted().max_documents(5_000),
        Limits::untrusted().alias_budget(200_000),
        Limits::untrusted().alias_byte_budget(1 << 30),
        Limits::untrusted().alias_budget_ratio(2, 150_000),
    ] {
        assert!(limits.get_alias_budgets_per_stream());
        let settings = Settings::new().limits(limits);
        first_refused(&src, &settings, code::ALIAS_BUDGET_EXCEEDED);
    }
    // Raising the limit reads the file.
    let raised = Settings::new().limits(Limits::untrusted().alias_budget(500_000));
    assert_eq!(iterate(&src, &raised).0, 400);
    let stream = Stream::parse_with(src.as_str(), &raised).unwrap();
    assert!(refused(&stream, 0..400).is_empty());
    // The untrusted numbers on the default limits stay per document.
    let built = Limits::new()
        .alias_budget_ratio(2, 100_000)
        .alias_byte_budget_ratio(2, 8 << 20);
    assert!(!built.get_alias_budgets_per_stream());
    assert!(!Limits::unlimited().get_alias_budgets_per_stream());
    assert_ne!(built, Limits::untrusted());
    assert_eq!(iterate(&src, &Settings::new().limits(built)).0, 400);
}

#[test]
fn the_byte_budget_is_shared_too() {
    // 90,000 bytes copied by one alias in each document.
    let src = format!("---\na: &a {}\nb: *a\n", "x".repeat(90_000)).repeat(100);
    // The floor, until twice the stream's bytes passes it (never, here: a
    // document brings less than it copies twice over).
    let ratio = Limits::untrusted().alias_byte_budget_ratio(0, 8 << 20);
    let settings = Settings::new().limits(ratio);
    let at = first_refused(&src, &settings, code::ALIAS_BYTE_BUDGET_EXCEEDED);
    assert_eq!(at, (8 << 20) / 90_000);
    let e = iterate(&src, &settings).1.unwrap();
    let help = e.diagnostic().help.clone().unwrap();
    assert!(help.contains("Limits::alias_byte_budget"), "{help}");
    assert!(help.contains("all documents of the stream"), "{help}");
    assert_eq!(iterate(&src, &Settings::new()).0, 100);
    // Twice the stream read so far is more than what it copies.
    assert_eq!(iterate(&src, &untrusted()).0, 100);
}

#[test]
fn written_out_tag_prefixes_count_over_the_stream() {
    let src = format!(
        "%TAG !e! tag:{},2000:\n---\n[{}]\n...\n",
        "p".repeat(1_000),
        list("!e!a 1", 100)
    )
    .repeat(100);
    let at = first_refused(&src, &untrusted(), code::ALIAS_BYTE_BUDGET_EXCEEDED);
    assert!((60..100).contains(&at), "{at}");
    assert_eq!(iterate(&src, &Settings::new()).0, 100);
}

#[test]
fn skipped_documents_count() {
    let src = many(400);
    let mut docs = Deserializer::from_str_with(&src, &untrusted());
    let last_fitting = docs.nth(100_000 / 1_020 - 1).unwrap();
    Value::deserialize(last_fitting).unwrap();
    let next = docs.next().unwrap();
    let e = Value::deserialize(next).unwrap_err();
    assert_eq!(e.code(), code::ALIAS_BUDGET_EXCEEDED);
}

#[test]
fn a_document_that_expands_nothing_is_read_after_a_spent_budget() {
    let src = many(200) + "---\nplain: true\n";
    let stream = Stream::parse_with(src, &untrusted()).unwrap();
    stream.document(200).unwrap().to_value().unwrap();
}

/// The stream's total is what each document counts at most, so reading again,
/// in any way, adds nothing.
#[test]
fn an_honest_stream_is_read_any_number_of_times() {
    // 20 documents of 4,080 nodes from aliases: 81,600 of 100,000.
    let doc = format!("---\na: &a [{}]\nb: [{}]\n", list("1", 50), list("*a", 80));
    let stream = Stream::parse_with(doc.repeat(20), &untrusted()).unwrap();
    let copy = stream.clone();
    for i in 0..1_000 {
        let n = i % stream.len();
        let d = stream.document(n).unwrap();
        match i % 3 {
            0 => drop(d.to_value().unwrap()),
            1 => drop(d.deserialize::<Value>().unwrap()),
            _ => drop(
                d.get_path(path!["b"])
                    .unwrap()
                    .deserialize::<Value>()
                    .unwrap(),
            ),
        }
        copy.document(n).unwrap().to_value().unwrap();
    }
    // A clone and a document obtained from it count in the same total.
    let held = copy.document(3).unwrap().clone();
    for _ in 0..100 {
        held.to_value().unwrap();
    }
}

#[test]
fn reading_again_after_an_edit_adds_nothing() {
    let mut stream = Stream::parse_with(many(98), &untrusted()).unwrap();
    assert!(refused(&stream, 0..98).is_empty());
    for i in 0..98 {
        let mut doc = stream.document_mut(i).unwrap();
        doc.set_path(path!["c"], 1).unwrap();
        doc.to_value().unwrap();
    }
    // A shortened text keeps what was granted.
    stream
        .document_mut(0)
        .unwrap()
        .set_path(path!["b"], 1)
        .unwrap();
    assert!(refused(&stream, 0..98).is_empty());
}

#[test]
fn an_edit_does_not_depend_on_what_other_documents_count() {
    let mut stream = Stream::parse_with(many(200), &untrusted()).unwrap();
    let text = stream.to_string();
    assert!(!refused(&stream, 0..199).is_empty());
    let mut doc = stream.document_mut(199).unwrap();
    // An equal value changes no byte, though a read of this document is
    // refused.
    assert!(doc.to_value().is_err());
    let id = doc.id_of(path!["a"]).unwrap();
    let same = vec![1u32; 50];
    doc.node_mut(id).unwrap().set(&same).unwrap();
    assert_eq!(stream.to_string(), text);
}

fn copy_patch(times: usize) -> Patch {
    let ops: Vec<String> = (0..times)
        .map(|i| format!(r#"{{"op": "copy", "from": "/text", "path": "/k{i}"}}"#))
        .collect();
    Patch::from_json(&format!("[{}]", ops.join(","))).unwrap()
}

#[test]
fn patches_count_each_documents_largest() {
    // A patch of 3 copies counts 3 x 3 x 100,000 bytes of the 8 MiB.
    let src = format!("---\ntext: {}\n", "x".repeat(100_000)).repeat(20);
    let limits = Limits::untrusted().alias_byte_budget(8 << 20);
    let mut stream = Stream::parse_with(src, &Settings::new().limits(limits)).unwrap();
    for _ in 0..50 {
        let held = stream.clone();
        stream.apply_patch(0, &copy_patch(3)).unwrap();
        stream = held;
    }
    let mut patched = 1;
    let refusal = loop {
        match stream.apply_patch(patched, &copy_patch(3)) {
            Ok(()) => patched += 1,
            Err(e) => break e,
        }
    };
    assert_eq!(patched, (8 << 20) / 900_000);
    assert_eq!(refusal.kind(), PatchErrorKind::Limit);
    let message = refusal.to_string();
    assert!(message.contains("all documents of the stream"), "{message}");
    // Nothing changed, and the documents already counted can be patched as
    // much again.
    let doc = stream.document(patched).unwrap();
    assert!(doc.get_path(path!["k0"]).is_none());
    stream.apply_patch(1, &copy_patch(3)).unwrap();
    let merge = MergePatch::from_json(r#"{"added": 1}"#).unwrap();
    stream.apply_merge_patch(patched, &merge).unwrap();
    // Per document under the default settings.
    let src = format!("---\ntext: {}\n", "x".repeat(100_000)).repeat(20);
    let limits = Limits::new().alias_byte_budget(1 << 20);
    let mut stream = Stream::parse_with(src, &Settings::new().limits(limits)).unwrap();
    for i in 0..20 {
        stream.apply_patch(i, &copy_patch(3)).unwrap();
    }
}

/// Readers on several threads never count more than the budget between them.
#[test]
fn threads_share_one_total() {
    let stream = Stream::parse_with(many(200), &untrusted()).unwrap();
    let read: usize = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..4)
            .map(|t| {
                let stream = &stream;
                scope.spawn(move || {
                    (t..200)
                        .step_by(4)
                        .filter(|&i| stream.document(i).unwrap().to_value().is_ok())
                        .count()
                })
            })
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).sum()
    });
    assert_eq!(read, 100_000 / 1_020);
}

/// A per-node read never refuses what the whole read accepts, when the nodes
/// of earlier documents are what raises the budget.
#[test]
fn a_node_read_has_the_nodes_of_earlier_documents() {
    let big = format!("---\n[{}]\n", list("1", 90_000));
    let aliases = format!(
        "---\na: &a [{}]\nb: [{}]\n",
        list("1", 99),
        list("*a", 1_500)
    );
    let src = big + &aliases;
    assert_eq!(iterate(&src, &untrusted()).0, 2);
    let stream = Stream::parse_with(src, &untrusted()).unwrap();
    let doc = stream.document(1).unwrap();
    doc.to_value().unwrap();
    doc.get_path(path!["b"])
        .unwrap()
        .deserialize::<Value>()
        .unwrap();
    // Alone, it is over the budget.
    let alone = oneyaml::from_str_with::<Value>(&aliases, &untrusted());
    assert_eq!(alone.unwrap_err().code(), code::ALIAS_BUDGET_EXCEEDED);
}

/// Nested aliases are added up as a read spends them.
#[test]
fn nested_aliases_are_counted_as_read() {
    let doc = format!(
        "---\na: &a [{}]\nb: &b [{}]\nc: &c {{k: [*b, *b], l: &l [*a]}}\nd: [*c, *c, *l]\n",
        list("xy", 20),
        list("*a", 10),
    );
    let src = doc.repeat(100);
    first_refused(&src, &untrusted(), code::ALIAS_BUDGET_EXCEEDED);
    let bytes = Limits::untrusted()
        .alias_budget(usize::MAX)
        .alias_byte_budget(200_000);
    let settings = Settings::new().limits(bytes);
    first_refused(&src, &settings, code::ALIAS_BYTE_BUDGET_EXCEEDED);
}

/// The two files the changelog gives as newly refused.
#[test]
fn the_changelog_examples() {
    let five = format!(
        "---\nbase: &b {{a: 1, b: 2, c: 3, d: 4, e: 5}}\n{}",
        (0..10).map(|i| format!("k{i}: *b\n")).collect::<String>()
    );
    let src = five.repeat(1_000);
    first_refused(&src, &untrusted(), code::ALIAS_BUDGET_EXCEEDED);
    assert_eq!(iterate(&src, &Settings::new()).0, 1_000);

    let text = "x".repeat(30_000);
    let src = format!("---\na: &a {text}\nb: [*a, *a, *a]\n").repeat(100);
    first_refused(&src, &untrusted(), code::ALIAS_BYTE_BUDGET_EXCEEDED);
    assert_eq!(iterate(&src, &Settings::new()).0, 100);
}

#[test]
fn node_reads_alone_use_up_the_total() {
    let stream = Stream::parse_with(many(200), &untrusted()).unwrap();
    let read = |i: usize| {
        let doc = stream.document(i).unwrap();
        doc.get_path(path!["b"]).unwrap().deserialize::<Value>()
    };
    // A node read of `b` counts the 1,020 nodes of its aliases.
    let fit = 100_000 / 1_020;
    let refused: Vec<usize> = (0..200).filter(|&i| read(i).is_err()).collect();
    assert_eq!(refused, (fit..200).collect::<Vec<_>>());
    read(0).unwrap();
    let e = stream.document(fit).unwrap().to_value().unwrap_err();
    assert_eq!(e.code(), code::ALIAS_BUDGET_EXCEEDED);
}

/// A patch reads a value with its document's own budget, and says so.
#[test]
fn an_edits_own_read_is_its_documents() {
    let src = format!(
        "{}---\na: &a {}\nb: [{}]\n",
        "---\nx: 1\n".repeat(3),
        "y".repeat(1_000),
        list("*a", 200)
    );
    let limits = Limits::untrusted().alias_byte_budget(100_000);
    let mut stream = Stream::parse_with(src, &Settings::new().limits(limits)).unwrap();
    let test = Patch::from_json(r#"[{"op": "test", "path": "/b", "value": 1}]"#).unwrap();
    let message = stream.apply_patch(3, &test).unwrap_err().to_string();
    assert!(message.contains("of the document)"), "{message}");
}

fn copy(from: &str, to: &str) -> Patch {
    let op = format!(r#"[{{"op": "copy", "from": "{from}", "path": "{to}"}}]"#);
    Patch::from_json(&op).unwrap()
}

/// Patches documents in turn, keeping what they wrote, until one is refused:
/// how many were patched.
fn patched(stream: &mut Stream, patch: &Patch) -> usize {
    (0..stream.len())
        .find(|&i| stream.apply_patch(i, patch).is_err())
        .unwrap_or(stream.len())
}

/// What a patch writes out from aliases is nodes, counted like a read's.
#[test]
fn patches_count_the_nodes_they_write_from_aliases() {
    let src = format!(
        "---\na: &a [{}]\nb: [{}]\nd: {{e: *a}}\nf: 1\n",
        list("1", 100),
        list("*a", 20)
    )
    .repeat(200);
    let settings = Settings::new().limits(Limits::untrusted().alias_budget(10_000));
    for (from, each) in [
        // Aliases in what is copied, an alias itself, and a place reached
        // through one.
        ("/b", 20 * 101),
        ("/b/0", 101),
        ("/d/e", 101),
        ("/d", 101),
    ] {
        let mut stream = Stream::parse_with(src.as_str(), &settings).unwrap();
        let docs = patched(&mut stream, &copy(from, "/c"));
        assert_eq!(docs, 10_000 / each, "{from}");
    }
    // A plain value holds no nodes of an alias's.
    let mut stream = Stream::parse_with(src.as_str(), &settings).unwrap();
    assert_eq!(patched(&mut stream, &copy("/a", "/c")), 200);

    let mut stream = Stream::parse_with(src.as_str(), &settings).unwrap();
    let refusal = (0..)
        .find_map(|i| stream.apply_patch(i, &copy("/b", "/c")).err())
        .unwrap();
    assert_eq!(refusal.kind(), PatchErrorKind::Limit);
    let message = refusal.to_string();
    assert!(message.contains("Limits::alias_budget"), "{message}");
    assert!(message.contains("all documents of the stream"), "{message}");
    // What patches counted, reads do not have.
    let e = stream.document(100).unwrap().to_value().unwrap_err();
    assert_eq!(e.code(), code::ALIAS_BUDGET_EXCEEDED);
}

/// The budgets are those of the stream as parsed: nothing a program writes
/// into it raises them.
#[test]
fn what_a_program_writes_raises_no_budget() {
    let stream_of = |limits: Limits, src: &str| {
        Stream::parse_with(src, &Settings::new().limits(limits)).unwrap()
    };
    let grow = |stream: &mut Stream, value: &Value| {
        let mut first = stream.document_mut(0).unwrap();
        first.set_path(path!["z"], value).unwrap();
    };
    let fit = 100_000 / 1_020;

    let src = format!("---\nz: 0\n{}", many(200));
    let mut stream = stream_of(Limits::untrusted(), &src);
    grow(&mut stream, &Value::from(vec![Value::from(1u32); 200_000]));
    let read = (1..201).filter(|&i| stream.document(i).unwrap().to_value().is_ok());
    assert_eq!(read.count(), fit);

    // The bytes: 180,000 copied by each document, in a budget of the
    // stream's size.
    let src = format!(
        "---\nz: 0\n{}",
        format!("---\na: &a {}\nb: [*a, *a]\n", "x".repeat(90_000)).repeat(20)
    );
    let limits = Limits::untrusted().alias_byte_budget_ratio(1, 1 << 20);
    let count = |stream: &Stream| {
        (1..21)
            .filter(|&i| stream.document(i).unwrap().to_value().is_ok())
            .count()
    };
    let before = count(&stream_of(limits.clone(), &src));
    let mut stream = stream_of(limits, &src);
    grow(&mut stream, &Value::from("y".repeat(900_000)));
    assert_eq!(count(&stream), before);
    assert!(before < 20, "{before}");
}

/// A patch refused at the last check of the edit is not counted.
#[test]
fn a_refused_patch_counts_nothing() {
    let src = "---\na: &a abcdefghij\nb: [*a, *a, *a]\n...\n---\nkp: |+\n  x\n\nz: 1\n ";
    let limits = Limits::untrusted().alias_byte_budget(36);
    let mut stream = Stream::parse_with(src, &Settings::new().limits(limits)).unwrap();
    let e = stream.apply_patch(1, &copy("/kp", "/n2")).unwrap_err();
    assert_eq!(e.kind(), PatchErrorKind::Edit, "{e}");
    assert_eq!(stream.to_string(), src);
    stream.document(0).unwrap().to_value().unwrap();
}

/// Documents whose `k.a` is indented 100 spaces.
fn deep(docs: usize) -> String {
    format!("---\nk:\n{}a: 1\n", " ".repeat(100)).repeat(docs)
}

/// The indentation single edits write is counted for their documents, the
/// largest of each.
#[test]
fn single_edits_count_what_they_indent() {
    let limits = Limits::untrusted().alias_byte_budget(10_000);
    let settings = Settings::new().limits(limits);
    let items = vec![1u32; 30];
    let stream = Stream::parse_with(deep(20), &settings).unwrap();
    let mut kept = Vec::new();
    let refusals: Vec<_> = stream
        .documents()
        .filter_map(|mut d| {
            let r = d.set_path(path!["k", "a"], &items).map(drop);
            kept.push(d);
            r.err()
        })
        .collect();
    let fit = 20 - refusals.len();
    assert!((2..5).contains(&fit), "{fit}");
    let message = refusals[0].to_string();
    // Refused before the text is built.
    assert!(message.contains("indenting the written text"), "{message}");
    assert!(message.contains("10000 bytes"), "{message}");

    // Again, on the documents that were counted: it adds nothing.
    for _ in 0..100 {
        let mut again = stream.document(0).unwrap();
        again.set_path(path!["k", "a"], &items).unwrap();
    }
    // A read, and a patch, find the total spent.
    let mut patched = stream.document(19).unwrap();
    let add = r#"[{"op": "add", "path": "/k/b", "value": [1,2,3,4,5,6,7,8,9,10,11,12]}]"#;
    let e = patched
        .apply_patch(&Patch::from_json(add).unwrap())
        .unwrap_err();
    assert_eq!(e.kind(), PatchErrorKind::Limit, "{e}");
    // An edit that indents nothing is not held back.
    patched.set_path(path!["k", "a"], 2).unwrap();

    // Inserting, appending and replacing count too.
    for edit in 0..3 {
        let src = format!("---\nk:\n{}- 1\n", " ".repeat(3_000)).repeat(8);
        let stream = Stream::parse_with(src, &settings).unwrap();
        let accepted = stream
            .documents()
            .filter(|d| {
                let mut d = d.clone();
                let id = d.id_of(path!["k"]).unwrap();
                let mut k = d.node_mut(id).unwrap();
                let done = match edit {
                    0 => k.push(2).map(drop),
                    1 => k.insert_at(0, 2).map(drop),
                    _ => k.replace_at(0, vec![1u32, 2]).map(drop),
                };
                done.is_ok()
            })
            .count();
        assert_eq!(accepted, 3, "edit {edit}");
    }

    // Per document under the default settings.
    let limits = Limits::new().alias_byte_budget(10_000);
    let stream = Stream::parse_with(deep(20), &Settings::new().limits(limits)).unwrap();
    for mut d in stream.documents() {
        d.set_path(path!["k", "a"], &items).unwrap();
    }
}

#[test]
fn comment_lines_count_what_they_indent() {
    let limits = Limits::untrusted().alias_byte_budget(1_000);
    let stream = Stream::parse_with(deep(20), &Settings::new().limits(limits)).unwrap();
    let accepted = stream
        .documents()
        .filter(|d| {
            let mut d = d.clone();
            let id = d.id_of(path!["k", "a"]).unwrap();
            let mut a = d.node_mut(id).unwrap();
            let done = a.set_leading(&["one", "two", "three"]).map(drop);
            done.is_ok()
        })
        .count();
    assert_eq!(accepted, 1_000 / 300);
}

/// So is what a patch indents.
#[test]
fn patches_count_what_they_indent() {
    let limits = Limits::untrusted().alias_byte_budget(10_000);
    let mut stream = Stream::parse_with(deep(20), &Settings::new().limits(limits)).unwrap();
    // 30 lines at 100 spaces and more; the value is the patch's own.
    let value = list("1", 30);
    let add = format!(r#"[{{"op": "add", "path": "/k/b", "value": [{value}]}}]"#);
    let add = Patch::from_json(&add).unwrap();
    assert_eq!(patched(&mut stream, &add), 3);
}

/// The alias nodes inside what a node's aliases reach are not nodes of their
/// own: the node read is not refused before its own expansion is over.
#[test]
fn a_node_read_is_refused_for_what_it_expands_only() {
    let src = "a: &a [1, 1]\nb: &b [*a]\nc: [*b]\n";
    let read = |nodes: usize| {
        let settings = Settings::new().limits(Limits::new().alias_budget(nodes));
        let doc = oneyaml::Document::parse_with(src, &settings).unwrap();
        doc.get_path(path!["c"]).unwrap().deserialize::<Value>()
    };
    // `b` and the `a` in it: four nodes.
    read(4).unwrap();
    assert_eq!(read(3).unwrap_err().code(), code::ALIAS_BUDGET_EXCEEDED);
}

/// A document that was grown has no more budget when read itself (`z` is
/// read before the aliases).
#[test]
fn a_grown_document_has_the_budgets_it_was_parsed_with() {
    let copies = format!(
        "---\nz: 0\na: &a [{}]\nb: [{}]\n",
        list("1", 999),
        list("*a", 150)
    );
    let text = format!(
        "---\nz: 0\na: &a {}\nb: [{}]\n",
        "x".repeat(90_000),
        list("*a", 5)
    );
    // 450,000 bytes copied, in a budget of 200,000 until the growth.
    let limits = Limits::untrusted().alias_byte_budget_ratio(1, 200_000);
    for (doc, limits, value, code) in [
        (
            copies,
            Limits::untrusted(),
            Value::from(vec![Value::from(1u32); 200_000]),
            code::ALIAS_BUDGET_EXCEEDED,
        ),
        (
            text,
            limits,
            Value::from("y".repeat(900_000)),
            code::ALIAS_BYTE_BUDGET_EXCEEDED,
        ),
    ] {
        let src = doc + "---\nx: 1\n";
        let mut stream = Stream::parse_with(src, &Settings::new().limits(limits)).unwrap();
        let mut first = stream.document_mut(0).unwrap();
        assert_eq!(first.to_value().unwrap_err().code(), code);
        first.set_path(path!["z"], &value).unwrap();
        assert_eq!(first.to_value().unwrap_err().code(), code);
        let node = first.get_path(path!["b"]).unwrap();
        assert_eq!(node.deserialize::<Value>().unwrap_err().code(), code);
    }
}

/// How many of four copies of `doc` accept `edit`, one after another, when
/// their stream has two and a half times `each` bytes of budget: what an edit
/// of one document counts, the others do not have. A refused one is left as
/// it was.
fn accepted(
    doc: &str,
    each: usize,
    edit: impl Fn(&mut oneyaml::DocumentMut<'_>) -> Result<(), String>,
) -> usize {
    let src = format!("---\n{doc}").repeat(4);
    let limits = Limits::untrusted().alias_byte_budget(2 * each + each / 2);
    let mut stream = Stream::parse_with(src, &Settings::new().limits(limits)).unwrap();
    let mut done = 0;
    for i in 0..stream.len() {
        let mut d = stream.document_mut(i).unwrap();
        let before = d.to_string();
        match edit(&mut d) {
            Ok(()) => done += 1,
            Err(e) => {
                assert!(e.contains("indenting the written text"), "{e}");
                assert_eq!(d.to_string(), before);
            }
        }
    }
    done
}

fn apply(d: &mut oneyaml::DocumentMut<'_>, patch: &str) -> Result<(), String> {
    d.apply_patch(&Patch::from_json(patch).unwrap())
        .map_err(|e| e.to_string())
}

/// 100 comment lines at column 0, which these edits write again at column 40.
fn comment_lines() -> (String, String) {
    (" ".repeat(40), "#\n".repeat(100))
}

#[test]
fn comment_lines_written_again_by_a_removal_are_shared() {
    let (p, c) = comment_lines();
    let doc = format!("a:\n{p}- 0\n{p}-\n{p}    - 1\n{p}- 3\n{p}  #\n{c}{p}- 2\n");
    let single = accepted(&doc, 4_000, |d| {
        let mut a = d.get_mut("a").unwrap();
        a.remove_at(2).map(drop).map_err(|e| e.to_string())
    });
    assert_eq!(single, 2);
    let remove = r#"[{"op": "remove", "path": "/a/2"}]"#;
    assert_eq!(accepted(&doc, 4_000, |d| apply(d, remove)), 2);

    // A patch refused after the removal gives everything back.
    let src = format!("---\n{doc}").repeat(2);
    let limits = Limits::untrusted().alias_byte_budget(4_000);
    let mut stream = Stream::parse_with(src, &Settings::new().limits(limits)).unwrap();
    let refused = Patch::from_json(
        r#"[{"op": "remove", "path": "/a/2"}, {"op": "test", "path": "/a/0", "value": 9}]"#,
    )
    .unwrap();
    let e = stream.apply_patch(0, &refused).unwrap_err();
    assert_eq!(e.kind(), PatchErrorKind::Test, "{e}");
    apply(&mut stream.document_mut(1).unwrap(), remove).unwrap();
}

#[test]
fn comment_lines_written_again_by_an_insertion_are_shared() {
    let (p, c) = comment_lines();
    let doc = format!("a:\n{p}  #\n{c}{p}- 1\n");
    let n = accepted(&doc, 4_100, |d| {
        let mut a = d.get_mut("a").unwrap();
        a.insert_at(0, vec![2]).map(drop).map_err(|e| e.to_string())
    });
    assert_eq!(n, 2);
}

#[test]
fn comment_lines_written_again_by_a_move_are_shared() {
    let (p, c) = comment_lines();
    let doc = format!("a:\n{p}  #\n{c}{p}- 3\n{p}- z: 1\n");
    let n = accepted(&doc, 4_000, |d| {
        let mut a = d.get_mut("a").unwrap();
        a.move_entry(1, 0).map_err(|e| e.to_string())
    });
    assert_eq!(n, 2);
}

#[test]
fn flow_items_on_their_own_lines_are_shared() {
    let p = " ".repeat(2_000);
    let doc = format!("a: [1,\n{p}# c\n{p}2]\n");
    let n = accepted(&doc, 2_000, |d| {
        let mut a = d.get_mut("a").unwrap();
        a.insert_at(1, 3).map(drop).map_err(|e| e.to_string())
    });
    assert_eq!(n, 2);
}

#[test]
fn copied_blank_lines_are_shared() {
    let doc = format!("a:\n- 1\n{}- 2\n", "\n".repeat(2_000));
    let n = accepted(&doc, 2_000, |d| {
        let mut a = d.get_mut("a").unwrap();
        a.push(3).map(drop).map_err(|e| e.to_string())
    });
    assert_eq!(n, 2);
}

#[test]
fn what_moved_text_gains_is_shared() {
    let p = " ".repeat(40);
    let items = "- 1\n".repeat(100);
    // Put back 40 columns further in: 101 lines gain 40 spaces each.
    let doc = format!(
        "s:\n  a:\n  {}b: 1\nt:\n{p}c: 1\n",
        items.replace('\n', "\n  ")
    );
    let src = format!("---\n{doc}").repeat(4);
    let limits = Limits::untrusted().alias_byte_budget(101 * 40 * 2 + 101 * 20);
    let mut stream = Stream::parse_with(src, &Settings::new().limits(limits)).unwrap();
    let mut done = 0;
    for i in 0..stream.len() {
        let mut d = stream.document_mut(i).unwrap();
        let removed = d.get_mut("s").unwrap().remove("a").unwrap();
        let before = d.to_string();
        let mut t = d.get_mut("t").unwrap();
        match t.insert_removed(removed) {
            Ok(_) => done += 1,
            Err(e) => {
                let e = e.into_parts().0.to_string();
                assert!(e.contains("indenting the written text"), "{e}");
                assert_eq!(d.to_string(), before);
            }
        }
    }
    assert_eq!(done, 2);

    // At the column it was at, a moved entry counts nothing.
    let src = format!("---\nbig:\n{}z: 1\n", format!("{p}- 1\n").repeat(100)).repeat(4);
    let limits = Limits::untrusted().alias_byte_budget(0);
    let mut stream = Stream::parse_with(src, &Settings::new().limits(limits)).unwrap();
    for i in 0..stream.len() {
        let mut d = stream.document_mut(i).unwrap();
        d.root_mut().unwrap().move_entry(0, 1).unwrap();
    }
}
