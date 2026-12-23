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

/// A document that, past its own budget of 100,000 nodes, uses anchored
/// lists as keys and then repeats one of those keys written out.
fn duplicate_past_its_own_budget() -> String {
    let big = list("1", 1_000);
    let uses = "- {? *a : 1}\n".repeat(110);
    format!("---\na: &a [{big}]\nm:\n{uses}- {{? *a : 1, ? [{big}] : 2}}\n")
}

/// Strict parsing reports what any read would: a later or earlier large
/// document raises the budget of a read, and of the check with it.
#[test]
fn strict_parsing_agrees_with_reads_on_duplicate_keys() {
    let keys = duplicate_past_its_own_budget();
    let large = format!("---\n[{}]\n", list("1", 200_000));
    for src in [large.clone() + &keys, keys.clone() + &large] {
        let e = Stream::parse_with(src.as_str(), &untrusted()).unwrap_err();
        assert_eq!(e.code(), code::DUPLICATE_KEY);
        let stream = Stream::parse_recovering_with(src.as_str(), &untrusted());
        let stream = stream.value();
        assert!(stream.has_errors());
    }
    // Among small documents the read is refused at its own budget, and the
    // check, which never copies more, reports nothing.
    let small = "---\n[1]\n".to_owned();
    for src in [small.clone() + &keys, keys.clone() + &small] {
        let stream = Stream::parse_with(src.as_str(), &untrusted()).unwrap();
        let refused: Vec<_> = (0..2)
            .filter_map(|i| stream.document(i).unwrap().to_value().err())
            .map(|e| e.code())
            .collect();
        assert_eq!(refused, [code::ALIAS_BUDGET_EXCEEDED]);
    }
    // An edit that shortens the large document keeps what was granted, for
    // the check as for the reads.
    let src = large + &keys.replace("? [", "? [2,");
    let mut stream = Stream::parse_with(src, &untrusted()).unwrap();
    stream.document(1).unwrap().to_value().unwrap();
    let mut first = stream.document_mut(0).unwrap();
    first.set_root(1).unwrap();
    assert!(!stream.has_errors(), "{:?}", stream.diagnostics());
    stream.document(1).unwrap().to_value().unwrap();
}

/// The same for bytes, which grow with the stream's text.
#[test]
fn strict_parsing_agrees_with_reads_on_duplicate_keys_by_bytes() {
    let limits = Limits::untrusted().alias_byte_budget_ratio(2, 1_000);
    let settings = Settings::new().limits(limits);
    let long = "x".repeat(1_000);
    let uses = "- {? *a : 1}\n".repeat(20);
    let keys = format!("---\na: &a [{long}]\nm:\n{uses}- {{? *a : 1, ? [{long}] : 2}}\n");
    let large = format!("---\n{}\n", "y".repeat(40_000));
    let comment = format!("# {}\n", "y".repeat(40_000));
    // The last: one document, whose read measures from the stream's start.
    for src in [
        large.clone() + &keys,
        keys.clone() + &large,
        comment + &keys,
    ] {
        let e = Stream::parse_with(src.as_str(), &settings).unwrap_err();
        assert_eq!(e.code(), code::DUPLICATE_KEY);
    }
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
