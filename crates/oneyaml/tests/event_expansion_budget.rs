//! `ExpansionBudget` gives a consumer of events the refusal the reads give:
//! the same code, place and message, and nothing the reads accept.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects
)]

use oneyaml::{Diagnostic, Document, Limits, Settings, Value, code};
use oneyaml_syntax::event::ExpansionBudget;

const PREFIX: usize = 1000;
const BUDGET: usize = 64 * 1024;

/// `uses` tags under one long `%TAG` prefix, as items, keys and collections.
fn tagged(uses: usize) -> String {
    let mut s = format!("%TAG !e! tag:x,1:{}\n---\n", "a".repeat(PREFIX - 8));
    for i in 0..uses {
        s.push_str(match i % 4 {
            0 => "- !e!x v\n",
            1 => "- !e!m {a: 1}\n",
            2 => "- !e!s []\n",
            _ => "- {!e!k k: 1}\n",
        });
    }
    s
}

fn settings() -> Settings {
    Settings::new().limits(Limits::new().alias_byte_budget(BUDGET))
}

fn from_events(src: &str, s: &Settings) -> Option<Diagnostic> {
    let mut budget = ExpansionBudget::new(s);
    oneyaml_syntax::events_with(src, s).find_map(|e| budget.event(&e).err().map(|d| *d))
}

fn check(src: &str, s: &Settings) -> bool {
    let read = oneyaml::from_str_with::<Value>(src, s);
    let typed = Document::parse_with(src, s).unwrap().to_value();
    assert_eq!(read.is_ok(), typed.is_ok());
    match (from_events(src, s), read) {
        (None, Ok(_)) => true,
        (Some(d), Err(e)) => {
            assert_eq!(d.code, code::ALIAS_BYTE_BUDGET_EXCEEDED);
            assert_eq!(e.code(), d.code);
            assert_eq!(e.diagnostic().primary.span, d.primary.span);
            assert_eq!(e.diagnostic().message, d.message);
            assert_eq!(e.diagnostic().help, d.help);
            false
        }
        (d, r) => panic!("events {d:?}, read {:?}", r.map(|_| ())),
    }
}

#[test]
fn refused_at_the_same_tag_as_the_reads() {
    let fits = BUDGET / PREFIX;
    assert!(check(&tagged(fits), &settings()), "just under");
    assert!(!check(&tagged(fits + 1), &settings()), "just over");
    assert!(!check(&tagged(10 * fits), &settings()));
    // Under the profiles, whose budget grows with the input read.
    for limits in [Limits::new(), Limits::untrusted()] {
        let s = Settings::new().limits(limits);
        let budget = s.get_limits().get_alias_byte_budget(0).unwrap();
        assert!(check(&tagged(budget / PREFIX - 1), &s));
        assert!(!check(&tagged(2 * budget / PREFIX), &s));
    }
}

#[test]
fn each_document_has_its_own_budget() {
    let one = tagged(BUDGET / PREFIX);
    let two = format!("{one}...\n{one}");
    assert_eq!(from_events(&two, &settings()), None);
    let read: Result<Vec<Value>, _> = oneyaml::Deserializer::from_str_with(&two, &settings())
        .map(<Value as serde::Deserialize>::deserialize)
        .collect();
    assert_eq!(read.unwrap().len(), 2);
}

#[test]
fn only_directive_prefixes_cost() {
    let s = Settings::new().limits(Limits::new().alias_byte_budget(1));
    let src = "- !!str a\n- !local b\n- !<tag:x,1:long> c\n- ! d\n- &a e\n- *a\n";
    assert_eq!(from_events(src, &s), None);
}

#[test]
fn a_consumers_copies_share_the_budget() {
    let mut budget = ExpansionBudget::new(&settings());
    let span = oneyaml::Span::empty(0);
    budget.charge(BUDGET, span).unwrap();
    let d = budget.charge(1, span).unwrap_err();
    assert_eq!(d.code, code::ALIAS_BYTE_BUDGET_EXCEEDED);
    budget.charge(0, span).unwrap();
}

#[test]
fn documents_share_the_budget_under_untrusted() {
    // 1,000 bytes of prefix, 100 times a document: about 100 documents fill
    // the untrusted 8 MiB.
    let one = format!("{}...\n", tagged(100));
    let s = Settings::new().limits(Limits::untrusted());
    for docs in [60, 120] {
        let src = one.repeat(docs);
        let read: Result<Vec<Value>, _> = oneyaml::Deserializer::from_str_with(&src, &s)
            .map(<Value as serde::Deserialize>::deserialize)
            .collect();
        match (from_events(&src, &s), read) {
            (None, Ok(_)) => assert_eq!(docs, 60),
            (Some(d), Err(e)) => {
                assert_eq!(docs, 120);
                assert_eq!(e.code(), d.code);
                assert_eq!(e.diagnostic().primary.span, d.primary.span);
                assert_eq!(e.diagnostic().message, d.message);
                assert_eq!(e.diagnostic().help, d.help);
            }
            (d, r) => panic!("events {d:?}, read {:?}", r.map(|_| ())),
        }
    }
    assert_eq!(from_events(&one.repeat(120), &Settings::new()), None);
    // A second stream starts the count again.
    let src = one.repeat(60);
    let mut budget = ExpansionBudget::new(&s);
    for _ in 0..3 {
        for event in oneyaml_syntax::events_with(&src, &s) {
            budget.event(&event).unwrap();
        }
    }
}
