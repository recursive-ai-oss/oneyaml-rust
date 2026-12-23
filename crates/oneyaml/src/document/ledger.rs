//! What the documents of one parsed stream have counted against the alias
//! budgets they share (`Limits::get_alias_budgets_per_stream`).
//!
//! Each document counts the largest amount any single read or patch of it
//! has counted, and the stream's total is the sum of those, so reading a
//! document again adds nothing.

use std::collections::{BTreeMap, BTreeSet};

use crate::construct::budget::Used;

#[derive(Debug, Default)]
pub(super) struct Ledger {
    docs: BTreeMap<usize, Used>,
    total: Used,
    /// The largest stream the budgets have been computed for: an edit that
    /// shortens the text never takes back what was already granted.
    given: Given,
}

/// The nodes and bytes of a stream, which the shared budgets grow with.
#[derive(Clone, Copy, Debug, Default)]
struct Given {
    nodes: usize,
    bytes: usize,
}

impl Ledger {
    /// The bytes the byte budget is for, now that the stream has `now`.
    pub(super) fn bytes(&mut self, now: usize) -> usize {
        self.given.bytes = self.given.bytes.max(now);
        self.given.bytes
    }

    /// The nodes the node budget is for, now that the stream has `now`.
    pub(super) fn nodes(&mut self, now: usize) -> usize {
        self.given.nodes = self.given.nodes.max(now);
        self.given.nodes
    }

    /// What the documents other than `doc` count.
    pub(super) fn others(&self, doc: usize) -> Used {
        let own = self.docs.get(&doc).copied().unwrap_or_default();
        Used {
            nodes: self.total.nodes.saturating_sub(own.nodes),
            bytes: self.total.bytes.saturating_sub(own.bytes),
        }
    }

    /// Records that one read or patch of `doc` counted `used`, if the stream
    /// stays within `budget`. Only what exceeds the document's largest so far
    /// is new, so this never refuses a repeat. Another thread may have
    /// counted since this read began, so the check is made again here.
    ///
    /// # Errors
    ///
    /// Which of the two budgets would be exceeded.
    pub(super) fn admit(&mut self, doc: usize, used: Used, budget: Used) -> Result<(), Exceeded> {
        let old = self.docs.get(&doc).copied().unwrap_or_default();
        let others = self.others(doc);
        if used.nodes > old.nodes && others.nodes.saturating_add(used.nodes) > budget.nodes {
            return Err(Exceeded::Nodes);
        }
        if used.bytes > old.bytes && others.bytes.saturating_add(used.bytes) > budget.bytes {
            return Err(Exceeded::Bytes);
        }
        let new = Used {
            nodes: old.nodes.max(used.nodes),
            bytes: old.bytes.max(used.bytes),
        };
        if new.nodes > 0 || new.bytes > 0 {
            self.docs.insert(doc, new);
            self.total = Used {
                nodes: others.nodes.saturating_add(new.nodes),
                bytes: others.bytes.saturating_add(new.bytes),
            };
        }
        Ok(())
    }
}

/// The nodes of each document of a stream and their total, kept up to date
/// by counting again only the documents edited since the total was last asked.
#[derive(Clone, Debug)]
pub(super) struct NodeCounts {
    docs: Vec<usize>,
    total: usize,
    stale: BTreeSet<usize>,
}

impl NodeCounts {
    /// `count(i)`: the nodes of document `i`.
    pub(super) fn new(len: usize, count: impl FnMut(usize) -> usize) -> Self {
        let docs: Vec<usize> = (0..len).map(count).collect();
        let total = docs.iter().fold(0, |a: usize, &n| a.saturating_add(n));
        Self {
            docs,
            total,
            stale: BTreeSet::new(),
        }
    }

    /// Document `i` was edited.
    pub(super) fn mark(&mut self, i: usize) {
        self.stale.insert(i);
    }

    pub(super) fn total(&mut self, mut count: impl FnMut(usize) -> usize) -> usize {
        for i in std::mem::take(&mut self.stale) {
            if let Some(n) = self.docs.get_mut(i) {
                let now = count(i);
                self.total = self.total.saturating_sub(*n).saturating_add(now);
                *n = now;
            }
        }
        self.total
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Exceeded {
    Nodes,
    Bytes,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic, clippy::arithmetic_side_effects)]
    use super::*;

    #[test]
    fn a_document_counts_its_largest_read() {
        let used = |nodes, bytes| Used { nodes, bytes };
        let budget = used(10, 100);
        let mut l = Ledger::default();
        for _ in 0..100 {
            l.admit(0, used(6, 60), budget).unwrap();
            l.admit(0, used(2, 20), budget).unwrap();
        }
        assert_eq!(l.others(1), used(6, 60));
        assert_eq!(l.admit(1, used(5, 0), budget), Err(Exceeded::Nodes));
        assert_eq!(l.admit(1, used(0, 41), budget), Err(Exceeded::Bytes));
        l.admit(1, used(4, 40), budget).unwrap();
        l.admit(0, used(6, 60), budget).unwrap();
        l.admit(2, used(0, 0), budget).unwrap();
        assert_eq!(l.others(2), used(10, 100));
        assert_eq!((l.nodes(5), l.bytes(7)), (5, 7));
        assert_eq!((l.nodes(3), l.bytes(9)), (5, 9));
        assert_eq!((l.nodes(0), l.bytes(0)), (5, 9));
        let mut c = NodeCounts::new(3, |i| i + 1);
        assert_eq!(c.total(|_| panic!("nothing is stale")), 6);
        c.mark(1);
        c.mark(1);
        c.mark(9);
        assert_eq!(c.total(|_| 10), 14);
    }
}
